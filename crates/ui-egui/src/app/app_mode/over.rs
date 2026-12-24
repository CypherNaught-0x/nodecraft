//! What can be opened over the form: a picture in the viewer, a PDF in the reader, how a result was
//! made, and the settings for the media tools. They are the windows the canvas has, drawn over the form
//! while it is open; there is one at a time, and it has the keys until it is closed.
use crate::app::{NodeCraftApp, ToolEscape, reader, result_details, settings_panel, viewer};
use crate::theme::Tokens;
use egui::{Context, Id};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Over {
    Viewer,
    Reader,
    Details,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Settings,
}

impl Over {
    fn panel(self) -> Id {
        Id::new(match self {
            Self::Viewer => viewer::PANEL,
            Self::Reader => reader::PANEL,
            Self::Details => result_details::PANEL,
            Self::Settings => settings_panel::PANEL_ID,
        })
    }
}

/// What the open form has to let go of again. View state.
#[derive(Default)]
pub(in crate::app) struct OnForm {
    /// The form was open in the last frame.
    pub open: bool,
    /// The window over it, and whether that was open before, under it.
    over: Option<(Over, bool)>,
    /// What had the keyboard when it opened.
    from: Option<Id>,
}

impl NodeCraftApp {
    /// Whether `over` is drawn over the form, and so not again with the canvas's own windows.
    pub(in crate::app) fn over_form(&self, over: Over) -> bool {
        self.on_form.over.is_some_and(|(shown, _)| shown == over)
    }

    fn is_open(&self, over: Over) -> bool {
        match over {
            Over::Viewer => self.viewer.is_some(),
            Over::Reader => self.reader.is_some(),
            Over::Details => self.details.open,
            Over::Settings => self.settings.open,
        }
    }

    /// Draws `over`, which was just opened, over the form. `was`: it was open under it, and stays that
    /// when it is closed here.
    pub(super) fn put_over(&mut self, ctx: &Context, over: Over, was: bool) {
        let from = self.on_form.from.or_else(|| ctx.memory(|m| m.focused()));
        self.lower(ctx, false);
        self.on_form.over = Some((over, was));
        self.on_form.from = from;
        crate::floating::raise(ctx, Some((over.panel(), super::layer())));
        // The viewer takes the keyboard itself. A pointer needs no ring round a button.
        if over != Over::Viewer && from.is_some() {
            crate::floating::focus_header(ctx, over.panel(), from);
        }
        ctx.request_repaint();
    }

    /// Closes what is over the form. `back`: the keyboard goes back to what opened it.
    pub(super) fn lower(&mut self, ctx: &Context, back: bool) {
        let Some((over, was)) = self.on_form.over.take() else { return };
        crate::floating::raise(ctx, None);
        if !was {
            match over {
                Over::Viewer => self.viewer = None,
                Over::Reader => self.reader = None,
                Over::Details => self.details.open = false,
                Over::Settings => self.settings.open = false,
            }
        }
        if let Some(from) = self.on_form.from.take().filter(|_| back) {
            ctx.memory_mut(|m| m.request_focus(from));
        }
    }

    /// Whether something is over the form. It has the keys before the form does: Escape closes it, once
    /// a field, a menu and a drag in it have had theirs. `free`: nothing else has the keys.
    pub(super) fn over_the_form(&mut self, ctx: &Context, free: bool) -> bool {
        let Some((over, _)) = self.on_form.over else { return false };
        if !self.is_open(over) {
            self.lower(ctx, false);
            return false;
        }
        let busy = crate::canvas::text_input_focused(ctx) || egui::Popup::is_any_open(ctx) || ctx.dragged_id().is_some();
        if free && !busy && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if over == Over::Viewer {
                // It closes itself, and gives the keyboard back.
                self.tool_escape = Some(ToolEscape::Viewer);
            } else {
                self.lower(ctx, true);
            }
        }
        if over == Over::Viewer {
            self.take_viewer_keys(ctx, !free);
        }
        true
    }

    /// Draws what is over the form, after it.
    pub(super) fn draw_over_the_form(&mut self, ctx: &Context, t: &Tokens) {
        let Some((over, _)) = self.on_form.over else { return };
        match over {
            Over::Viewer => self.image_viewer(ctx),
            Over::Reader => self.pdf_reader(ctx),
            Over::Details => self.details_panel(ctx, t),
            Over::Settings => self.settings_panel(ctx, t),
        }
        // Another one may have been opened from it.
        if self.over_form(over) && !self.is_open(over) {
            let pointer = ctx.input(|i| i.pointer.any_released());
            self.lower(ctx, over != Over::Viewer && !pointer);
        }
    }

    /// Details were opened in the viewer: where that is over the form, they take its place.
    pub(in crate::app) fn details_over(&mut self, ctx: &Context, was: bool) {
        if self.over_form(Over::Viewer) {
            self.put_over(ctx, Over::Details, was);
        }
    }
}
