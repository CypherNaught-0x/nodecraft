//! Exporting a result to a file (#557): the native save dialog asks where (and whether to
//! replace a file already there), then `history.export` writes it on a worker. The dialog never blocks the
//! frame; the browser build says export needs the desktop app. Saving every item of a result
//! (#581) asks for a folder instead and never replaces a file already there. A Timeline's
//! interchange archive (#166) is asked for the same way and written by
//! `timeline.export_interchange`, and a Deck's slides (#692) by `deck.export` to one file, or by
//! `deck.export_images` as PNGs into a folder.
use super::NodeCraftApp;
use nodecraft_engine::results_export::ResultSelector;
use nodecraft_engine::session::DocumentLineage;
use nodecraft_types::{CanvasId, GenerationId, NodeId};
use serde_json::json;
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};
mod card;
pub(crate) use card::unavailable as card_unavailable;
#[cfg(not(target_arch = "wasm32"))]
mod close;
#[path = "results_save.rs"]
mod results_save;
mod work;
mod zip;
pub(crate) use zip::{button_label as zip_button_label, places as zip_places};

type Pick = Pin<Box<dyn Future<Output = Option<PathBuf>>>>;

/// One result to export, while its save dialog is open.
struct Pending {
    /// The project the result belongs to; another opened meanwhile gets nothing written.
    document: DocumentLineage,
    /// What to write: one file named by the dialog, or each item into the folder it picks.
    target: Target,
    future: Pick,
}

pub(super) enum Target {
    /// The command that writes the file and its params, without the path.
    File(&'static str, serde_json::Value),
    /// The folder workflow results go into, with what the preview showed.
    Results(serde_json::Value),
    /// The same as one ZIP (#1224).
    ResultsZip(serde_json::Value),
    /// The folder an Export to folder card (#746) writes into: a grant, not a parameter.
    Card(CanvasId, NodeId),
    /// The ZIP of what that card would write.
    CardZip(CanvasId, NodeId),
    /// The command that writes each file, its params without the path, and the suggested file
    /// name each is numbered from.
    Folder(&'static str, Vec<(serde_json::Value, String)>),
    /// Every slide of a deck as its own image, written by one `deck.export_images` with these
    /// params, so all of them are the deck as it is when the folder is chosen.
    Slides(serde_json::Value),
}

const BUSY: &str = "Another export is in progress; finish or cancel that first.";

/// Most numbers tried for one file before a folder export gives up on it.
const MAX_NUMBERS: usize = 1000;

/// The `history.export` params for item `item` of output `port` of a result.
pub(super) fn export_params(canvas: CanvasId, id: NodeId, generation: GenerationId, port: Option<String>, item: Option<usize>) -> serde_json::Value {
    let mut params = json!({"canvas": canvas, "id": id, "generation": generation});
    if let Some(port) = port {
        params["port"] = json!(port);
    }
    if let Some(item) = item {
        params["item"] = json!(item);
    }
    params
}

/// One image of an export plan, as the recipe preview takes it: its file name and its result.
fn recipe_target(canvas: CanvasId, entry: &serde_json::Value) -> (String, serde_json::Value) {
    let mut params = json!({"canvas": canvas, "id": entry["node"], "generation": entry["generation"], "port": entry["port"]});
    if !entry["item"].is_null() {
        params["item"] = entry["item"].clone();
    }
    (entry["file"].as_str().unwrap_or("image").to_owned(), params)
}

/// `name` numbered `n`: `result.png` becomes `result-2.png`.
pub(super) fn numbered(name: &str, n: usize) -> String {
    match name.rsplit_once('.') {
        Some((stem, extension)) => format!("{stem}-{n}.{extension}"),
        None => format!("{name}-{n}"),
    }
}

pub(super) struct Exports {
    pending: Option<Pending>,
    results: Option<results_save::State>,
    work: Option<work::Work>,
    /// Folders people chose for Export to folder cards (#746), and the card export running now.
    grants: card::Grants,
    card: Option<zip::Running>,
    /// A card export waiting for the person to agree to replace this many existing files.
    confirm: Option<(DocumentLineage, CanvasId, NodeId, u64)>,
    pub(super) runner: Option<Arc<dyn nodecraft_engine::save_runner::SaveRunner>>,
    rect: egui::Rect,
    pointer_owned: bool,
    #[cfg(not(target_arch = "wasm32"))]
    closing: close::Closing,
    /// Most media in a ZIP, where it is built in memory: the browser.
    pub(super) memory: Option<u64>,
    /// The name of the ZIP being built for a download.
    download: Option<String>,
    /// What tests got in place of a download.
    #[cfg(test)]
    pub(super) downloaded: Option<(String, Vec<u8>)>,
    /// What a browser that refuses a test's download says.
    #[cfg(test)]
    pub(super) refused: Option<String>,
    /// Tests answer the dialog with this path instead of opening one.
    #[cfg(test)]
    pub(super) answer: Option<PathBuf>,
}
impl Default for Exports {
    fn default() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let runner = Some(Arc::new(super::storage::ThreadSaves) as Arc<dyn nodecraft_engine::save_runner::SaveRunner>);
        #[cfg(target_arch = "wasm32")]
        let runner = None;
        Self {
            pending: None,
            results: None,
            work: None,
            grants: Default::default(),
            card: None,
            confirm: None,
            runner,
            rect: egui::Rect::NOTHING,
            pointer_owned: false,
            #[cfg(not(target_arch = "wasm32"))]
            closing: Default::default(),
            memory: cfg!(target_arch = "wasm32").then_some(nodecraft_engine::zip_export::BROWSER_LIMIT),
            download: None,
            #[cfg(test)]
            downloaded: None,
            #[cfg(test)]
            refused: None,
            #[cfg(test)]
            answer: None,
        }
    }
}

impl Exports {
    /// Whether an export runs, or a window for one is open.
    fn busy(&self) -> bool {
        self.pending.is_some() || self.work.is_some() || self.results.is_some() || self.card.is_some() || self.confirm.is_some()
    }
}

pub(super) struct Repaint(pub(super) egui::Context);
impl Wake for Repaint {
    fn wake(self: Arc<Self>) {
        crate::wake::wake(&self.0);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        crate::wake::wake(&self.0);
    }
}

impl NodeCraftApp {
    #[cfg(test)]
    pub(super) fn export_pending(&self) -> bool {
        self.exports.pending.is_some() || self.exports.work.is_some() || self.exports.results.is_some() || self.exports.card.is_some()
    }
    /// Asks where to save output `port` (item `item`) of result `generation` of node `id`,
    /// suggesting `name`. The browser has no such dialog and downloads it in a ZIP.
    pub(super) fn start_export(&mut self, canvas: CanvasId, id: NodeId, generation: GenerationId, port: Option<String>, item: Option<usize>, name: &str) {
        if self.exports.memory.is_some() {
            self.start_results_save_from(canvas, vec![ResultSelector { node: id, generation, port, item }]);
            return;
        }
        let mut params = export_params(canvas, id, generation, port, item);
        params["recipe"] = json!(self.include_recipe());
        self.pick_export(Target::File("history.export", params), name);
    }

    /// Asks where to save Timeline node `id`'s interchange archive, suggesting `name`.
    pub(super) fn start_interchange_export(&mut self, canvas: CanvasId, id: NodeId, name: &str) {
        self.pick_export(Target::File("timeline.export_interchange", json!({"canvas": canvas, "id": id})), name);
    }

    /// Saves from now on as in a browser, which has no files of its own.
    #[cfg(test)]
    pub(super) fn saves_as_a_browser(&mut self) {
        self.exports.runner = None;
        self.exports.memory = Some(nodecraft_engine::zip_export::BROWSER_LIMIT);
    }

    /// Asks for a folder and saves each of `targets` (output port, item, suggested name) of
    /// result `generation` of node `id` into it, numbered in order past files already there. The
    /// browser downloads them as one ZIP.
    pub(super) fn start_export_all(&mut self, canvas: CanvasId, id: NodeId, generation: GenerationId, targets: Vec<(Option<String>, Option<usize>, String)>) {
        if self.exports.memory.is_some() {
            let targets = targets.into_iter().map(|(port, item, _)| ResultSelector { node: id, generation, port, item });
            self.start_results_save_from(canvas, targets.collect());
            return;
        }
        let recipe = self.include_recipe();
        let files = targets
            .into_iter()
            .map(|(port, item, name)| {
                let mut params = export_params(canvas, id, generation, port, item);
                params["recipe"] = json!(recipe);
                (params, name)
            })
            .collect();
        self.pick_export(Target::Folder("history.export", files), "");
    }

    /// Asks where to save Deck node `id`'s slides: every slide as one PDF, one slide as a PNG,
    /// or several as PNGs into a folder, each named `stem` numbered.
    pub(super) fn start_deck_export(&mut self, canvas: CanvasId, id: NodeId, pdf: bool, slides: Vec<String>, stem: &str) {
        if pdf {
            self.pick_export(Target::File("deck.export", json!({"canvas": canvas, "id": id, "format": "pdf"})), &format!("{stem}.pdf"));
            return;
        }
        let name = format!("{stem}.png");
        if let [slide] = slides.as_slice() {
            self.pick_export(Target::File("deck.export", json!({"canvas": canvas, "id": id, "format": "png", "slide": slide})), &name);
            return;
        }
        self.pick_export(Target::Slides(json!({"canvas": canvas, "id": id, "name": stem})), "");
    }

    pub(super) fn pick_export(&mut self, target: Target, name: &str) {
        if self.exports.pending.is_some() || self.exports.work.is_some() || self.exports.results.is_some() || self.exports.card.is_some() {
            self.notice = self.notices.warning(BUSY);
            return;
        }
        let folder = matches!(target, Target::Folder(..) | Target::Slides(..) | Target::Results(..) | Target::Card(..));
        let future = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.export_pick(name, folder))) {
            Ok(Some(future)) => future,
            Ok(None) => {
                self.notice = Some("Exporting to a file works in the desktop app.".into());
                return;
            }
            Err(_) => {
                self.notice = self.notices.error("The save dialog failed; nothing was exported.");
                return;
            }
        };
        self.exports.pending = Some(Pending { document: self.session.document_lineage(), target, future });
    }

    #[cfg(all(not(test), not(target_arch = "wasm32")))]
    fn export_pick(&self, name: &str, folder: bool) -> Option<Pick> {
        // Built on the UI thread: AppKit finds its window here. The dialog asks before replacing.
        let dialog = rfd::AsyncFileDialog::new();
        if folder {
            let future = dialog.set_title("Export to a folder").pick_folder();
            return Some(Box::pin(async move { future.await.map(|folder| folder.path().to_path_buf()) }));
        }
        let dialog = match std::path::Path::new(name).extension().and_then(|extension| extension.to_str()) {
            Some("ncraft") => {
                let future = dialog.add_filter("NodeCraft project", &["ncraft"]).set_title("Save a copy of the project").set_file_name(name).save_file();
                return Some(Box::pin(async move { future.await.map(|file| file.path().to_path_buf()) }));
            }
            Some(extension @ nodecraft_engine::backup::EXTENSION) => {
                let future = dialog.add_filter("NodeCraft backup", &[extension]).set_title("Save the backup").set_file_name(name).save_file();
                return Some(Box::pin(async move { future.await.map(|file| file.path().to_path_buf()) }));
            }
            Some("zip") => dialog.add_filter("ZIP archive", &["zip"]),
            Some(extension) => dialog.add_filter("Result", &[extension]),
            None => dialog,
        };
        let future = dialog.set_title("Save result as").set_file_name(name).save_file();
        Some(Box::pin(async move { future.await.map(|file| file.path().to_path_buf()) }))
    }
    #[cfg(all(not(test), target_arch = "wasm32"))]
    fn export_pick(&self, _: &str, _: bool) -> Option<Pick> {
        None
    }
    #[cfg(test)]
    fn export_pick(&self, _: &str, _: bool) -> Option<Pick> {
        Some(Box::pin(std::future::ready(self.exports.answer.clone())))
    }

    /// Moves an open save dialog and any accepted background export along without waiting.
    pub(super) fn poll_export(&mut self, ctx: &egui::Context) {
        self.poll_export_work(ctx);
        self.step_zip(ctx);
        let Some(mut pending) = self.exports.pending.take() else {
            return;
        };
        let waker = Waker::from(Arc::new(Repaint(ctx.clone())));
        let mut cx = Context::from_waker(&waker);
        let path = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pending.future.as_mut().poll(&mut cx))) {
            Ok(Poll::Pending) => {
                self.exports.pending = Some(pending);
                return;
            }
            Ok(Poll::Ready(None)) => return,
            Ok(Poll::Ready(Some(path))) => path,
            Err(_) => {
                self.notice = self.notices.error("The save dialog failed; nothing was exported.");
                return;
            }
        };
        if !self.session.is_current_document(&pending.document) {
            self.notice = self.notices.warning("Another project opened while choosing where to save; nothing was exported.");
            return;
        }
        match pending.target {
            Target::Results(params) => self.results_folder(params, path),
            Target::ResultsZip(params) => {
                let name = work::short_name(&path);
                self.start_results_zip(params, Some(path), &name);
            }
            Target::Card(canvas, id) => self.card_folder_chosen(canvas, id, path),
            Target::CardZip(canvas, id) => {
                let name = work::short_name(&path);
                self.start_card_zip(canvas, id, Some(path), &name);
            }
            Target::File(command, mut params) => {
                params["path"] = json!(path);
                // The dialog already asked before replacing a file.
                params["overwrite"] = json!(true);
                if command == "library.export_element" {
                    // One small library entry, which has no background form.
                    self.notice = match self.session.dispatch(command, &params) {
                        Ok(_) => self.notices.success(format!("Exported {}.", work::short_name(&path))),
                        Err(error) => self.notices.error(error.message),
                    };
                    return;
                }
                self.exports.work = Some(work::Work::file(self, command, params, path));
                self.poll_export_work(ctx);
            }
            Target::Slides(mut params) => {
                params["folder"] = json!(path);
                self.exports.work = Some(work::Work::slides(self, params, path));
                self.poll_export_work(ctx);
            }
            Target::Folder(command, files) => {
                self.exports.work = Some(work::Work::folder(self, command, files, path));
                self.poll_export_work(ctx);
            }
        }
    }
}

fn font_notice(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => " 1 text layer used Lato because its font was unavailable.".into(),
        n => format!(" {n} text layers used Lato because their fonts were unavailable."),
    }
}

/// What a notice adds for text layers with characters no font here has.
fn gap_notice(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => " 1 text layer has characters no font here has; they are left out.".into(),
        n => format!(" {n} text layers have characters no font here has; they are left out."),
    }
}

/// What a notice adds for sources drawn as empty boxes.
fn empty_boxes(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => " 1 source had nothing to show and is an empty box.".into(),
        n => format!(" {n} sources had nothing to show and are empty boxes."),
    }
}
