//! Project storage: how full the open project and its recovery copy are, and making room. The
//! numbers are the engine's (`project.storage`); from 80% of a limit on, the window title and the
//! File entry say so, so that a refusal never comes as a surprise.
use super::*;
use crate::controls::{self, Look};
use crate::feedback::{Tone, remark};
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_engine::project_storage::{Meter, StorageUse, counted};

/// What the panel remembers between frames.
#[derive(Default)]
pub(super) struct ProjectStoragePanel {
    pub(super) open: bool,
    /// Asking whether to remove the unused media.
    confirming: bool,
    /// What no canvas uses, for the document revision and the number of files it was counted at.
    unused: Option<((u64, u64), (u64, u64))>,
    /// What came of removing the unused media.
    outcome: Option<Result<String, String>>,
}

impl ProjectStoragePanel {
    pub(super) fn open(&mut self) {
        *self = Self { open: true, ..Default::default() };
    }
}

/// `bytes` in the binary units the limits are given in: "512 bytes", "3.4 MiB", "64 GiB".
pub(super) fn amount(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return if bytes == 1 { "1 byte".into() } else { format!("{bytes} bytes") };
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let number = format!("{value:.1}");
    format!("{} {}", number.strip_suffix(".0").unwrap_or(&number), UNITS.get(unit).copied().unwrap_or("TiB"))
}

/// One limit: what is used of it in words, over a bar; a warning once nearly full.
fn meter(ui: &mut egui::Ui, text: String, meter: Meter, t: &Tokens) {
    let color = if meter.nearly_full() {
        remark(ui, t, Tone::Warning, text);
        t.stale
    } else {
        ui.add(egui::Label::new(Role::Hint.text(text, t.text)).wrap());
        t.accent
    };
    controls::meter(ui, t, meter.percent() as f32 / 100.0, color).on_hover_text(format!("{}% full", meter.percent()));
    ui.add_space(t.space_xs);
}

impl NodeCraftApp {
    /// How full the project's fullest limit is, once it is nearly full.
    pub(super) fn storage_nearly_full(&self) -> Option<u64> {
        let used = self.session.storage_use().ok()?;
        (used.media_nearly_full() || used.recovery_nearly_full()).then(|| used.percent())
    }

    /// The media no canvas uses, counted again only when the document or its media changed.
    fn unused_media(&mut self, files: u64) -> (u64, u64) {
        let at = (self.session.revision(), files);
        if let Some((counted_at, unused)) = self.project_storage.unused
            && counted_at == at
        {
            return unused;
        }
        let unused = self.session.unused_media().unwrap_or_default();
        self.project_storage.unused = Some((at, unused));
        unused
    }

    /// Draws the Project storage panel while it is open.
    pub(super) fn project_storage_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        if !self.project_storage.open {
            return;
        }
        let used = self.session.storage_use();
        let unused = used.as_ref().map_or((0, 0), |used| self.unused_media(used.files.used));
        let running = self.session.runs_in_progress();
        let mut open = true;
        let mut remove = false;
        let panel = &mut self.project_storage;
        crate::floating::panel(ctx, "Project storage", egui::Id::new("nodecraft.project_storage"), crate::floating::Home::RightTop, t)
            .default_width(t.side_panel_width.min(crate::floating::body_width(ctx, t)))
            .open(&mut open)
            .show(ctx, |ui| match &used {
                Ok(used) => remove = body(ui, panel, used, unused, running, t),
                Err(error) => {
                    crate::feedback::inline_error(ui, t, &error.message);
                }
            });
        self.project_storage.open = open;
        if remove {
            self.project_storage.confirming = false;
            self.project_storage.outcome = Some(match self.session.dispatch("project.remove_unused_media", &json!({"confirm": true})) {
                Ok(done) => {
                    let number = |key: &str| done.get(key).and_then(serde_json::Value::as_u64).unwrap_or(0);
                    Ok(format!("Removed {} ({}).", counted(number("files")), amount(number("bytes"))))
                }
                Err(error) => Err(error.message),
            });
            ctx.request_repaint();
        }
    }
}

/// The panel's content; whether the person confirmed removing the unused media. While `running`,
/// some of it may belong to runs in progress, so none can be removed.
fn body(ui: &mut egui::Ui, panel: &mut ProjectStoragePanel, used: &StorageUse, (files, bytes): (u64, u64), running: bool, t: &Tokens) -> bool {
    controls::section_head(ui, t, "Media in this project", "");
    meter(ui, format!("{} of {} files", used.files.used, used.files.limit), used.files, t);
    meter(ui, format!("{} of {}", amount(used.bytes.used), amount(used.bytes.limit)), used.bytes, t);
    let mut remove = false;
    if files == 0 {
        panel.confirming = false;
        let text = match (used.files.used, used.media_nearly_full()) {
            (0, _) => "There is no media in this project.",
            (_, false) => "Every file is in use.",
            (_, true) => "Every file is in use. Delete media or results you don't need to make room.",
        };
        controls::note(ui, t, text);
    } else if running {
        panel.confirming = false;
        let text = format!("{} ({}) not on any canvas. Runs in progress may still need some of it.", counted(files), amount(bytes));
        controls::note(ui, t, &text);
        controls::button("Remove unused media…").enabled(Some("Wait for the runs in progress to finish, or cancel them")).show(ui, t);
    } else if panel.confirming {
        crate::floating::facts(ui, t, |ui| {
            let ask = format!(
                "Remove {} ({}) for good? The canvases stay as they are, but you can no longer undo or redo to a step that shows this media, or past it.",
                counted(files),
                amount(bytes)
            );
            ui.add(egui::Label::new(Role::Hint.text(ask, t.text)).wrap());
            crate::floating::answers(ui, t, |ui| {
                remove = controls::button("Remove for good").look(Look::DangerFinal).show(ui, t).clicked();
                if controls::button("Keep").look(Look::Quiet).show(ui, t).clicked() {
                    panel.confirming = false;
                }
            });
        });
    } else {
        controls::note(ui, t, &format!("{} ({}) unused: only undo still keeps this media.", counted(files), amount(bytes)));
        let button = controls::button("Remove unused media…").show(ui, t);
        if button.on_hover_text("Make room by letting go of media that no canvas uses").clicked() {
            panel.confirming = true;
            panel.outcome = None;
        }
    }
    match &panel.outcome {
        Some(Ok(done)) => {
            controls::standing(ui, t, Icon::Success, t.done, done);
        }
        Some(Err(why)) => {
            crate::feedback::inline_error(ui, t, why);
        }
        None => {}
    }
    if let Some(recovery) = &used.recovery {
        controls::section_head(ui, t, "Recovery copy", "");
        controls::note(ui, t, "What NodeCraft keeps in case it closes unexpectedly. Saving the project makes room here.");
        ui.add_space(t.space_xs);
        meter(ui, format!("{} of {} media files", recovery.files.used, recovery.files.limit), recovery.files, t);
        meter(ui, format!("{} of {} of media", amount(recovery.bytes.used), amount(recovery.bytes.limit)), recovery.bytes, t);
        meter(ui, format!("{} of {} of edits since the last save", amount(recovery.edits.used), amount(recovery.edits.limit)), recovery.edits, t);
    }
    remove
}

#[cfg(test)]
mod tests;
