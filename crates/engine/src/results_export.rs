//! Explicit workflow-result saves. Only a trusted, ephemeral ExportHost grants folder writes.
//! Plans snapshot history references/provenance; writes never run as graph edits or replay.
#[cfg(unix)]
use crate::recipe::store;
use crate::{
    commands::{CommandSpec, Context, Effect, params},
    local_export::ExportHost,
};
#[cfg(unix)]
use nodecraft_format::AssetStore;
use nodecraft_format::export::{ExportName, ExportRecipe, MAX_COLLISION_SUFFIX, MAX_ENTRIES, NameFields, OldRecipe, RecipeOutcome, Template};
use nodecraft_graph::{Generation, JobSettings, Node};
use nodecraft_types::{AssetRef, CanvasId, Error, ErrorKind, GenerationId, NodeId, Value};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::{collections::BTreeSet, io::Write, path::PathBuf};

pub const DEFAULT_TEMPLATE: &str = "{title}-{generation}-{index}";
pub(crate) const MAX_MANIFEST: usize = 4 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum History {
    #[default]
    All,
    Active,
}
/// One immutable historical output item; selecting it never changes active history.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResultSelector {
    pub node: NodeId,
    pub generation: GenerationId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    canvas: CanvasId,
    #[serde(default)]
    nodes: Vec<NodeId>,
    #[serde(default)]
    history: History,
    #[serde(default)]
    targets: Option<Vec<ResultSelector>>,
    destination: String,
    #[serde(default)]
    template: Option<String>,
    /// Store how each image was made with it.
    #[serde(default)]
    recipe: bool,
}
/// Which results to save and how to name them, wherever they go: a folder, or one ZIP (#1224).
pub(crate) struct Selection<'a> {
    pub canvas: CanvasId,
    pub nodes: &'a [NodeId],
    pub history: History,
    pub targets: Option<&'a [ResultSelector]>,
    pub template: Option<&'a str>,
    pub recipe: bool,
    /// Text the manifest must not repeat: where the files go.
    pub hide: &'a [&'a str],
}
#[doc(hidden)]
#[cfg_attr(not(unix), allow(dead_code))]
pub struct Plan {
    host: ExportHost,
    destination: PathBuf,
    batch: Batch,
}
impl Plan {
    /// The recipes it stores with its images.
    pub(crate) fn recipes(&self) -> impl Iterator<Item = &ExportRecipe> {
        self.batch.recipes()
    }
}
/// The files of one save, in the order they are written.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Batch {
    pub entries: Vec<Entry>,
    scope: History,
}
impl Batch {
    pub(crate) fn recipes(&self) -> impl Iterator<Item = &ExportRecipe> {
        self.entries.iter().filter_map(|entry| entry.recipe.as_ref())
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Entry {
    name: Option<ExportName>,
    asset: Option<AssetRef>,
    source: Source,
    provenance: Json,
    error: Option<String>,
    recipe: Option<ExportRecipe>,
    /// How large the stored media is; 0 when it can't be saved.
    pub bytes: u64,
}
/// What became of one file once it is in place.
pub(crate) struct Stored {
    pub file: String,
    pub bytes: u64,
    pub warning: Option<String>,
    pub recipe: Option<RecipeOutcome>,
    pub old_recipe: Option<OldRecipe>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Source {
    node: NodeId,
    generation: GenerationId,
    port: String,
    item: Option<usize>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileOutcome {
    #[serde(flatten)]
    source: Source,
    pub file: Option<String>,
    pub suggested_name: Option<String>,
    pub hash: Option<nodecraft_types::Blake3>,
    pub bytes: u64,
    pub state: String,
    pub reason: Option<String>,
    /// What became of the recipe, when one was asked for and the file is an image.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe: Option<RecipeOutcome>,
    /// What became of a recipe file that was there already, under this image's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_recipe: Option<OldRecipe>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub entries: Vec<FileOutcome>,
    pub manifest: Option<String>,
    pub manifest_error: Option<String>,
    pub cancelled: bool,
}
impl Report {
    pub fn written(&self) -> usize {
        self.entries.iter().filter(|e| e.state == "written").count()
    }
    pub fn failed(&self) -> usize {
        self.entries.iter().filter(|e| e.state == "failed").count()
    }
}
fn invalid(s: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, s)
}
struct Bounded {
    bytes: Vec<u8>,
    cap: usize,
}
impl Write for Bounded {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        if self.bytes.len().checked_add(part.len()).is_none_or(|n| n > self.cap) {
            return Err(std::io::Error::other("manifest capacity"));
        }
        self.bytes.try_reserve(part.len()).map_err(|_| std::io::Error::other("manifest allocation"))?;
        self.bytes.extend_from_slice(part);
        Ok(part.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn encoded(value: &impl Serialize, cap: usize) -> Result<Vec<u8>, Error> {
    let mut out = Bounded { bytes: Vec::new(), cap };
    serde_json::to_writer(&mut out, value).map_err(|_| invalid("The batch manifest is too large; select fewer results"))?;
    Ok(out.bytes)
}
fn sensitive(name: &str) -> bool {
    let key = name.to_ascii_lowercase().replace(['_', '-'], "");
    ["apikey", "authorization", "accesstoken", "refreshtoken", "password", "secret", "credential"].iter().any(|v| key.contains(v))
}
fn redact(value: &mut Json, hide: &[&str], depth: usize) {
    if depth > 32 {
        *value = Json::String("[unavailable]".into());
        return;
    }
    match value {
        Json::Object(map) => {
            if map.get("role").and_then(Json::as_str).is_some_and(sensitive) {
                map.insert("value".into(), Json::String("[redacted]".into()));
            }
            for (key, value) in map {
                if sensitive(key) {
                    *value = Json::String("[redacted]".into());
                } else {
                    redact(value, hide, depth + 1);
                }
            }
        }
        Json::Array(items) => {
            for value in items {
                redact(value, hide, depth + 1);
            }
        }
        Json::String(text) => {
            for place in hide.iter().filter(|place| !place.is_empty()) {
                if text.contains(place) {
                    *text = text.replace(place, "[destination]");
                }
            }
        }
        _ => {}
    }
}
fn provenance(generation: &Generation, fan: Option<usize>, hide: &[&str], remaining: &mut usize) -> Result<Json, Error> {
    let jobs: Vec<&JobSettings> = generation.settings.iter().filter(|s| fan.is_none_or(|n| s.item.is_none_or(|i| i as usize == n))).collect();
    #[derive(Serialize)]
    struct Recorded<'a> {
        origin: &'a str,
        input_hash: Option<nodecraft_types::Blake3>,
        jobs: Vec<&'a JobSettings>,
    }
    let source = Recorded { origin: if jobs.is_empty() { "not_recorded" } else { "recorded_history" }, input_hash: generation.input_hash, jobs };
    let bytes = encoded(&source, (*remaining).min(MAX_MANIFEST))?;
    let mut value: Json = serde_json::from_slice(&bytes).map_err(|_| invalid("The recorded result provenance is invalid"))?;
    redact(&mut value, hide, 0);
    let bytes = encoded(&value, *remaining)?;
    *remaining = remaining.checked_sub(bytes.len()).ok_or_else(|| invalid("The batch provenance is too large; select fewer results"))?;
    Ok(value)
}
struct Builder<'a, 'b> {
    context: &'a Context<'b>,
    template: Template,
    entries: Vec<Entry>,
    remaining: usize,
    hide: &'a [&'a str],
    recipe: bool,
}
impl Builder<'_, '_> {
    fn add(&mut self, node: &Node, generation: &Generation, port: &str, item: Option<usize>, fan: Option<usize>, value: &Value) -> Result<(), Error> {
        let Value::Media(asset) = value else {
            return Ok(());
        };
        let mime = asset.mime.essence();
        if !(mime.starts_with("image/") || mime.starts_with("audio/") || mime.starts_with("video/") || mime.starts_with("model/") || mime == "application/pdf")
        {
            return Ok(());
        }
        if self.entries.len() >= MAX_ENTRIES {
            return Err(invalid("A save includes at most 256 media files; select fewer cards or active results"));
        }
        let source = Source { node: node.id, generation: generation.id, port: port.into(), item };
        let name = self.template.render(
            &NameFields {
                index: self.entries.len() as u32 + 1,
                node: node.id,
                generation: Some(generation.id),
                kind: &node.kind,
                title: if node.title.trim().is_empty() { &node.kind } else { &node.title },
                output: port,
                item: item.and_then(|n| u32::try_from(n).ok()),
                hash: Some(asset.hash),
            },
            mime,
        );
        let (name, error) = match name {
            Ok(name) => (Some(name), None),
            Err(_) => (None, Some("The card or output needs a safe filename; remove path separators and '..'".into())),
        };
        let stored = self.context.assets.descriptor(&asset.hash);
        let error = error.or_else(|| stored.is_none().then(|| "This result's stored media is missing".into()));
        let bytes = stored.filter(|_| error.is_none()).map_or(0, |stored| stored.bytes);
        let provenance = provenance(generation, fan, self.hide, &mut self.remaining)?;
        let recipe = self.recipe.then(|| crate::recipe::for_export(self.context, &node.kind, generation, fan, asset)).flatten();
        self.entries.push(Entry { name, asset: Some(asset.clone()), source, provenance, error, recipe, bytes });
        Ok(())
    }
}
/// Refuses a selection that means nothing or asks for too much, before anything is looked up.
pub(crate) fn check(request: &Selection<'_>) -> Result<(), Error> {
    let targets = request.targets.unwrap_or_default();
    if request.targets.is_some() && targets.is_empty() {
        return Err(invalid("Choose at least one explicit history result"));
    }
    if request.nodes.len() > 256 || targets.len() > MAX_ENTRIES {
        return Err(invalid("Select at most 256 cards or explicit results"));
    }
    if targets.iter().any(|t| t.port.as_ref().is_some_and(|p| p.len() > 256) || t.item.is_some_and(|i| i >= crate::export_leaves::MAX_VISITED)) {
        return Err(invalid("The requested output or item is out of bounds"));
    }
    if !targets.is_empty() && !request.nodes.is_empty() {
        return Err(invalid("Choose cards or explicit history targets, not both"));
    }
    Ok(())
}
fn build(c: &Context<'_>, parameters: &Json, write: bool) -> Result<Plan, Error> {
    let request: Request = params(parameters)?;
    let selection = Selection {
        canvas: request.canvas,
        nodes: &request.nodes,
        history: request.history,
        targets: request.targets.as_deref(),
        template: request.template.as_deref(),
        recipe: request.recipe,
        hide: &[request.destination.as_str()],
    };
    check(&selection)?;
    let host = c.resources.get::<ExportHost>().ok_or_else(|| Error::new(ErrorKind::Unsupported, nodecraft_format::export::reasons::NO_HOST))?;
    let destination = host.destination(&request.destination, write)?;
    Ok(Plan { host: host.clone(), destination, batch: select(c, &selection)? })
}
/// The files a checked selection stands for, each with its name, its media and where it came from.
pub(crate) fn select(c: &Context<'_>, request: &Selection<'_>) -> Result<Batch, Error> {
    let targets = request.targets.unwrap_or_default();
    let template = Template::parse(request.template.unwrap_or(DEFAULT_TEMPLATE))?;
    let canvas = c.document.canvases().get(&request.canvas).ok_or_else(|| invalid("The canvas is no longer available"))?;
    let selected: BTreeSet<_> = request.nodes.iter().copied().collect();
    if selected.len() != request.nodes.len() || selected.iter().any(|n| !canvas.nodes().contains_key(n)) {
        return Err(invalid("The selected cards are duplicated or no longer available"));
    }
    let mut builder = Builder { context: c, template, entries: Vec::new(), remaining: MAX_MANIFEST - 256 * 1024, hide: request.hide, recipe: request.recipe };
    let mut budget = crate::export_leaves::Budget::default();
    if !targets.is_empty() {
        for target in targets {
            let node = canvas.nodes().get(&target.node).ok_or_else(|| invalid("The card of the requested result is unavailable"))?;
            let generation = node.history.iter().find(|g| g.id == target.generation).ok_or_else(|| invalid("The requested history result is unavailable"))?;
            let leaf = crate::export_leaves::result_value(c, request.canvas, node.id, target.generation, target.port.as_deref(), target.item, &mut budget)?;
            let port = target.port.as_deref().or_else(|| node.outputs.first().map(|p| p.name.as_str())).ok_or_else(|| invalid("The result has no output"))?;
            builder.add(node, generation, port, leaf.item, leaf.fan, leaf.value)?;
        }
    } else {
        for node in canvas.nodes().values().filter(|n| selected.is_empty() || selected.contains(&n.id)) {
            for generation in &node.history {
                budget.charge()?;
                if matches!(request.history, History::Active) && Some(generation.id) != node.active {
                    continue;
                }
                for (output, value) in generation.outputs.iter().enumerate() {
                    let fallback = format!("output-{output}");
                    let port = if generation.outputs.len() == node.outputs.len() {
                        node.outputs.get(output).map(|p| p.name.as_str()).unwrap_or(&fallback)
                    } else {
                        &fallback
                    };
                    for leaf in crate::export_leaves::iter(value, !generation.items.is_empty(), &mut budget) {
                        let leaf = leaf?;
                        builder.add(node, generation, port, leaf.item, leaf.fan, leaf.value)?;
                    }
                }
            }
        }
    }
    if builder.entries.is_empty() {
        return Err(invalid("The chosen cards or results contain no saved media results"));
    }
    Ok(Batch { entries: builder.entries, scope: request.history })
}
pub(crate) fn preview(plan: &Batch) -> Json {
    json!({"total":plan.entries.len(),"ready":plan.entries.iter().filter(|e|e.error.is_none()).count(),"history":plan.scope,"never_overwrite":true,
        "names_may_receive_suffix":true,"manifest":"workflow-results.json","recipes":plan.entries.iter().filter(|e|matches!(e.recipe,Some(ExportRecipe::Text(_)))).count(),
        "images":plan.entries.iter().filter(|e|e.recipe.is_some()).take(8).map(|e|json!({"node":e.source.node,"generation":e.source.generation,"port":e.source.port,"item":e.source.item,"file":e.name.as_ref().map(ExportName::file_name)})).collect::<Vec<_>>(),"examples":plan.entries.iter().take(8).map(|e|json!({"node":e.source.node,"generation":e.source.generation,"file":e.name.as_ref().map(ExportName::file_name),"error":e.error})).collect::<Vec<_>>()})
}
pub(crate) fn schema() -> Json {
    let uuid = json!({"type":"string","format":"uuid"});
    json!({"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","additionalProperties":false,"required":["canvas","destination"],"properties":{
        "canvas":uuid,"nodes":{"type":"array","maxItems":256,"items":uuid},"history":{"enum":["all","active"]},"destination":{"type":"string","minLength":1,"maxLength":4096},"template":{"type":"string","minLength":1,"maxLength":128},"recipe":{"type":"boolean"},
        "targets":{"type":"array","maxItems":MAX_ENTRIES,"items":{"type":"object","additionalProperties":false,"required":["node","generation"],"properties":{"node":uuid,"generation":uuid,"port":{"type":"string","maxLength":256},"item":{"type":"integer","minimum":0,"maximum":crate::export_leaves::MAX_VISITED-1}}}}}})
}
pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "export.results_plan",
            label: "Preview workflow result save",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{canvas,nodes?:NodeId[] (empty=all),history?:all|active (default all),targets?:[{node,generation,port?,item?}],destination:absolute authorized folder,template?:filename tokens,recipe?:bool} -> {total,ready,recipes,images,examples,manifest}. With recipe, each image keeps how it was made, as history.export stores it; recipes counts those that have one, and images lists the first few so export.recipe_preview can show theirs. Preview only; explicit targets and nodes are mutually exclusive. item is the depth-first export-leaf index counting all non-list values. Stored original extensions, never overwrite, historical settings only.",
            enabled: |c, v| build(c, v, false).map(|_| ()),
            run: |c, v| build(c, v, false).map(|p| Effect::None { result: preview(&p.batch) }),
        },
        CommandSpec {
            id: "export.results_start",
            label: "Save workflow results to folder",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "Same params as export.results_plan -> {pending:id}. Requires a trusted host folder grant and background export runner. Saves immutable historical media plus a manifest without overwrite; export.status reports progress/outcome, export.cancel stops pending work. No dialogs, graph changes, undo or automatic replay.",
            enabled: |c, v| build(c, v, true).map(|_| ()),
            run: |c, v| build(c, v, true).map(|plan| Effect::ResultsExport { plan: Box::new(plan) }),
        },
    ]
}

/// The first free name for `name`: itself, or with a number. `take` answers `None` for one that is
/// in use, and what it did with a free one.
pub(crate) fn numbered<T>(name: &ExportName, mut take: impl FnMut(String) -> Result<Option<T>, Error>) -> Result<T, Error> {
    for number in 1..=MAX_COLLISION_SUFFIX {
        let file = if number == 1 { name.file_name() } else { name.with_suffix(number) };
        if let Some(done) = take(file)? {
            return Ok(done);
        }
    }
    Err(invalid("Too many files already use this name; choose a different pattern"))
}
impl Report {
    pub(crate) fn new() -> Self {
        Self { entries: Vec::new(), manifest: None, manifest_error: None, cancelled: false }
    }
    /// Saves the next file with `store` and records what became of it, unless the save was
    /// cancelled or the file can't be saved. The outer error of `store` ends the whole save; the
    /// inner one is this file's.
    pub(crate) fn save(
        &mut self,
        entry: &Entry,
        store: impl FnOnce(&ExportName, &AssetRef, Option<&ExportRecipe>) -> Result<Result<Stored, Error>, Error>,
    ) -> Result<(), Error> {
        let mut outcome = FileOutcome {
            source: entry.source.clone(),
            file: None,
            suggested_name: entry.name.as_ref().map(ExportName::file_name),
            hash: entry.asset.as_ref().map(|a| a.hash),
            bytes: 0,
            state: "not_started".into(),
            reason: None,
            recipe: None,
            old_recipe: None,
        };
        if !self.cancelled {
            if let Some(reason) = &entry.error {
                outcome.state = "failed".into();
                outcome.reason = Some(reason.clone());
            } else if let (Some(name), Some(asset)) = (&entry.name, &entry.asset) {
                match store(name, asset, entry.recipe.as_ref())? {
                    Ok(stored) => {
                        outcome.file = Some(stored.file);
                        outcome.bytes = stored.bytes;
                        outcome.reason = stored.warning;
                        outcome.recipe = stored.recipe;
                        outcome.old_recipe = stored.old_recipe;
                        outcome.state = "written".into();
                    }
                    Err(error) if nodecraft_format::asset_source::TransferCancel::is_cancellation(&error) => {
                        self.cancelled = true;
                    }
                    Err(error) => {
                        outcome.state = "failed".into();
                        outcome.reason = Some(error.message);
                    }
                }
            }
        }
        self.entries.push(outcome);
        Ok(())
    }
    /// The manifest of what was saved: `workflow-results.json`.
    pub(crate) fn manifest(&self, batch: &Batch) -> Result<Vec<u8>, Error> {
        let manifest = json!({"version":1,"history":batch.scope,"cancelled":self.cancelled,"entries":self.entries.iter().zip(&batch.entries).map(|(outcome,entry)|json!({"result":outcome,"provenance":entry.provenance})).collect::<Vec<_>>()});
        encoded(&manifest, MAX_MANIFEST)
    }
}
pub(crate) fn manifest_name() -> ExportName {
    ExportName { stem: "workflow-results".into(), extension: Some("json".into()) }
}

#[cfg(unix)]
pub(crate) fn run(assets: &AssetStore, plan: Plan, control: &crate::export_job::Control) -> Result<Report, Error> {
    let destination = plan.host.pinned_destination(&plan.destination)?;
    let mut report = Report::new();
    let total = plan.batch.entries.len();
    let tell = |report: &Report| control.progress(report.entries.len() as u32, total as u32, report.written() as u32, report.failed() as u32);
    for entry in &plan.batch.entries {
        report.cancelled |= control.cancel.check().is_err();
        if !report.cancelled && entry.error.is_none() {
            tell(&report);
        }
        report.save(entry, |name, asset, recipe| {
            let mut copied = store::Copied::Done(None);
            let written = publish_numbered(&destination, name, &control.cancel, |file| {
                let (bytes, done) = copy(assets, asset, recipe, file, &control.cancel)?;
                copied = done;
                Ok(bytes)
            });
            Ok(written.map(|(file, bytes, warning)| {
                let recipe = match copied {
                    store::Copied::Done(done) => done,
                    store::Copied::Beside(text) => Some(beside(&destination, &file, text)),
                };
                let own = matches!(recipe, Some(RecipeOutcome::Sidecar { .. }));
                let old_recipe = if own { None } else { destination.clear_old(&store::sidecar_name(&file), false) };
                Stored { file, bytes, warning, recipe, old_recipe }
            }))
        })?;
        tell(&report);
    }
    // Write even a cancelled batch's actual completed names, under the same grant. This
    // bounded final bookkeeping is observed by the quit watch; no further media starts.
    report.cancelled |= control.cancel.check().is_err();
    let bytes = match report.manifest(&plan.batch) {
        Ok(bytes) => bytes,
        Err(error) => {
            report.manifest_error = Some(error.message);
            return Ok(report);
        }
    };
    control.finalizing();
    let final_cancel = nodecraft_format::asset_source::TransferCancel::default();
    match publish_numbered(&destination, &manifest_name(), &final_cancel, |file| {
        file.write_all(&bytes).map_err(|e| crate::export::io_error(e.kind()))?;
        Ok(bytes.len() as u64)
    }) {
        Ok((name, _, warning)) => {
            report.manifest = Some(name);
            report.manifest_error = warning;
        }
        Err(e) => report.manifest_error = Some(e.message),
    }
    Ok(report)
}
#[cfg(not(any(unix, target_arch = "wasm32")))]
pub(crate) fn run(_: &nodecraft_format::AssetStore, _: Plan, _: &crate::export_job::Control) -> Result<Report, Error> {
    Err(Error::new(ErrorKind::Unsupported, "Secure folder saving requires descriptor-relative export support; save the results as a ZIP on this platform"))
}

#[cfg(unix)]
fn publish_numbered(
    destination: &crate::local_export::secure::Destination<'_>,
    name: &ExportName,
    cancel: &nodecraft_format::asset_source::TransferCancel,
    mut fill: impl FnMut(&mut std::fs::File) -> Result<u64, Error>,
) -> Result<(String, u64, Option<String>), Error> {
    numbered(name, |file| {
        cancel.check()?;
        if destination.occupied(&file)? {
            return Ok(None);
        }
        match destination.publish_new(&file, cancel, |out| fill(out)) {
            Ok((bytes, warning)) => Ok(Some((file, bytes, warning))),
            Err(e) if crate::export::name_conflict(&e) => Ok(None),
            Err(e) => Err(e),
        }
    })
}
/// The recipe file beside a saved image. The image is already in place, so this small write
/// finishes even when the save was cancelled meanwhile. It never replaces a file; one that
/// already holds this very recipe is as good as written.
#[cfg(unix)]
fn beside(destination: &crate::local_export::secure::Destination<'_>, image: &str, text: &str) -> RecipeOutcome {
    let file = store::sidecar_name(image);
    if destination.holds(&file, text) {
        return RecipeOutcome::Sidecar { file };
    }
    let written = destination.publish_new(&file, &Default::default(), |out| {
        out.write_all(text.as_bytes()).map_err(|e| crate::export::io_error(e.kind()))?;
        Ok(text.len() as u64)
    });
    match written {
        Ok(_) => RecipeOutcome::Sidecar { file },
        Err(error) => store::not_saved(&error),
    }
}
#[cfg(unix)]
fn copy<'a>(
    assets: &AssetStore,
    asset: &AssetRef,
    recipe: Option<&'a ExportRecipe>,
    file: &mut std::fs::File,
    cancel: &nodecraft_format::asset_source::TransferCancel,
) -> Result<(u64, store::Copied<'a>), Error> {
    let lease = crate::export::Wait::worker(cancel).read(|| assets.open_export_verified(asset, cancel, &Default::default()))?;
    store::copy(asset, recipe, file, |out| lease.copy_to(out, cancel, &Default::default()))
}

#[cfg(all(test, unix))]
mod tests;
#[cfg(all(test, not(unix)))]
#[test]
fn results966_non_unix_refuses_before_any_folder_write() {
    let dir = tempfile::tempdir().unwrap();
    let host = ExportHost::authorize(dir.path()).unwrap();
    let mut session = crate::Session::new(nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([96; 16]), "Public workflow").unwrap()).unwrap();
    let error = crate::local_export::dispatch_with_host(
        &mut session,
        &host,
        "export.results_start",
        &json!({"canvas":CanvasId::from_bytes([96;16]),"destination":dir.path()}),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(error.message.contains("descriptor-relative"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
