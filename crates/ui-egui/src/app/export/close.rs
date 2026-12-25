//! Hold a native close request until the user chooses and the export releases its files.
use super::NodeCraftApp;
use crate::controls::{self, Look};
use crate::type_roles::Role;
use nodecraft_engine::export_job::{ExportPhase, ExportWatch};
use std::time::Duration;

#[derive(Default)]
pub(super) enum Closing {
    #[default]
    Idle,
    Asking,
    Waiting(ExportWatch),
}

impl NodeCraftApp {
    pub(in crate::app) fn export_close_owns_input(&self) -> bool {
        !matches!(self.exports.closing, Closing::Idle)
    }

    /// Runs in logic, including minimized frames, before craft-quit can terminate the app.
    pub(in crate::app) fn export_close_request(&mut self, ctx: &egui::Context) {
        if ctx.viewport_id() != egui::ViewportId::ROOT {
            return;
        }
        let requested = ctx.input(|input| input.viewport().close_requested());
        if let Closing::Waiting(watch) = &self.exports.closing {
            if watch.status().result.is_some() {
                self.exports.closing = Closing::Idle;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                if requested {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            return;
        }
        let busy = self.exports.work.is_some()
            || self.results_watch().is_some()
            || self.card_watch().is_some()
            || self.session.export_status().is_some_and(|status| status.result.is_none());
        if matches!(self.exports.closing, Closing::Asking) && !busy {
            self.exports.closing = Closing::Idle;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if requested && busy {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.exports.closing = Closing::Asking;
            // A native Quit can arrive while hidden; make the decision reachable.
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.request_repaint();
        }
    }

    fn card_watch(&self) -> Option<ExportWatch> {
        self.exports.card.as_ref().map(|card| &card.watch).filter(|watch| watch.status().result.is_none()).cloned()
    }

    fn cancel_export_and_close(&mut self, ctx: &egui::Context) {
        let watch = self
            .results_watch()
            .or_else(|| self.exports.work.as_ref().and_then(|work| work.watch()).filter(|watch| watch.status().result.is_none()))
            .or_else(|| self.card_watch())
            .or_else(|| self.session.export_watch());
        if let Some(watch) = &watch {
            let status = watch.status();
            if status.result.is_none()
                && status.cancellable
                && self.session.export_watch().is_some_and(|current| current.same_job(watch))
                && let Err(error) = self.session.dispatch("export.cancel", &serde_json::json!({"id": status.id}))
                && watch.status().cancellable
            {
                self.notice = self.notices.error(error.message);
                return;
            }
        }
        // Do not start another numbered item or accept a later save-dialog answer.
        self.exports.pending = None;
        self.exports.results = None;
        self.exports.card = None;
        self.exports.work = None;
        if let Some(watch) = watch {
            self.exports.closing = Closing::Waiting(watch);
            self.export_close_request(ctx);
        } else {
            self.exports.closing = Closing::Idle;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub(in crate::app) fn export_close_overlay(&mut self, ctx: &egui::Context) {
        let (asking, finishing) = match &self.exports.closing {
            Closing::Idle => return,
            Closing::Asking => (true, false),
            Closing::Waiting(watch) => (false, watch.status().phase == ExportPhase::Finishing),
        };
        let tokens = *self.theme.tokens();
        let mut cancel_and_quit = false;
        let mut stay = false;
        let restoring = self.restoring_backup();
        let title = if asking && restoring {
            "A backup is still being restored."
        } else if asking {
            "An export is still running."
        } else if finishing {
            "Finishing export before quitting…"
        } else {
            "Cancelling export before quitting…"
        };
        crate::floating::ask(ctx, egui::Id::new("export_close"), title, &tokens, |ui| {
            let kept = if restoring {
                "Nothing is restored if you cancel it."
            } else if self.zip_running() {
                "Nothing is saved if you cancel it."
            } else {
                "Completed files will be kept."
            };
            ui.label(Role::Body.text(kept, tokens.text));
            if !asking {
                ui.add(egui::Label::new(Role::Hint.text("NodeCraft will quit after the export releases its files.", tokens.text_muted)).wrap());
            }
            crate::floating::answers(ui, &tokens, |ui| {
                let (words, look) = if asking && restoring {
                    ("Keep restoring", Look::Primary)
                } else if asking {
                    ("Keep exporting", Look::Primary)
                } else {
                    ("Keep app open", Look::Secondary)
                };
                stay = controls::button(words).look(look).show(ui, &tokens).clicked();
                if asking {
                    let words = if restoring { "Cancel restoring and quit" } else { "Cancel export and quit" };
                    let quit = controls::button(words).look(Look::Danger);
                    cancel_and_quit = crate::floating::apart(ui, &tokens, quit).clicked();
                }
            });
        });
        if stay {
            self.exports.closing = Closing::Idle;
        } else if cancel_and_quit {
            self.cancel_export_and_close(ctx);
        }
    }
}
