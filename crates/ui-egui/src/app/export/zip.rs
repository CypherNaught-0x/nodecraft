//! Results as one ZIP (#1224), offered wherever results are saved to a folder and in its place
//! where folders can't be written (Windows, the browser). The desktop app asks for the file, then
//! `export.results_zip` or `export.node_zip` writes it on the export worker. The browser can't
//! write files: the session builds the ZIP in memory, a file for each frame, and it is downloaded.
use super::{NodeCraftApp, Target, results_save::State};
use crate::app::library_saved::size;
use crate::controls;
use crate::theme::Tokens;
use crate::type_roles::Role;
use nodecraft_engine::export_job::{ExportResult, ExportStatus, ExportWatch};
use nodecraft_engine::zip_export::MemoryExports;
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};

/// A card's export under way.
pub(super) struct Running {
    pub watch: ExportWatch,
    /// The folder's name, or the ZIP's.
    pub place: String,
    pub zip: bool,
}

/// The label of a button that saves a ZIP: it asks where, or the browser downloads it.
pub(crate) fn button_label() -> &'static str {
    if cfg!(target_arch = "wasm32") { "Download as ZIP" } else { "Save as ZIP…" }
}

/// Where results can be saved here, for the end of a sentence.
pub(crate) fn places() -> &'static str {
    if super::card_unavailable().is_none() { "to a folder or as one ZIP" } else { "as one ZIP" }
}

/// Why the ZIP `plan` describes can't be made here, if it can't.
pub(super) fn too_large(plan: &Value) -> Option<String> {
    let limit = plan["limit"].as_u64().filter(|_| plan["fits"] == json!(false))?;
    Some(format!("A ZIP made in the browser holds up to {}. Choose fewer results, or use the desktop app.", size(limit)))
}

/// "1 file", "3 files".
pub(super) fn files(count: u64) -> String {
    if count == 1 { "1 file".to_owned() } else { format!("{count} files") }
}

/// How far a ZIP is.
pub(super) fn progress(ui: &mut egui::Ui, status: &ExportStatus, t: &Tokens) {
    let Some(archive) = status.archive else {
        ui.label(Role::Name.text("Waiting for the background worker…", t.text));
        return;
    };
    let words =
        format!("{} of {} • {} of {}", archive.completed_media, files(archive.total_media as u64), size(archive.copied_bytes), size(archive.total_bytes));
    ui.label(Role::Name.text(words, t.text));
    let ratio = if archive.total_bytes == 0 { 0.0 } else { archive.copied_bytes as f64 / archive.total_bytes as f64 };
    controls::progress(ui, t, ratio as f32);
}

impl NodeCraftApp {
    /// Tells the session whether this window writes files or has to build a ZIP in memory.
    pub(super) fn zip_host(&mut self) {
        self.session.swap_resource(self.exports.memory.map(|limit| MemoryExports { limit }));
    }

    /// Asks for the file, or in the browser starts the download, that `target` is then saved to.
    pub(super) fn pick_zip(&mut self, target: Target, name: &str, ctx: &egui::Context) {
        if self.exports.memory.is_none() {
            self.pick_export(target, name);
            return;
        }
        let started = match target {
            Target::ResultsZip(params) => self.start_results_zip(params, None, name),
            Target::CardZip(canvas, id) => self.start_card_zip(canvas, id, None, name),
            _ => return,
        };
        if started {
            self.exports.download = Some(name.to_owned());
            ctx.request_repaint();
        }
    }

    /// Dispatches `command` for the ZIP at `path`, or without one for a download; `None` when it
    /// was refused, which a notice says.
    pub(super) fn dispatch_zip(&mut self, command: &str, mut params: Value, path: Option<PathBuf>) -> Option<ExportWatch> {
        self.zip_host();
        if let Some(runner) = &self.exports.runner {
            self.session.set_export_runner(Arc::clone(runner));
        }
        params["background"] = json!(true);
        if let Some(path) = path {
            params["path"] = json!(path);
            // The dialog already asked before replacing a file.
            params["overwrite"] = json!(true);
        }
        if let Err(error) = self.session.dispatch(command, &params) {
            self.notice = self.notices.error(error.message);
            return None;
        }
        self.session.export_watch()
    }

    /// Adds the next file to a ZIP being built in memory, and downloads the finished one.
    pub(super) fn step_zip(&mut self, ctx: &egui::Context) {
        if self.exports.download.is_none() {
            return;
        }
        let made = self.session.step_export();
        if self.session.export_status().is_some_and(|status| status.result.is_none()) {
            ctx.request_repaint();
            return;
        }
        let name = self.exports.download.take();
        if let (Some(name), Some(bytes)) = (name, made)
            && let Err(message) = self.download_zip(&name, bytes)
        {
            self.download_failed(message);
        }
    }

    /// The ZIP was made but nobody got it. Whoever shows how the export went says that instead: this
    /// runs before the windows of this frame, which would find it finished.
    fn download_failed(&mut self, message: String) {
        if let Some(State::Working(_, zipped)) = &mut self.exports.results {
            let error = Error::new(ErrorKind::Internal, message);
            self.exports.results = Some(State::Done(ExportResult::Failed { error, name_taken: false }, zipped.take()));
        } else {
            self.exports.card = None;
            self.notice = self.notices.error(message);
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn download_zip(&mut self, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        crate::app::web_files::download(name, &bytes)
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn download_zip(&mut self, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        #[cfg(test)]
        {
            if let Some(message) = self.exports.refused.take() {
                return Err(message);
            }
            self.exports.downloaded = Some((name.to_owned(), bytes));
            Ok(())
        }
        #[cfg(not(test))]
        {
            let _ = (name, bytes);
            Err("Only the browser downloads a ZIP; save it to a file instead.".into())
        }
    }

    /// The card's *Save as ZIP…*: what the card would write into a folder, as one file.
    pub(in crate::app) fn export_card_zip(&mut self, id: NodeId, ctx: &egui::Context) {
        if self.exports.busy() {
            self.notice = self.notices.warning(super::BUSY);
            return;
        }
        self.zip_host();
        let plan = match self.session.dispatch("export.node_zip_plan", &json!({"canvas": self.canvas, "node": id})) {
            Ok(plan) => plan,
            Err(error) => {
                self.notice = self.notices.error(error.message);
                return;
            }
        };
        if let Some(why) = too_large(&plan) {
            self.notice = self.notices.error(why);
            return;
        }
        let name = plan["suggested_name"].as_str().unwrap_or("results.zip").to_owned();
        self.pick_zip(Target::CardZip(self.canvas, id), &name, ctx);
    }

    /// Whether the export started.
    pub(super) fn start_card_zip(&mut self, canvas: CanvasId, id: NodeId, path: Option<PathBuf>, name: &str) -> bool {
        let params = json!({"canvas": canvas, "node": id, "recipe": self.include_recipe()});
        let watch = self.dispatch_zip("export.node_zip", params, path);
        let started = watch.is_some();
        if let Some(watch) = watch {
            self.exports.card = Some(Running { watch, place: name.to_owned(), zip: true });
        }
        started
    }

    /// Whether a ZIP is being made: unlike a folder export it leaves nothing when it is cancelled.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn zip_running(&self) -> bool {
        self.exports.card.as_ref().is_some_and(|card| card.zip) || self.exports.results.as_ref().is_some_and(State::zipping)
    }
}

#[cfg(test)]
mod tests;
