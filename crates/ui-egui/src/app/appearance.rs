//! The look of the window: the theme is installed on the egui context by the app's own frame, so
//! every host, tests included, draws the interface people see and not egui's stock widgets.
use super::*;

impl NodeCraftApp {
    /// Installs the theme on the window when it isn't there yet or has changed.
    pub(super) fn theme_frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if theme::applied(&ctx) == Some(self.theme) {
            return;
        }
        if crate::fonts::install(&ctx) {
            // They are in use from the next pass: draw this one again rather than show it in egui's own.
            ctx.request_discard("the interface's fonts");
        }
        theme::apply(&ctx, self.theme);
        // This frame's `Ui` was made with the style from before.
        ui.set_style(ctx.global_style());
        // Whatever a host drew before the shell this frame is still in the old look.
        ctx.request_repaint();
    }
}

#[cfg(test)]
#[path = "appearance_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "look_tests.rs"]
mod look_tests;
