//! Results as one ZIP (#1224): `export.results_zip` saves what `export.results_start` saves to a
//! folder, and `export.node_zip` what `export.node_run` does, as a single file, on every system.
//! `export.results_zip_plan` and `export.node_zip_plan` say what it would hold.
//!
//! The selection, the names, the recipes and the manifest are the folder export's own: this module
//! asks [`crate::results_export`] and [`crate::local_export`] for them and only decides where the
//! bytes go. A ZIP goes to the one path its caller names, as `history.export` writes one file, so
//! it needs no folder grant and none of the pinned-folder writing a grant is about; that is why it
//! works on Windows and in the browser. A result that can't be read costs only its own entry. A
//! cancel, or a write that fails, leaves no file and any earlier one as it was. See
//! `docs/decisions/2026-12-22-results-as-one-zip.md`.
use crate::commands::{CommandSpec, Context, Effect, params};
use crate::export_job::Control;
use crate::local_export::{Assigned, assign_names, outcome_json, planned_json, ready_names, write_entry};
use crate::recipe::store;
use crate::results_export::{Batch, History, MAX_MANIFEST, Report, ResultSelector, Selection, Stored, manifest_name, numbered};
use nodecraft_format::asset_source::TransferCancel;
use nodecraft_format::export::{ExportOutcome, ExportPlan, ExportRecipe, PlannedEntry, RecipeOutcome, is_reserved_windows_name, sanitize};
use nodecraft_format::media_zip::{MAX_ENTRY_NAME_BYTES, MediaZip, Progress, copy_media, open_media, safe_entry_name};
use nodecraft_format::{AssetStore, export::MAX_NAME_BYTES};
use nodecraft_types::{AssetRef, CanvasId, Error, ErrorKind, NodeId};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;

/// Most media a ZIP built in the browser's memory holds.
pub const BROWSER_LIMIT: u64 = 256_000_000;

/// Installed by a host that can't write files, the browser: a ZIP without a `path` is built in
/// memory, a file at a time ([`crate::Session::step_export`]), and handed over whole.
#[derive(Clone, Copy, Debug)]
pub struct MemoryExports {
    /// Most bytes of media one ZIP may hold; a larger one is refused before it starts.
    pub limit: u64,
}

/// What a ZIP will hold.
#[derive(Clone, Debug, PartialEq)]
pub struct Archive(Contents);

#[derive(Clone, Debug, PartialEq)]
enum Contents {
    /// `export.results_zip`: every file at the top, and the manifest.
    Results(Batch),
    /// `export.node_zip`: the files in the card's subfolder, empty or ending in `/`.
    Card { plan: ExportPlan, folder: String },
}

impl Archive {
    /// How many results it was asked for.
    pub(crate) fn files(&self) -> usize {
        match &self.0 {
            Contents::Results(batch) => batch.entries.len(),
            Contents::Card { plan, .. } => plan.entries.len(),
        }
    }

    /// The recipes it stores with its images.
    pub(crate) fn recipes(&self) -> Vec<&ExportRecipe> {
        match &self.0 {
            Contents::Results(batch) => batch.recipes().collect(),
            Contents::Card { plan, .. } => {
                plan.entries.iter().filter_map(|entry| if let PlannedEntry::Ready { recipe, .. } = entry { recipe.as_deref() } else { None }).collect()
            }
        }
    }

    /// The media it holds, in bytes.
    fn bytes(&self) -> u64 {
        match &self.0 {
            Contents::Results(batch) => batch.entries.iter().fold(0, |sum, entry| sum.saturating_add(entry.bytes)),
            Contents::Card { plan, .. } => plan.entries.iter().fold(0, |sum, entry| match entry {
                PlannedEntry::Ready { bytes, .. } => sum.saturating_add(*bytes),
                PlannedEntry::Failed { .. } => sum,
            }),
        }
    }

    /// Room for everything but the media: names, recipes and the manifest.
    fn overhead(&self) -> u64 {
        // An entry and its recipe's, each named in full before its bytes and in the directory.
        const NAMES: u64 = 4 * (nodecraft_format::media_zip::MAX_ENTRY_PATH_BYTES as u64 + 256);
        let texts = self.recipes().into_iter().map(|recipe| if let ExportRecipe::Text(text) = recipe { text.len() as u64 } else { 0 });
        let manifest = if matches!(self.0, Contents::Results(_)) { MAX_MANIFEST as u64 } else { 0 };
        let names = NAMES.saturating_mul((self.files() as u64).saturating_add(1));
        texts.fold(manifest.saturating_add(names), u64::saturating_add)
    }

    /// Refuses more media than `limit`.
    fn fits(&self, limit: u64) -> Result<(), Error> {
        if self.bytes() <= limit {
            return Ok(());
        }
        let size = |bytes: u64| bytes.div_ceil(1_000_000);
        Err(Error::new(
            ErrorKind::InvalidInput,
            format!(
                "these files are {} MB, and a ZIP made in the browser holds at most {} MB; choose fewer results, or use the desktop app",
                size(self.bytes()),
                limit / 1_000_000
            ),
        ))
    }

    /// Writes the whole ZIP to `out`; also returns the command's result.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn write_to<W: Write + Seek>(
        &self,
        assets: &AssetStore,
        out: W,
        cancel: &TransferCancel,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(W, Json), Error> {
        let mut writing = Writing::begin(self, out);
        while writing.step(self, assets, cancel, progress)? {}
        writing.finish(self, cancel)
    }
}

/// A ZIP being written, a file at a time.
struct Writing<W: Write + Seek> {
    zip: MediaZip<W>,
    next: usize,
    status: Progress,
    done: Done,
}

/// What became of the files so far, as the folder export reports it.
enum Done {
    Results(Report),
    Card { outcome: ExportOutcome, names: std::vec::IntoIter<Assigned> },
}

impl<W: Write + Seek> Writing<W> {
    fn begin(archive: &Archive, out: W) -> Self {
        let done = match &archive.0 {
            Contents::Results(_) => Done::Results(Report::new()),
            // Nothing is in the ZIP yet, so the names are the ones an empty folder would get.
            Contents::Card { plan, .. } => {
                Done::Card { outcome: ExportOutcome::default(), names: assign_names(&ready_names(plan), plan.collision, &|_| Ok(false)).into_iter() }
            }
        };
        let status = Progress { total_media: archive.files() as u64, total_bytes: archive.bytes(), ..Default::default() };
        Self { zip: MediaZip::new(out), next: 0, status, done }
    }

    /// Adds the next file; `false` when there was none left.
    fn step(&mut self, archive: &Archive, assets: &AssetStore, cancel: &TransferCancel, progress: &mut dyn FnMut(Progress)) -> Result<bool, Error> {
        cancel.check()?;
        let Self { zip, next, status, done } = self;
        match (&archive.0, done) {
            (Contents::Results(batch), Done::Results(report)) => {
                let Some(entry) = batch.entries.get(*next) else { return Ok(false) };
                report.save(entry, |name, asset, recipe| {
                    let free = numbered(name, |file| Ok((!zip.holds(&file)).then_some(file)));
                    let file = match free {
                        Ok(file) => file,
                        Err(error) => return Ok(Err(error)),
                    };
                    let stored = put(zip, "", &file, assets, asset, recipe, cancel, status, progress)?;
                    Ok(stored.map(|(bytes, recipe)| Stored { file, bytes, warning: None, recipe, old_recipe: None }))
                })?;
            }
            (Contents::Card { plan, folder }, Done::Card { outcome, names }) => {
                let Some(entry) = plan.entries.get(*next) else { return Ok(false) };
                let written = write_entry(entry, names, |asset, recipe, file| {
                    let stored = put(zip, folder, file, assets, asset, recipe, cancel, status, progress)?;
                    Ok(stored.map(|(bytes, recipe)| (bytes, recipe, None)))
                })?;
                outcome.entries.extend(written);
            }
            _ => return Err(Error::new(ErrorKind::Internal, "the export wasn't prepared")),
        }
        *next = next.saturating_add(1);
        status.completed_media = *next as u64;
        progress(*status);
        Ok(true)
    }

    /// Adds the manifest and closes the ZIP; an error when it would hold no result at all.
    fn finish(mut self, archive: &Archive, cancel: &TransferCancel) -> Result<(W, Json), Error> {
        let result = match (&archive.0, self.done) {
            (Contents::Results(batch), Done::Results(mut report)) => {
                if report.written() == 0 {
                    return Err(nothing(report.entries.iter().find_map(|entry| entry.reason.as_deref())));
                }
                match report.manifest(batch) {
                    Ok(manifest) => {
                        let name = numbered(&manifest_name(), |file| Ok((!self.zip.holds(&file)).then_some(file)))?;
                        self.zip.add_bytes(&name, &manifest, cancel)?;
                        report.manifest = Some(name);
                    }
                    Err(error) => report.manifest_error = Some(error.message),
                }
                json!({"counts": {"written": report.written(), "failed": report.failed(), "skipped": 0, "not_started": 0},
                    "entries": report.entries, "manifest": report.manifest, "manifest_error": report.manifest_error})
            }
            (Contents::Card { folder, .. }, Done::Card { outcome, .. }) => {
                if outcome.count(nodecraft_format::export::EntryState::Written) == 0 {
                    return Err(nothing(outcome.entries.iter().find_map(|entry| entry.reason.as_deref())));
                }
                let mut result = outcome_json(&outcome);
                result["folder"] = folder_json(folder);
                result
            }
            _ => return Err(Error::new(ErrorKind::Internal, "the export wasn't prepared")),
        };
        cancel.check()?;
        Ok((self.zip.finish()?, result))
    }
}

fn folder_json(folder: &str) -> Json {
    folder.strip_suffix('/').map_or(Json::Null, Json::from)
}

fn nothing(reason: Option<&str>) -> Error {
    let reason = reason.unwrap_or("there is nothing to save");
    Error::new(ErrorKind::InvalidInput, format!("no file could be saved, so no ZIP was made: {reason}"))
}

/// Adds one result as `folder` and `file`, with its recipe inside it or in a file beside it, by the
/// folder export's rules. The outer error means that the ZIP itself can't be written or was
/// cancelled. The inner one is this file's: nothing of it is in the ZIP.
#[allow(clippy::too_many_arguments)]
fn put(
    zip: &mut MediaZip<impl Write + Seek>,
    folder: &str,
    file: &str,
    assets: &AssetStore,
    asset: &AssetRef,
    recipe: Option<&ExportRecipe>,
    cancel: &TransferCancel,
    status: &mut Progress,
    progress: &mut dyn FnMut(Progress),
) -> Result<Result<(u64, Option<RecipeOutcome>), Error>, Error> {
    let name = format!("{folder}{file}");
    let planned = assets.descriptor(&asset.hash).map_or(0, |stored| stored.bytes);
    // Everything that can be wrong with this one file is found before its entry begins.
    status.verifying = true;
    progress(*status);
    let ready = if !safe_entry_name(&name) {
        Err(too_long())
    } else if zip.holds(&name) {
        // A recipe beside an earlier image took the name after the names were given out.
        Err(crate::export::io_error(std::io::ErrorKind::AlreadyExists))
    } else {
        store::check(asset, recipe).and_then(|()| open_media(assets, asset, cancel))
    };
    status.verifying = false;
    let media = match ready {
        Ok(media) => media,
        Err(error) if TransferCancel::is_cancellation(&error) => return Err(error),
        Err(error) => {
            status.total_bytes = status.total_bytes.saturating_sub(planned);
            return Ok(Err(if error.kind == ErrorKind::Busy { crate::export::storage_busy() } else { error }));
        }
    };
    let most = media.byte_len().saturating_add(crate::recipe::MAX_BYTES as u64 * 2);
    let (bytes, copied) = zip.add(&name, most, |out| store::copy(asset, recipe, out, |out| copy_media(&media, out, cancel, status, progress)))?;
    let recipe = match copied {
        store::Copied::Done(outcome) => outcome,
        store::Copied::Beside(text) => {
            let beside = store::sidecar_name(&name);
            Some(if !safe_entry_name(&beside) {
                store::not_saved(&too_long())
            } else if zip.holds(&beside) {
                store::not_saved(&crate::export::io_error(std::io::ErrorKind::AlreadyExists))
            } else {
                zip.add_bytes(&beside, text.as_bytes(), cancel)?;
                RecipeOutcome::Sidecar { file: store::sidecar_name(file) }
            })
        }
    };
    Ok(Ok((bytes, recipe)))
}

fn too_long() -> Error {
    Error::new(ErrorKind::InvalidInput, "the subfolder and the file name are too long together; shorten one of them")
}

/// A ZIP being built in memory. The host adds a file at a time, so the browser's one thread stays
/// free in between.
pub(crate) struct MemoryJob {
    archive: Archive,
    assets: AssetStore,
    writing: Option<Writing<Memory>>,
    control: Arc<Control>,
}

impl MemoryJob {
    pub(crate) fn new(assets: AssetStore, archive: Archive, limit: u64, control: Arc<Control>) -> Result<Self, Error> {
        archive.fits(limit)?;
        let memory = Memory::new(archive.bytes().saturating_add(archive.overhead()))?;
        let writing = Writing::begin(&archive, memory);
        control.archive_progress(writing.status);
        Ok(Self { writing: Some(writing), archive, assets, control })
    }

    /// Adds the next file. `None` while there is more to do; then the ZIP, or nothing when the
    /// export failed or was cancelled, which the export's status tells.
    pub(crate) fn step(&mut self) -> Option<Option<Vec<u8>>> {
        let control = Arc::clone(&self.control);
        let writing = self.writing.as_mut()?;
        let more = writing.step(&self.archive, &self.assets, &control.cancel, &mut |progress| control.archive_progress(progress));
        let made = match more {
            Ok(true) => return None,
            Ok(false) => self.writing.take().ok_or_else(|| Error::new(ErrorKind::Internal, "the export wasn't prepared")).and_then(|writing| {
                control.phase(crate::export_job::ExportPhase::Finishing)?;
                writing.finish(&self.archive, &control.cancel)
            }),
            Err(error) => Err(error),
        };
        Some(match made {
            Ok((memory, mut result)) => {
                result["bytes"] = json!(memory.bytes.len());
                control.finish(Ok(result));
                Some(memory.bytes)
            }
            Err(error) => {
                self.fail(error);
                None
            }
        })
    }

    pub(crate) fn fail(&mut self, error: Error) {
        self.writing = None;
        self.control.finish(Err(error));
    }
}

/// Whoever watches it learns that it ended when its project was closed before it was whole.
impl Drop for MemoryJob {
    fn drop(&mut self) {
        if self.writing.is_some() {
            self.fail(Error::new(ErrorKind::Internal, "the export stopped before it was complete; export again"));
        }
    }
}

/// A file in memory of at most the size asked for at the start.
struct Memory {
    bytes: Vec<u8>,
    at: usize,
    most: usize,
}

impl Memory {
    fn new(most: u64) -> Result<Self, Error> {
        let full = || Error::new(ErrorKind::Internal, "there isn't enough memory for this ZIP; choose fewer results");
        let most = usize::try_from(most).map_err(|_| full())?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(most).map_err(|_| full())?;
        Ok(Self { bytes, at: 0, most })
    }
}

impl Write for Memory {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        let end = self.at.checked_add(part.len()).filter(|end| *end <= self.most).ok_or(std::io::ErrorKind::StorageFull)?;
        if end > self.bytes.len() {
            self.bytes.resize(end, 0);
        }
        self.bytes.get_mut(self.at..end).ok_or(std::io::ErrorKind::StorageFull)?.copy_from_slice(part);
        self.at = end;
        Ok(part.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Memory {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => (self.at as u64).checked_add_signed(by),
            SeekFrom::End(by) => (self.bytes.len() as u64).checked_add_signed(by),
        };
        let at = at.filter(|at| *at <= self.bytes.len() as u64).ok_or(std::io::ErrorKind::InvalidInput)?;
        self.at = usize::try_from(at).map_err(|_| std::io::ErrorKind::InvalidInput)?;
        Ok(at)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultsRequest {
    canvas: CanvasId,
    #[serde(default)]
    nodes: Vec<NodeId>,
    #[serde(default)]
    history: History,
    #[serde(default)]
    targets: Option<Vec<ResultSelector>>,
    #[serde(default)]
    template: Option<String>,
    /// Store how each image was made with it.
    #[serde(default)]
    recipe: bool,
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    overwrite: bool,
    #[serde(default)]
    background: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CardRequest {
    canvas: CanvasId,
    node: NodeId,
    #[serde(default)]
    recipe: bool,
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    overwrite: bool,
    #[serde(default)]
    background: bool,
}

fn results(c: &Context<'_>, request: &ResultsRequest) -> Result<Batch, Error> {
    // The manifest says where nothing went, the folder's name included, as in a folder export.
    let place = request.path.as_deref().and_then(|path| path.to_str()).unwrap_or_default();
    let folder = request.path.as_deref().and_then(|path| path.parent()).filter(|folder| folder.file_name().is_some());
    let hide = [place, folder.and_then(|folder| folder.to_str()).unwrap_or_default()];
    let selection = Selection {
        canvas: request.canvas,
        nodes: &request.nodes,
        history: request.history,
        targets: request.targets.as_deref(),
        template: request.template.as_deref(),
        recipe: request.recipe,
        hide: &hide,
    };
    crate::results_export::check(&selection)?;
    crate::results_export::select(c, &selection)
}

fn card(c: &Context<'_>, request: &CardRequest) -> Result<(ExportPlan, String), Error> {
    let (plan, subfolder) = crate::node_export::archive(c, request.canvas, request.node, request.recipe)?;
    let mut folder = String::new();
    for part in &subfolder {
        folder.push_str(&folder_name(part)?);
        folder.push('/');
    }
    Ok((plan, folder))
}

/// A folder of the card's subfolder as the ZIP names it: as the folder export does, but for what a
/// system refuses that the ZIP may be opened on.
fn folder_name(part: &str) -> Result<String, Error> {
    let refused = |c: char| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
    let name: String = part.chars().map(|c| if refused(c) { '_' } else { c }).collect();
    // Windows drops dots and spaces at the end, and then finds another folder or none.
    let name = name.trim_end_matches(['.', ' ']);
    let name = if name.is_empty() || is_reserved_windows_name(name) { format!("_{name}") } else { name.to_owned() };
    if name.len() > MAX_ENTRY_NAME_BYTES {
        return Err(Error::new(ErrorKind::InvalidInput, "a folder name in the card's subfolder is too long; shorten it to 255 bytes"));
    }
    Ok(name)
}

/// The effect of writing `archive`, once it is clear that this host can.
fn write(c: &Context<'_>, archive: Archive, path: Option<PathBuf>, overwrite: bool, background: bool) -> Result<Effect, Error> {
    match (&path, c.resources.get::<MemoryExports>()) {
        (Some(_), _) if cfg!(target_arch = "wasm32") => {
            return Err(Error::new(ErrorKind::Unsupported, "the browser can't write to a path; leave path out to download the ZIP"));
        }
        (Some(path), _) => crate::export::check(path)?,
        (None, Some(memory)) => archive.fits(memory.limit)?,
        (None, None) => return Err(Error::new(ErrorKind::InvalidInput, "path is missing; name the ZIP file to write")),
    }
    Ok(Effect::ZipExport { archive: Box::new(archive), path, overwrite, background })
}

/// Adds to a preview how large the ZIP gets, whether this host can make it, and a name for it.
fn plan(c: &Context<'_>, archive: &Archive, mut preview: Json, title: &str) -> Json {
    let limit = c.resources.get::<MemoryExports>().map(|memory| memory.limit);
    preview["bytes"] = json!(archive.bytes());
    preview["limit"] = json!(limit);
    preview["fits"] = json!(limit.is_none_or(|limit| archive.fits(limit).is_ok()));
    preview["suggested_name"] = json!(format!("{}.zip", sanitize(title, MAX_NAME_BYTES)));
    preview
}

fn plan_results(c: &Context<'_>, parameters: &Json) -> Result<Json, Error> {
    let batch = results(c, &params(parameters)?)?;
    let mut preview = crate::results_export::preview(&batch);
    if let Some(preview) = preview.as_object_mut() {
        // About a folder's own files; a ZIP starts empty.
        preview.remove("never_overwrite");
    }
    Ok(plan(c, &Archive(Contents::Results(batch)), preview, &format!("{} results", c.document.title())))
}

fn run_results(c: &Context<'_>, parameters: &Json) -> Result<Effect, Error> {
    let request: ResultsRequest = params(parameters)?;
    let batch = results(c, &request)?;
    write(c, Archive(Contents::Results(batch)), request.path, request.overwrite, request.background)
}

fn plan_card(c: &Context<'_>, parameters: &Json) -> Result<Json, Error> {
    let request: CardRequest = params(parameters)?;
    let (files, folder) = card(c, &request)?;
    let mut preview = planned_json(&files);
    preview["folder"] = folder_json(&folder);
    let title = c.document.canvases().get(&request.canvas).and_then(|canvas| canvas.nodes().get(&request.node)).map(|node| node.title.trim());
    let title = title.filter(|title| !title.is_empty()).unwrap_or(c.document.title());
    Ok(plan(c, &Archive(Contents::Card { plan: files, folder }), preview, title))
}

fn run_card(c: &Context<'_>, parameters: &Json) -> Result<Effect, Error> {
    let request: CardRequest = params(parameters)?;
    let (plan, folder) = card(c, &request)?;
    write(c, Archive(Contents::Card { plan, folder }), request.path, request.overwrite, request.background)
}

/// The folder export's `schema` for a preview of the ZIP: without where the files go.
fn selection(mut schema: Json) -> Json {
    if let Some(properties) = schema["properties"].as_object_mut() {
        properties.remove("destination");
        properties.remove("background");
    }
    if let Some(required) = schema["required"].as_array_mut() {
        required.retain(|name| name != "destination");
    }
    schema
}

/// [`selection`] with the ZIP to write.
fn with_file(schema: Json) -> Json {
    let mut schema = selection(schema);
    if let Some(properties) = schema["properties"].as_object_mut() {
        properties.extend([
            (
                "path".to_owned(),
                json!({"type":"string","minLength":1,"maxLength":crate::export::MAX_PATH_BYTES,
                    "description":"The absolute path of the ZIP to write; its folder must exist. Only the browser build does without: it downloads the ZIP."}),
            ),
            (
                "overwrite".to_owned(),
                json!({"type":"boolean","default":false,"description":"Replace a file already at path, once the new ZIP is complete; without it the export is refused."}),
            ),
            (
                "background".to_owned(),
                json!({"type":"boolean","default":false,"description":"Write on the background export worker and return {pending:id}; poll export.status and stop with export.cancel."}),
            ),
        ]);
    }
    if let Some(required) = schema["required"].as_array_mut() {
        required.push(json!("path"));
    }
    schema
}

const RESULTS_PLAN: &str = "{canvas,nodes?:NodeId[] (empty=all),history?:all|active (default all),targets?:[{node,generation,port?,item?}],template?:filename tokens,recipe?:bool} -> \
    the preview export.results_plan gives, of the same files saved as one ZIP, and {bytes: how much media, limit: most bytes this host can put in a ZIP or null, fits, suggested_name}. \
    Preview only. Needs no folder.";

const RESULTS_ZIP: &str = "Params of export.results_zip_plan and {path: absolute file path, overwrite?:bool, background?:bool} -> {bytes, counts, entries, manifest} or {pending:id}. \
    Saves the files export.results_start saves to an empty folder as one ZIP: the same names, order, recipes and workflow-results.json. Works on every system, any size (ZIP64). \
    A result that can't be read is reported in entries and the manifest, and the others are saved; when none can be, no file is written. A file already at path is refused, or with overwrite \
    replaced once the new ZIP is complete; a cancel or an error leaves nothing new. In the browser leave path out: the ZIP is downloaded, and may hold at most the plan's limit.";

const CARD_PLAN: &str = "Preview the ZIP of what an Export to folder card (media.export) would write. Params: {canvas:uuid, node:uuid, recipe?:bool}. Returns the entries of export.node_plan \
    with the names they get in the ZIP, and {folder: the card's subfolder inside the ZIP or null, with what some systems refuse in a folder name changed to _, bytes, limit, fits, suggested_name}. Needs no chosen folder.";

const CARD_ZIP: &str = "Write what an Export to folder card (media.export) describes as one ZIP. Params: {canvas:uuid, node:uuid, path: absolute file path, overwrite?:bool, background?:bool, recipe?:bool} -> \
    the result of export.node_run with {bytes, folder}, or {pending:id}. The names are those of a run into an empty folder, inside the card's subfolder; its on_collision setting then only \
    decides about two results with one name. path, overwrite and the browser are as in export.results_zip.";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "export.results_zip_plan",
            label: "Preview workflow results ZIP",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || selection(crate::results_export::schema()),
            params_doc: RESULTS_PLAN,
            enabled: |c, v| plan_results(c, v).map(|_| ()),
            run: |c, v| plan_results(c, v).map(|result| Effect::None { result }),
        },
        CommandSpec {
            id: "export.results_zip",
            label: "Save workflow results as ZIP",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || with_file(crate::results_export::schema()),
            params_doc: RESULTS_ZIP,
            enabled: |c, v| run_results(c, v).map(|_| ()),
            run: run_results,
        },
        CommandSpec {
            id: "export.node_zip_plan",
            label: "Preview card ZIP",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || selection(crate::node_export::schema()),
            params_doc: CARD_PLAN,
            enabled: |c, v| plan_card(c, v).map(|_| ()),
            run: |c, v| plan_card(c, v).map(|result| Effect::None { result }),
        },
        CommandSpec {
            id: "export.node_zip",
            label: "Export card as ZIP",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || with_file(crate::node_export::schema()),
            params_doc: CARD_ZIP,
            enabled: |c, v| run_card(c, v).map(|_| ()),
            run: run_card,
        },
    ]
}

#[cfg(test)]
mod tests;
