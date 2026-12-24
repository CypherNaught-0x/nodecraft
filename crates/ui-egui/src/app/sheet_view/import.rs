//! Rows from a table (#1251): cells copied in a spreadsheet, or a CSV or TSV file that is chosen or
//! dropped, become rows of the open sheet. The table is read off the UI thread, a dialog shows where
//! each column goes and what comes of it (`dialog`), and `sheet.rows_import` adds the rows in one
//! undo step. Nothing here runs a row, and no file a cell names is opened.
use super::*;
use nodecraft_engine::sheet_cmds::{import as rows_import, template as rows_template};
use nodecraft_engine::table::{self, Encoding, Record, Source, Split, Table};
use nodecraft_nodes::generation;
use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};
use std::task::{Context, Poll, Waker};

mod columns;
mod dialog;
use columns::{ByHand, Places, Target, normal};

/// What a file that is chosen is read into: natively by a worker, in the browser before it gets here.
#[cfg(not(target_arch = "wasm32"))]
type Chosen = std::path::PathBuf;
#[cfg(target_arch = "wasm32")]
type Chosen = (String, Vec<u8>);
type Choosing = std::pin::Pin<Box<dyn Future<Output = Result<Option<Chosen>, String>>>>;
type Read = Result<Loaded, String>;

/// Copied text longer than this is read by a worker.
const INLINE: usize = 64 * 1024;
/// The most letters of a file's name shown.
const NAME_CHARS: usize = 60;
const PASTED: &str = "Copied cells";
/// What to do with the files of spreadsheet programs, which aren't text.
const WORKBOOK: &str = "This is a workbook. In the spreadsheet program, save the sheet as CSV and use that file, or copy its cells and paste them here.";

/// A table on its way into the open sheet.
#[derive(Default)]
pub(in crate::app) struct Import {
    waits: Option<Wait>,
    draft: Option<Box<Draft>>,
    /// What a test's file picker answers.
    #[cfg(test)]
    pub(in crate::app) answer: Option<std::path::PathBuf>,
}

#[cfg(test)]
impl Import {
    pub(in crate::app) fn waits_for_nothing(&self) -> bool {
        self.waits.is_none() && self.draft.is_none()
    }

    /// Whether a table is still being chosen or read.
    pub(in crate::app) fn is_reading(&self) -> bool {
        self.waits.is_some()
    }
}

enum Wait {
    Choosing(Choosing),
    /// Since when, in egui's seconds.
    Reading {
        name: String,
        since: f64,
        /// Where the reader puts what it read. It holds this too, until it is done or has failed.
        read: Arc<Mutex<Option<Read>>>,
    },
}

/// A table's text and what was made of it.
struct Loaded {
    name: String,
    text: Arc<str>,
    source: Source,
    encoding: Option<Encoding>,
    split: Split,
    table: Result<Table, String>,
}

impl Loaded {
    fn of(name: String, text: Arc<str>, source: Source, encoding: Option<Encoding>, known: &BTreeSet<String>) -> Self {
        let split = table::guess_split(&text, source, &|heading| known.contains(&normal(heading)));
        Self::split(name, text, source, encoding, split)
    }

    fn split(name: String, text: Arc<str>, source: Source, encoding: Option<Encoding>, split: Split) -> Self {
        let table = table::read(&text, split, source).map_err(|error| error.message);
        Self { name, text, source, encoding, split, table }
    }

    fn file(name: String, bytes: &[u8], known: &BTreeSet<String>) -> Read {
        let (text, encoding) = table::decode(bytes).map_err(|error| format!("{name} can\u{2019}t be used: {}.", error.message))?;
        if text.trim().is_empty() {
            return Err(format!("{name} is empty."));
        }
        let tabs = matches!(kind_of(&name), Some(FileKind::Table { tabs: true }));
        Ok(Self::of(name, text.into(), Source::File { tabs }, Some(encoding), known))
    }
}

/// What a file's name says it is, among what has to do with tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileKind {
    Table { tabs: bool },
    Workbook,
}

fn kind_of(name: &str) -> Option<FileKind> {
    match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "csv" => Some(FileKind::Table { tabs: false }),
        "tsv" | "tab" => Some(FileKind::Table { tabs: true }),
        "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" | "numbers" => Some(FileKind::Workbook),
        _ => None,
    }
}

/// A file's name for the dialog and for messages.
fn short_name(name: &str) -> String {
    let end = name.rsplit_once('.').map_or("", |(_, end)| end);
    if name.chars().count() <= NAME_CHARS {
        return name.to_owned();
    }
    let start: String = name.chars().take(NAME_CHARS.saturating_sub(8)).collect();
    // Its end says what it is.
    if end.len() <= 5 { format!("{start}\u{2026}.{end}") } else { format!("{start}\u{2026}") }
}

/// Reads the file at `path`, no more of it than a table may hold.
#[cfg(not(target_arch = "wasm32"))]
fn read_file(path: &std::path::Path, known: &BTreeSet<String>) -> Read {
    use std::io::Read as _;
    let name = short_name(&path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "The file".into()));
    if kind_of(&name) == Some(FileKind::Workbook) {
        return Err(WORKBOOK.into());
    }
    let unread = |_| format!("{name} can\u{2019}t be read. Check that the file is still there and that you may open it.");
    // A folder or a device is never opened: reading one may not end.
    if !std::fs::metadata(path).map_err(unread)?.is_file() {
        return Err(format!("{name} isn\u{2019}t a file."));
    }
    let mut bytes = Vec::new();
    // One more than allowed, so that the reader can say it is too much.
    let most = u64::try_from(table::MAX_FILE_BYTES).unwrap_or(u64::MAX).saturating_add(1);
    std::fs::File::open(path).map_err(unread)?.take(most).read_to_end(&mut bytes).map_err(unread)?;
    Loaded::file(name, &bytes, known)
}

/// What the dialog holds while it is open.
struct Draft {
    canvas: CanvasId,
    name: String,
    text: Arc<str>,
    source: Source,
    encoding: Option<Encoding>,
    split: Split,
    /// `None` while a worker splits the text anew.
    table: Option<Result<Table, String>>,
    headings: bool,
    /// What the rows of an empty sheet make.
    kind: Option<&'static str>,
    from_template: bool,
    template: String,
    places: Places,
    targets: Vec<Target>,
    by_hand: ByHand,
    names: Vec<String>,
    /// A column that is left out names files.
    files: bool,
    seed: NodeId,
    /// Counts what was changed, to know when `checked` is about something else.
    edits: u64,
    checked: Option<(u64, u64, Result<Checked, String>)>,
}

/// What a dry run says.
#[derive(Default)]
struct Checked {
    count: u64,
    unusable: u64,
    blank: u64,
    problem: Option<String>,
    /// Where, and what is wrong there.
    problems: Vec<(String, String)>,
    /// The first rows: the prompt, and the model and settings.
    preview: Vec<(String, String)>,
}

impl Draft {
    fn records(&self) -> &[Record] {
        match &self.table {
            Some(Ok(table)) => &table.records,
            _ => &[],
        }
    }

    fn heads(&self) -> Option<&[String]> {
        self.records().first().filter(|_| self.headings).map(|first| first.cells.as_slice())
    }

    fn rows(&self) -> &[Record] {
        self.records().get(usize::from(self.headings)..).unwrap_or_default()
    }

    fn columns(&self) -> usize {
        self.records().iter().map(|record| record.cells.len()).max().unwrap_or(0)
    }

    /// The variables of the template as far as it can be read, while the prompts come from it.
    fn variables(&self) -> Option<Vec<String>> {
        self.from_template.then(|| {
            rows_template::parse(&self.template).map(|pieces| rows_template::names(&pieces).into_iter().map(str::to_owned).collect()).unwrap_or_default()
        })
    }

    /// The models the rows name, lowercase.
    fn models(&self) -> BTreeSet<String> {
        let Some(at) = self.targets.iter().position(|target| *target == Target::Model) else { return BTreeSet::new() };
        self.rows().iter().filter_map(|row| row.cells.get(at)).map(|cell| cell.trim().to_lowercase()).filter(|cell| !cell.is_empty()).collect()
    }

    /// Puts the column `at` somewhere. A place takes one column: the one that had it is left out, and is
    /// returned.
    fn put(&mut self, at: usize, target: Target) -> Option<usize> {
        let had = self.targets.iter().position(|other| *other == target).filter(|had| target != Target::Out && *had != at);
        if let Some(had) = had.and_then(|had| self.targets.get_mut(had)) {
            *had = Target::Out;
        }
        if let Some(own) = self.targets.get_mut(at) {
            *own = target;
        }
        had
    }

    /// The columns that go somewhere, by their place in the table.
    fn mapped(&self) -> Vec<usize> {
        self.targets.iter().enumerate().filter(|(_, target)| **target != Target::Out).map(|(at, _)| at).collect()
    }

    /// The parameters of `sheet.rows_import`.
    fn params(&self) -> Json {
        let mapped = self.mapped();
        let mut columns = Vec::new();
        for target in &self.targets {
            let (to, name) = match target {
                Target::Out => continue,
                Target::Prompt => ("prompt", None),
                Target::Model => ("model", None),
                Target::Setting(name) => ("setting", Some(name)),
                Target::Variable(name) => ("variable", Some(name)),
            };
            let mut column = json!({"to": to});
            if let Some(name) = name {
                column["name"] = json!(name);
            }
            columns.push(column);
        }
        let mut rows = Vec::new();
        for row in self.rows() {
            let cells: Vec<Json> = mapped.iter().map(|at| Json::String(row.cells.get(*at).cloned().unwrap_or_default())).collect();
            rows.push(Json::Array(cells));
        }
        let mut params = json!({"canvas": self.canvas, "seed": self.seed, "columns": columns, "rows": rows, "skip_unusable": true});
        if self.from_template {
            params["template"] = json!(self.template);
        }
        if let Some(kind) = self.kind {
            params["kind"] = json!(kind);
        }
        params
    }

    /// What a dry run answered, in the words of this table: its row numbers and column names.
    fn read(&self, said: &Json) -> Checked {
        let mapped = self.mapped();
        let text = |value: &Json| value.as_str().unwrap_or_default().to_owned();
        let number = |value: &Json| value.as_u64().and_then(|n| usize::try_from(n).ok()).and_then(|n| n.checked_sub(1));
        let problems = said["problems"].as_array().into_iter().flatten().map(|problem| {
            let mut place = match number(&problem["row"]).and_then(|at| self.rows().get(at)) {
                Some(row) => format!("Row {}", row.number),
                None => "A row".to_owned(),
            };
            if let Some(name) = number(&problem["column"]).and_then(|at| mapped.get(at)).and_then(|at| self.names.get(*at)) {
                place.push_str(&format!(", {name}"));
            }
            if let Some(value) = problem["value"].as_str() {
                place.push_str(&format!(": \u{201c}{}\u{201d}", line(value)));
            }
            (place, sentence(&text(&problem["problem"])))
        });
        let preview = said["preview"].as_array().into_iter().flatten().map(|row| {
            let model = Some(text(&row["model"])).filter(|model| !model.is_empty());
            let settings = row["settings"].as_array().into_iter().flatten().map(|set| format!("{} {}", text(&set["label"]), text(&set["value"])));
            (text(&row["prompt"]), model.into_iter().chain(settings).collect::<Vec<_>>().join(" \u{b7} "))
        });
        Checked {
            count: said["count"].as_u64().unwrap_or(0),
            unusable: said["unusable"].as_u64().unwrap_or(0),
            blank: said["blank"].as_u64().unwrap_or(0),
            problem: said["problem"].as_str().map(sentence),
            problems: problems.collect(),
            preview: preview.collect(),
        }
    }
}

/// The engine's words as a sentence of their own.
fn sentence(text: &str) -> String {
    let mut chars = text.trim_end_matches('.').chars();
    let first = chars.next().map(|first| first.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", chars.as_str())
}

impl NodeCraftApp {
    /// Asks for a file with a table.
    pub(in crate::app) fn choose_table(&mut self) {
        if let Some(why) = self.files_refused() {
            self.notice = self.notices.warning(why);
            return;
        }
        // Asked twice, the picker that is open already answers. A browser may never say that one was
        // cancelled, so there the new one takes its place.
        if cfg!(not(target_arch = "wasm32")) && self.sheet.import.waits.is_some() {
            return;
        }
        #[cfg(test)]
        let choosing: Option<Choosing> = Some(Box::pin(std::future::ready(Ok(self.sheet.import.answer.take()))));
        #[cfg(all(not(test), target_arch = "wasm32"))]
        let choosing: Option<Choosing> = Some(Box::pin(crate::app::web_files::pick_table(table::MAX_FILE_BYTES as u64)));
        // Built on the UI thread: AppKit finds its window here.
        #[cfg(all(not(test), not(target_arch = "wasm32")))]
        let choosing: Option<Choosing> = std::panic::catch_unwind(|| {
            rfd::AsyncFileDialog::new().set_title("Choose a table").add_filter("Tables (CSV, TSV)", &["csv", "tsv", "tab", "txt"]).pick_file()
        })
        .ok()
        .map(|picked| Box::pin(async move { Ok(picked.await.map(|file| file.path().to_path_buf())) }) as Choosing);
        match choosing {
            Some(choosing) => self.sheet.import.waits = Some(Wait::Choosing(choosing)),
            None => self.notice = self.notices.error("The file picker could not be opened. Drop the file on the sheet instead."),
        }
    }

    /// Takes files dropped on the open sheet, or opened while it is, if they are a table; false leaves
    /// them to be added as sources.
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::app) fn take_table(&mut self, ctx: &egui::Context, files: &[std::path::PathBuf]) -> bool {
        let names: Vec<_> = files.iter().map(|file| file.file_name().unwrap_or_default().to_string_lossy()).collect();
        match (self.on_sheet().then(|| table_among(&names)).flatten(), files) {
            (None, _) => return false,
            (Some(Ok(())), [file]) => self.read_table_file(ctx, file.clone()),
            (Some(Err(why)), _) => self.notice = self.notices.warning(why),
            (Some(Ok(())), _) => {}
        }
        true
    }
    #[cfg(target_arch = "wasm32")]
    pub(in crate::app) fn take_table(&mut self, ctx: &egui::Context, files: &[(String, Option<web_sys::File>)]) -> bool {
        let names: Vec<_> = files.iter().map(|(name, _)| name.as_str().into()).collect();
        match (self.on_sheet().then(|| table_among(&names)).flatten(), files) {
            (None, _) => return false,
            (Some(Ok(())), [(_, Some(file))]) => {
                let read = crate::app::web_files::read_table(file.clone(), table::MAX_FILE_BYTES as u64);
                self.sheet.import.waits = Some(Wait::Choosing(Box::pin(read)));
                ctx.request_repaint();
            }
            (Some(Ok(())), _) => self.notice = self.notices.error("The browser couldn\u{2019}t read the file."),
            (Some(Err(why)), _) => self.notice = self.notices.warning(why),
        }
        true
    }

    /// What was pasted on the sheet while no text field had the keyboard. Copied cards are no table and
    /// have no place on a sheet.
    pub(super) fn paste_rows(&mut self, ctx: &egui::Context) {
        let ours = |event: &egui::Event| matches!(event, egui::Event::Paste(_));
        if self.keys.open
            || self.browser_providers.as_ref().is_some_and(|providers| providers.open)
            || egui::Popup::is_any_open(ctx)
            || !ctx.input(|input| input.events.iter().any(ours))
        {
            return;
        }
        let pasted = ctx.input_mut(|input| {
            let at = input.events.iter().rposition(ours)?;
            match input.events.remove(at) {
                egui::Event::Paste(text) => Some(text),
                _ => None,
            }
        });
        let Some(text) = pasted.filter(|text| !text.trim().is_empty()) else { return };
        if text.len() > table::MAX_BYTES {
            self.notice = self.notices.warning("The clipboard holds more than 8 MiB of text; copy fewer rows at once.");
            return;
        }
        if !matches!(crate::clipboard::parse(&text), crate::clipboard::Parsed::Text) {
            return;
        }
        if let Some(why) = self.files_refused() {
            self.notice = self.notices.warning(why);
            return;
        }
        let known = self.known_headings();
        #[cfg(not(target_arch = "wasm32"))]
        let files = self.image_paste.files_reader.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let aside = files.is_some() || text.len() > INLINE;
        #[cfg(target_arch = "wasm32")]
        let aside = false;
        self.read_table(ctx, PASTED.into(), aside, move || {
            // A file copied in the file manager is pasted as its name too.
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(Ok(Some(paths))) = files.map(|files| files()) {
                match paths.as_slice() {
                    [] => {}
                    [file] if kind_of(&file.to_string_lossy()).is_some() => return read_file(file, &known),
                    _ => return Err("Copied files aren\u{2019}t rows. Drop them on the sheet to add them as sources.".into()),
                }
            }
            Ok(Loaded::of(PASTED.into(), text.into(), Source::Pasted, None, &known))
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read_table_file(&mut self, ctx: &egui::Context, file: std::path::PathBuf) {
        let known = self.known_headings();
        let name = short_name(&file.file_name().unwrap_or_default().to_string_lossy());
        self.read_table(ctx, name, true, move || read_file(&file, &known));
    }

    /// Runs `read`, `aside` on a worker, and shows what comes of it.
    fn read_table(&mut self, ctx: &egui::Context, name: String, aside: bool, read: impl FnOnce() -> Read + Send + 'static) {
        let done = Arc::new(Mutex::new(None));
        let waits = Arc::clone(&done);
        let work = move || {
            let read = read();
            *done.lock().unwrap_or_else(PoisonError::into_inner) = Some(read);
        };
        let since = ctx.input(|input| input.time);
        self.sheet.import.waits = Some(Wait::Reading { name, since, read: waits });
        if !aside || cfg!(target_arch = "wasm32") {
            work();
            ctx.request_repaint();
            return;
        }
        let repaint = ctx.clone();
        let worker = std::thread::Builder::new().name("table".into()).spawn(move || {
            work();
            crate::wake::wake(&repaint);
        });
        if worker.is_err() {
            self.sheet.import.waits = None;
            self.notice = self.notices.error("The table can\u{2019}t be read now. Close other programs and try again.");
        }
    }

    /// Takes what was chosen or read.
    fn poll_table(&mut self, ctx: &egui::Context) {
        match self.sheet.import.waits.take() {
            None => {}
            Some(Wait::Choosing(mut choosing)) => {
                let waker = Waker::from(Arc::new(crate::app::first_start::Repaint(ctx.clone())));
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| choosing.as_mut().poll(&mut Context::from_waker(&waker)))) {
                    Ok(Poll::Pending) => self.sheet.import.waits = Some(Wait::Choosing(choosing)),
                    Ok(Poll::Ready(Ok(None))) => {}
                    #[cfg(not(target_arch = "wasm32"))]
                    Ok(Poll::Ready(Ok(Some(file)))) => self.read_table_file(ctx, file),
                    #[cfg(target_arch = "wasm32")]
                    Ok(Poll::Ready(Ok(Some((name, bytes))))) => {
                        let known = self.known_headings();
                        self.read_table(ctx, short_name(&name), false, move || Loaded::file(short_name(&name), &bytes, &known));
                    }
                    Ok(Poll::Ready(Err(why))) => self.notice = self.notices.error(why),
                    Err(_) => self.notice = self.notices.error("The file picker failed; nothing was added."),
                }
            }
            Some(Wait::Reading { name, since, read }) => {
                // Asked before looking: a reader that was gone then has left all it ever will.
                let gone = Arc::strong_count(&read) == 1;
                let got = read.lock().unwrap_or_else(PoisonError::into_inner).take();
                match got {
                    Some(Ok(loaded)) => self.table_read(loaded),
                    Some(Err(why)) => self.notice = self.notices.error(why),
                    None if gone => self.notice = self.notices.error(format!("{name} can\u{2019}t be read; nothing was added.")),
                    None => self.sheet.import.waits = Some(Wait::Reading { name, since, read }),
                }
            }
        }
    }

    /// Opens the dialog on a table that was read, or gives it the text split anew.
    fn table_read(&mut self, loaded: Loaded) {
        if let Some(draft) = self.sheet.import.draft.as_mut().filter(|draft| Arc::ptr_eq(&draft.text, &loaded.text)) {
            draft.split = loaded.split;
            draft.table = Some(loaded.table);
        } else {
            // A prompt that was being typed when a file was dropped is kept.
            self.commit_sheet_drafts();
            let Ok(seed) = self.sheet_seed() else {
                self.notice = self.notices.error("The rows can\u{2019}t be prepared now; try again.");
                return;
            };
            let template = self.sheet_template();
            let kind = self.last_row().is_none().then_some(generation::KIND);
            self.sheet.import.draft = Some(Box::new(Draft {
                canvas: self.canvas,
                name: loaded.name,
                text: loaded.text,
                source: loaded.source,
                encoding: loaded.encoding,
                split: loaded.split,
                table: Some(loaded.table),
                headings: false,
                kind,
                from_template: template.is_some(),
                template: template.unwrap_or_default(),
                places: Places::default(),
                targets: Vec::new(),
                by_hand: ByHand::default(),
                names: Vec::new(),
                files: false,
                seed,
                edits: 0,
                checked: None,
            }));
            self.notice = None;
        }
        let Some(mut draft) = self.sheet.import.draft.take() else { return };
        self.guess_columns(&mut draft, true);
        // A template that no column has a part in isn't what this table is for, nor is any if the table
        // has prompts of its own.
        let part = draft.targets.iter().any(|target| matches!(target, Target::Variable(_)));
        if draft.from_template && (!part || draft.places.has_prompts(draft.heads())) {
            draft.from_template = false;
            self.guess_columns(&mut draft, false);
        }
        self.sheet.import.draft = Some(draft);
    }

    /// Guesses where the columns go that nobody placed. With `fresh` the columns are others than before,
    /// and whether the first row is headings is guessed too.
    fn guess_columns(&self, draft: &mut Draft, fresh: bool) {
        draft.places = self.places(draft);
        if fresh {
            draft.by_hand = ByHand::default();
            let known = draft.places.known();
            // Words for files head a column too, where the text can't be phrases with commas between them.
            draft.headings = table::guess_headings(draft.records(), draft.split, draft.source, &|heading| known.contains(&normal(heading)))
                || (draft.split == Split::Tab && columns::heads_files(draft.records()));
        }
        draft.targets = draft.places.guess(draft.heads(), draft.rows(), draft.columns());
        for (at, target) in draft.by_hand.clone().all() {
            // A place that is gone, as a variable is without its template, takes nothing from the guess.
            if draft.places.holds(target) {
                draft.put(*at, target.clone());
            }
        }
        self.settle_columns(draft);
    }

    /// What follows from the columns' places and what they can be, after either has changed.
    fn settle_columns(&self, draft: &mut Draft) {
        draft.places = self.places(draft);
        let mut targets = std::mem::take(&mut draft.targets);
        draft.places.keep(&mut targets, draft.heads(), &draft.by_hand);
        draft.targets = targets;
        draft.names = columns::names(draft.heads(), draft.columns());
        draft.files = columns::leaves_files(&draft.targets, draft.heads(), draft.rows());
        draft.edits = draft.edits.saturating_add(1);
    }

    /// The row new ones copy.
    fn last_row(&self) -> Option<&Node> {
        let sheet = self.session.document().canvases().get(&self.canvas)?;
        nodecraft_engine::sheet_cmds::rows(sheet).last().copied()
    }

    /// The template of the sheet: the one being written, else the one the last row was made from.
    fn sheet_template(&self) -> Option<String> {
        let some = |text: &str| rows_template::parse(text).is_ok_and(|pieces| !rows_template::names(&pieces).is_empty());
        if let Some(open) = self.sheet.template.as_ref().map(|draft| &draft.text).filter(|text| some(text)) {
            return Some(open.clone());
        }
        let Value::Text(made) = self.last_row()?.config.get(nodecraft_exec::staleness::PROVENANCE_CONFIG)? else { return None };
        let made: Json = serde_json::from_str(made).ok()?;
        made["template"].as_str().filter(|text| some(text)).map(str::to_owned)
    }

    /// What the columns of `draft` can fill.
    fn places(&self, draft: &Draft) -> Places {
        let kind = self.last_row().map_or(draft.kind.unwrap_or(generation::KIND), |row| row.kind.as_str());
        let empty = || self.session.kinds().get(kind).ok()?.instantiate_instance(draft.seed, BTreeMap::new(), &nodecraft_types::ParamValues::new()).ok();
        let contract = match self.last_row() {
            Some(row) => tools::row_contract(&self.session, row),
            None => empty().and_then(|row| tools::row_contract(&self.session, &row)),
        };
        let mut settings: Vec<(String, String)> = Vec::new();
        let mut add = |spec: &nodecraft_types::ParamSpec| {
            let fits = !matches!(spec.control, nodecraft_types::ParamControl::Model | nodecraft_types::ParamControl::Asset { .. });
            let taken = matches!(spec.name.as_str(), generation::PROMPT | generation::MODEL) || settings.iter().any(|(name, _)| *name == spec.name);
            if fits && !taken {
                settings.push((spec.name.clone(), spec.label.clone()));
            }
        };
        contract.iter().flat_map(|contract| contract.parameter_groups()).flat_map(|group| &group.schema.params).for_each(&mut add);
        let mut models = BTreeSet::new();
        if let Ok(catalog) = self.session.generation_catalog() {
            let named = draft.models();
            let run = catalog.run_catalog();
            for model in catalog.models(kind) {
                let label = run.catalog().get(&model.id).map_or("", |known| known.label.as_str());
                let names = [model.id.as_str(), model.remote.as_str(), label].map(str::to_lowercase);
                if names.iter().any(|name| named.contains(name)) {
                    model.parameters.schema.params.iter().for_each(&mut add);
                }
                models.extend(names);
            }
        }
        models.remove("");
        Places { settings, variables: draft.variables(), models }
    }

    /// The headings that say something here, for a worker that reads a table.
    fn known_headings(&self) -> BTreeSet<String> {
        let kind = self.last_row().map_or(generation::KIND, |row| row.kind.as_str());
        let mut places = Places::default();
        let contract = self.last_row().and_then(|row| tools::row_contract(&self.session, row));
        let models = self.session.generation_catalog().into_iter().flat_map(|catalog| catalog.models(kind)).flat_map(|model| &model.parameters.schema.params);
        let own = contract.iter().flat_map(|contract| contract.parameter_groups()).flat_map(|group| &group.schema.params);
        places.settings = own.chain(models).map(|spec| (spec.name.clone(), spec.label.clone())).collect();
        places.variables = self
            .sheet_template()
            .and_then(|text| rows_template::parse(&text).ok())
            .map(|pieces| rows_template::names(&pieces).into_iter().map(str::to_owned).collect());
        places.known()
    }

    /// Splits the table's text anew.
    fn split_table(&mut self, ctx: &egui::Context, draft: &mut Draft, split: Split) {
        let (name, text, source, encoding) = (draft.name.clone(), Arc::clone(&draft.text), draft.source, draft.encoding);
        draft.split = split;
        draft.table = None;
        let large = text.len() > INLINE;
        self.read_table(ctx, name.clone(), large, move || Ok(Loaded::split(name, text, source, encoding, split)));
    }

    /// Tries the rows without adding them, when something has changed since the last time.
    fn check_table(&mut self, draft: &mut Draft) {
        let now = (self.session.revision(), draft.edits);
        if draft.checked.as_ref().is_some_and(|(revision, edits, _)| (*revision, *edits) == now) {
            return;
        }
        let said = if draft.rows().is_empty() {
            Err(if draft.headings { "There are no rows below the headings." } else { "There are no rows in this table." }.to_owned())
        } else if draft.mapped().is_empty() {
            Err("Say what at least one column is.".to_owned())
        } else {
            let mut params = draft.params();
            params["dry_run"] = json!(true);
            let said = rows_import::check_size(&params).and_then(|()| self.session.dispatch("sheet.rows_import", &params));
            said.map(|said| draft.read(&said)).map_err(|error| sentence(&error.message))
        };
        draft.checked = Some((now.0, now.1, said));
    }

    /// Adds the rows that can be used; false, with the reason in the dialog, if that fails.
    fn add_table(&mut self, draft: &mut Draft) -> bool {
        match self.session.dispatch("sheet.rows_import", &draft.params()) {
            Ok(added) => {
                let count = added["count"].as_u64().unwrap_or(0);
                let mut says = format!("Added {}.", rows_of(count));
                let left_out = added["unusable"].as_u64().unwrap_or(0).saturating_add(added["blank"].as_u64().unwrap_or(0));
                match left_out {
                    0 => {}
                    1 => says.push_str(" 1 row was left out."),
                    left => says.push_str(&format!(" {left} rows were left out.")),
                }
                self.notice = self.notices.notify(if left_out == 0 { NoticeKind::Success } else { NoticeKind::Warning }, says);
                true
            }
            Err(error) => {
                draft.checked = Some((self.session.revision(), draft.edits, Err(sentence(&error.message))));
                false
            }
        }
    }
}

/// Whether the one file held over the window is a table, where the system says so already.
pub(in crate::app) fn hovers(files: &[egui::HoveredFile]) -> bool {
    let table = |file: &egui::HoveredFile| file.path.as_ref().is_some_and(|path| matches!(kind_of(&path.to_string_lossy()), Some(FileKind::Table { .. })));
    matches!(files, [file] if table(file) || matches!(file.mime.as_str(), "text/csv" | "text/tab-separated-values"))
}

/// What files with these names are to a sheet: nothing special, one table, or why they can't be taken.
fn table_among(names: &[std::borrow::Cow<'_, str>]) -> Option<Result<(), &'static str>> {
    let kinds: Vec<FileKind> = names.iter().filter_map(|name| kind_of(name)).collect();
    match (kinds.as_slice(), names.len()) {
        ([], _) => None,
        ([FileKind::Table { .. }], 1) => Some(Ok(())),
        ([FileKind::Workbook], 1) => Some(Err(WORKBOOK)),
        _ => Some(Err("A table adds rows, one table at a time. Drop it without other files; nothing was added.")),
    }
}

fn rows_of(count: u64) -> String {
    if count == 1 { "1 row".to_owned() } else { format!("{count} rows") }
}
