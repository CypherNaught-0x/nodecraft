//! Export to folder cards (#746): the human-only folder grant and the Export button.
//!
//! *Choose folder…* on the card opens the native folder dialog; the folder a person picks
//! becomes an [`ExportHost`] held here, as view state of this window, for that card only. It is
//! never written to the project, settings or autosave, and no command can set it, so an agent,
//! the CLI or MCP cannot grant a folder. *Export* dispatches `export.node_run` with that grant on
//! the shared background export worker; the progress window's Cancel calls `export.cancel`.
//! *Save as ZIP…* needs no folder, and is what a card offers where none can be written (`zip`).
use super::{NodeCraftApp, Target, zip::Running};
use crate::app::{notices::NoticeKind, recipe::Tally};
use crate::controls::{self, Look};
use crate::type_roles::Role;
use nodecraft_engine::{
    export_job::ExportResult,
    local_export::{ExportHost, dispatch_with_host},
    session::DocumentLineage,
};
use nodecraft_types::{CanvasId, NodeId};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

/// The folders people chose for cards in this window, for the project they were chosen in.
#[derive(Default)]
pub(in crate::app) struct Grants {
    document: Option<DocumentLineage>,
    hosts: BTreeMap<(CanvasId, NodeId), ExportHost>,
}

/// Why this build can't write results into a folder the person chooses, if it can't. Every
/// control that would then offers only the ZIP (#1224).
pub(crate) fn unavailable() -> Option<&'static str> {
    #[cfg(test)]
    if NO_FOLDERS.get() {
        return Some("Saving to a folder works on macOS and Linux for now; save a ZIP here.");
    }
    if cfg!(target_arch = "wasm32") {
        Some("Saving to a folder needs the desktop app; download a ZIP here.")
    } else if !cfg!(unix) {
        Some("Saving to a folder works on macOS and Linux for now; save a ZIP here.")
    } else {
        None
    }
}

#[cfg(test)]
thread_local! {
    /// Set by a test of what Windows and the browser show.
    pub(crate) static NO_FOLDERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl NodeCraftApp {
    fn grant(&self, canvas: CanvasId, id: NodeId) -> Option<&ExportHost> {
        let grants = &self.exports.grants;
        grants.document.as_ref().filter(|document| self.session.is_current_document(document))?;
        grants.hosts.get(&(canvas, id))
    }

    /// The name of the folder chosen for card `id`, for the card to show.
    pub(in crate::app) fn card_export_folder(&self, id: NodeId) -> Option<String> {
        self.grant(self.canvas, id).map(ExportHost::label)
    }

    /// The card's *Choose folder…*: a person picks the folder; nothing else can.
    pub(in crate::app) fn choose_card_folder(&mut self, id: NodeId) {
        if let Some(why) = unavailable() {
            self.notice = Some(why.into());
            return;
        }
        self.pick_export(Target::Card(self.canvas, id), "");
    }

    pub(super) fn card_folder_chosen(&mut self, canvas: CanvasId, id: NodeId, path: PathBuf) {
        match ExportHost::authorize(&path) {
            Ok(host) => {
                let grants = &mut self.exports.grants;
                if !grants.document.as_ref().is_some_and(|document| self.session.is_current_document(document)) {
                    // Another project: grants for the last one's cards go with it.
                    grants.hosts.clear();
                    grants.document = Some(self.session.document_lineage());
                }
                if grants.hosts.len() >= MAX_GRANTS {
                    // Cards that were deleted give their grants back first.
                    let document = self.session.document();
                    grants.hosts.retain(|(canvas, node), _| document.canvases().get(canvas).is_some_and(|c| c.nodes().contains_key(node)));
                }
                if grants.hosts.len() >= MAX_GRANTS && !grants.hosts.contains_key(&(canvas, id)) {
                    self.notice = self.notices.warning("Too many Export to folder cards have a folder chosen; reopen the project to start over.");
                    return;
                }
                grants.hosts.insert((canvas, id), host);
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// The card's *Export*: previews what the card describes and, when that would replace files
    /// already in the folder, asks first; then writes it into its chosen folder, off the UI
    /// thread. The card's parameters can be changed by anyone who edits the project (an agent
    /// included), so a replacement is always the person's explicit yes here.
    pub(in crate::app) fn export_card(&mut self, id: NodeId) {
        let Some(host) = self.export_ready(id) else {
            return;
        };
        let plan = json!({"canvas": self.canvas, "node": id});
        let preview = match dispatch_with_host(&mut self.session, &host, "export.node_plan", &plan) {
            Ok(preview) => preview,
            Err(error) => {
                self.notice = self.notices.error(error.message);
                return;
            }
        };
        let replacing = preview["on_collision"] == "overwrite";
        match preview["existing"].as_u64() {
            Some(0) => self.write_card(id, host),
            Some(count) if replacing => self.exports.confirm = Some((self.session.document_lineage(), self.canvas, id, count)),
            Some(_) => self.write_card(id, host),
            // Unknown: never replace without knowing what would be replaced.
            None if replacing => self.notice = self.notices.warning("Can't check which files would be replaced; choose Keep or Number on the card."),
            None => self.write_card(id, host),
        }
    }

    /// The card's *Preview recipe…*: what each of its images would hold.
    pub(in crate::app) fn preview_card_recipes(&mut self, id: NodeId) {
        match self.session.dispatch("export.node_zip_plan", &json!({"canvas": self.canvas, "node": id, "recipe": true})) {
            Ok(plan) => {
                let images = plan["entries"].as_array().into_iter().flatten().filter(|entry| !entry["recipe"].is_null());
                let images = images.take(crate::app::recipe::MAX_PREVIEWS).map(|entry| super::recipe_target(self.canvas, entry)).collect();
                self.preview_recipes(images);
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// Why card `id` can't export right now (in a notice), or its grant.
    fn export_ready(&mut self, id: NodeId) -> Option<ExportHost> {
        if let Some(why) = unavailable() {
            self.notice = Some(why.into());
            return None;
        }
        if self.exports.busy() {
            self.notice = self.notices.warning(super::BUSY);
            return None;
        }
        let Some(host) = self.grant(self.canvas, id).cloned() else {
            self.notice = self.notices.warning("Choose a folder on the card first.");
            return None;
        };
        Some(host)
    }

    fn write_card(&mut self, id: NodeId, host: ExportHost) {
        if let Some(runner) = &self.exports.runner {
            self.session.set_export_runner(Arc::clone(runner));
        }
        let params = json!({"canvas": self.canvas, "node": id, "background": true, "recipe": self.include_recipe()});
        match dispatch_with_host(&mut self.session, &host, "export.node_run", &params) {
            Ok(_) => match self.session.export_watch() {
                Some(watch) => self.exports.card = Some(Running { watch, place: host.label(), zip: false }),
                None => self.notice = self.notices.error("The export didn't start; export again."),
            },
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// The progress window of a card export, with Cancel; `true` while it owns input.
    pub(in crate::app) fn card_export_overlay(&mut self, ctx: &egui::Context) -> bool {
        if self.exports.confirm.is_some() {
            self.confirm_overlay(ctx);
            return true;
        }
        let Some(Running { watch, place, zip }) = self.exports.card.take() else {
            return false;
        };
        let status = watch.status();
        if let Some(result) = status.result {
            self.notify(summary_kind(&result), summary(&result, &place, zip));
            return false;
        }
        let t = *self.theme.tokens();
        let mut cancel = false;
        crate::floating::ask(ctx, egui::Id::new("card_export746"), &format!("Exporting to {place}…"), &t, |ui| {
            match &status.progress {
                _ if zip => super::zip::progress(ui, &status, &t),
                Some(progress) => {
                    ui.label(Role::Name.text(
                        format!(
                            "{} of {} • {} written • {} failed",
                            progress.completed,
                            super::zip::files(progress.total.into()),
                            progress.written,
                            progress.failed
                        ),
                        t.text,
                    ));
                    let ratio = if progress.total == 0 { 0.0 } else { progress.completed as f32 / progress.total as f32 };
                    controls::progress(ui, &t, ratio);
                }
                None => {
                    ui.label(Role::Name.text("Waiting for the background worker…", t.text));
                }
            }
            let hint = if zip { "Nothing is saved if you cancel." } else { "Cancel stops before the next file; files already written are kept." };
            ui.add(egui::Label::new(Role::Hint.text(hint, t.text_muted)).wrap());
            let current = self.session.export_watch().is_some_and(|current| current.same_job(&watch));
            let why_not = (!(status.cancellable && current)).then_some("The export is finishing");
            crate::floating::answers(ui, &t, |ui| {
                cancel = controls::button("Cancel export").enabled(why_not).show(ui, &t).clicked();
            });
        });
        if cancel && let Err(error) = self.session.dispatch("export.cancel", &json!({"id": status.id})) {
            self.notice = self.notices.error(error.message);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        self.exports.card = Some(Running { watch, place, zip });
        true
    }
}

impl NodeCraftApp {
    /// Asks before a card export replaces files already in its folder.
    fn confirm_overlay(&mut self, ctx: &egui::Context) {
        let Some((document, canvas, id, count)) = self.exports.confirm.clone() else {
            return;
        };
        let folder = self.grant(canvas, id).map(ExportHost::label);
        let t = *self.theme.tokens();
        let (mut replace, mut cancel) = (false, false);
        crate::floating::ask(ctx, egui::Id::new("card_export746_confirm"), "Replace existing files?", &t, |ui| {
            let files = if count == 1 { "1 file".to_owned() } else { format!("{count} files") };
            ui.label(format!("{files} in {} will be replaced by this export.", folder.as_deref().unwrap_or("the chosen folder")));
            ui.label(egui::RichText::new("The card is set to replace existing files. Choose Keep or Number on the card to leave them.").color(t.text_muted));
            crate::floating::answers(ui, &t, |ui| {
                replace = controls::button("Replace files").look(Look::DangerFinal).show(ui, &t).clicked();
                cancel = controls::button("Cancel").look(Look::Quiet).show(ui, &t).clicked();
            });
        });
        if cancel {
            self.exports.confirm = None;
        } else if replace {
            self.exports.confirm = None;
            // The project or the grant may have gone while the question was open.
            if !self.session.is_current_document(&document) || canvas != self.canvas {
                self.notice = self.notices.warning("The project changed; nothing was exported.");
            } else if let Some(host) = self.export_ready(id) {
                self.write_card(id, host);
            }
        }
    }
}

/// Most cards with a folder chosen at once: each grant holds an open folder descriptor.
const MAX_GRANTS: usize = 64;

fn count(outcome: &Value, state: &str) -> u64 {
    outcome["counts"][state].as_u64().unwrap_or(0)
}

/// The per-file outcome of a card's export: its own result, or among a ZIP's details.
fn outcome(result: &ExportResult) -> Option<Value> {
    match result {
        ExportResult::Batch { outcome } => Some(outcome.clone()),
        ExportResult::Exported { details, .. } if details.contains_key("counts") => Some(Value::Object(details.clone())),
        _ => None,
    }
}

/// The kind of [`summary`]: failures are an error when nothing was written and a warning when
/// some was; a cancel is information; everything written (or kept on purpose) a success.
fn summary_kind(result: &ExportResult) -> NoticeKind {
    if let Some(outcome) = &outcome(result) {
        return match (count(outcome, "failed"), count(outcome, "written")) {
            (0, _) if count(outcome, "not_started") > 0 => NoticeKind::Info,
            (0, _) if Tally::of_entries(&outcome["entries"]).failed() => NoticeKind::Warning,
            (0, _) => NoticeKind::Success,
            (_, 0) => NoticeKind::Error,
            _ => NoticeKind::Warning,
        };
    }
    match result {
        ExportResult::Cancelled => NoticeKind::Info,
        ExportResult::Failed { .. } => NoticeKind::Error,
        ExportResult::Batch { .. } | ExportResult::Exported { .. } | ExportResult::Results { .. } => NoticeKind::Success,
    }
}

/// The notice a finished card export leaves: what was written, kept, failed or not reached, and
/// the first reason a file was not written.
fn summary(result: &ExportResult, place: &str, zip: bool) -> String {
    if let Some(outcome) = &outcome(result) {
        let (written, skipped, failed, left) = (count(outcome, "written"), count(outcome, "skipped"), count(outcome, "failed"), count(outcome, "not_started"));
        let mut text = format!("Exported {written} file{} to {place}.", if written == 1 { "" } else { "s" });
        text.push_str(&Tally::of_entries(&outcome["entries"]).sentence(false));
        if skipped > 0 && zip {
            text.push_str(&format!(" {skipped} left out: another file in the ZIP has that name."));
        } else if skipped > 0 {
            text.push_str(&format!(" {skipped} kept: a file with that name already exists."));
        }
        if left > 0 {
            text.push_str(&format!(" Cancelled; {left} not started."));
        }
        if failed > 0 {
            let reason = outcome["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|entry| entry["state"] == "failed")
                .and_then(|entry| entry["reason"].as_str())
                .unwrap_or("see the export result");
            let reason: String = reason.chars().take(200).collect();
            text.push_str(&format!(" {failed} failed: {reason}."));
        }
        return text;
    }
    match result {
        ExportResult::Cancelled if zip => "Export cancelled; nothing was saved.".into(),
        ExportResult::Cancelled => "Export cancelled; files already written were kept.".into(),
        ExportResult::Failed { error, .. } => error.message.clone(),
        ExportResult::Batch { .. } | ExportResult::Exported { .. } | ExportResult::Results { .. } => format!("Exported to {place}."),
    }
}
