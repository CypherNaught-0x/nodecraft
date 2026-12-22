//! Copy diagnostics (rec-6): the text of a bug report, shown before it is copied, and the way to
//! the log's folder.
//!
//! The text is what `app.diagnostics` returned when the panel opened; Copy puts exactly the shown
//! text on the clipboard. Nothing is sent. The desktop app hands over the log it writes with
//! [`NodeCraftApp::set_diagnostics`]; a window without one shows what it can.
use super::*;
use nodecraft_engine::diagnostics::Diagnostics;
use nodecraft_engine::diagnostics_cmds as commands;

/// The panel: closed without a text.
#[derive(Default)]
pub(super) struct DiagnosticsPanel {
    text: Option<String>,
}

fn panel_id() -> egui::Id {
    egui::Id::new("nodecraft.diagnostics")
}

impl NodeCraftApp {
    /// Takes the log this process writes, for Copy diagnostics to read and Open log folder to
    /// show. The host calls it once, before the first frame.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_diagnostics(&mut self, log: Diagnostics) -> Result<(), Error> {
        let shown = log.clone();
        self.session.register_host_service(commands::SERVICE, move |_| {
            let file = shown.log_file()?;
            super::reveal::in_folder(&file).map_err(|_| Error::new(ErrorKind::Unsupported, "the system's file manager didn't open"))?;
            Ok(json!({"opened": true}))
        })?;
        commands::install(&mut self.session, log.clone());
        self.log = Some(log);
        Ok(())
    }

    /// Notes in the log that the app is closing as it should.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn close_log(&self) {
        if let Some(log) = &self.log {
            log.close();
        }
    }

    /// Reads the report and shows it; whether it could be read.
    pub(super) fn open_diagnostics(&mut self) -> bool {
        let report = self.session.dispatch(commands::REPORT, &json!({}));
        match report.map(|report| report.get("text").and_then(serde_json::Value::as_str).map(str::to_owned)) {
            Ok(text) => {
                self.diagnostics.text = Some(text.unwrap_or_default());
                true
            }
            Err(error) => {
                self.notice = self.notices.error(error.message);
                false
            }
        }
    }

    /// Shows the log in the system's file manager.
    pub(super) fn open_log_folder(&mut self) {
        if let Err(error) = self.session.dispatch(commands::OPEN_FOLDER, &json!({})) {
            self.notice = self.notices.error(format!("Couldn't open the log folder: {}", error.message));
        }
    }

    /// Why Open log folder can't be chosen now, for its hover text.
    pub(super) fn log_folder_blocked(&self) -> Option<String> {
        self.session.enabled(commands::OPEN_FOLDER, &json!({})).err().map(|error| error.message)
    }

    pub(super) fn diagnostics_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(text) = &self.diagnostics.text else { return };
        let blocked = self.log_folder_blocked();
        let (mut open, mut copy, mut folder, mut refresh) = (true, false, false, false);
        // Room for the words above the text and the buttons below it, so that both stay in sight
        // in a short window.
        let room = crate::floating::body_room(ctx, panel_id(), t) - t.control_row_height * 2.0;
        crate::floating::panel(ctx, "Copy diagnostics", panel_id(), crate::floating::Home::CenterTop, t)
            .open(&mut open)
            .default_width(t.shader_editor_width)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(
                        "Read this, then copy it into your bug report. NodeCraft doesn't send it. Keys, prompts, links and file paths are left out, but check for anything private.",
                    )
                    .color(t.text_muted),
                );
                ui.add_space(t.control_gap);
                egui::ScrollArea::vertical().max_height(room.clamp(t.control_row_height, t.shader_editor_height)).show(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(text).color(t.text).monospace().size(t.label_size)).wrap().selectable(true));
                });
                ui.add_space(t.control_gap);
                ui.horizontal_wrapped(|ui| {
                    copy = ui.add(crate::floating::primary_button("Copy", t)).on_hover_text("Put this text on the clipboard").clicked();
                    refresh = ui.button("Refresh").on_hover_text("Read the latest warnings").clicked();
                    let button = ui
                        .add_enabled(blocked.is_none(), egui::Button::new("Open log folder"))
                        .on_hover_text("Show the full log, with the same things left out");
                    folder = match &blocked {
                        Some(why) => button.on_disabled_hover_text(why).clicked(),
                        None => button.clicked(),
                    };
                });
            });
        if copy {
            ctx.copy_text(text.clone());
            self.notify(notices::NoticeKind::Success, "Diagnostics copied to the clipboard.");
        }
        if refresh {
            self.open_diagnostics();
        }
        if folder {
            self.open_log_folder();
        }
        if !open {
            self.diagnostics.text = None;
        }
    }
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
