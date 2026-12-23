//! Inline feedback that belongs to one control (#1110), as opposed to the notice stack.
//! Colour is never the only cue: a warning and an error carry their icon.
use crate::{icons::Icon, theme::Tokens};

/// What a [`remark`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Something to know before going on.
    Warning,
    /// Something went wrong, or can't be done.
    Error,
}

/// A sentence about a problem, wrapping within the space there is: its icon in the colour of the
/// state, the words in the colour of all words, since a whole sentence in amber or red is harder to
/// read. Returns the sentence's label.
pub fn remark(ui: &mut egui::Ui, t: &Tokens, tone: Tone, text: impl Into<String>) -> egui::Response {
    let (icon, color) = match tone {
        Tone::Warning => (Icon::Warning, t.stale),
        Tone::Error => (Icon::Error, t.danger),
    };
    sign(ui, t, icon, color, text)
}

/// Words after an icon in `color` that says what kind they are, wrapping beside it. Returns the words'
/// label.
pub fn sign(ui: &mut egui::Ui, t: &Tokens, icon: Icon, color: egui::Color32, text: impl Into<String>) -> egui::Response {
    // Not `horizontal_top`, which would be as tall as a button.
    let layout = egui::Layout::left_to_right(egui::Align::Min);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 0.0), layout, |ui| {
        ui.add(icon.image(ui.ctx(), t.icon_size, t).tint(color));
        ui.add(egui::Label::new(egui::RichText::new(text).color(t.text)).wrap())
    })
    .inner
}

/// An error that belongs to a control: a card's parameter, a field, a picker's list.
pub fn inline_error(ui: &mut egui::Ui, t: &Tokens, text: &str) -> egui::Response {
    remark(ui, t, Tone::Error, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn an_inline_error_shows_the_error_icon_beside_its_text() {
        let mut h = Harness::builder().with_size(egui::Vec2::new(300.0, 120.0)).build_ui(|ui| {
            inline_error(ui, &theme::DARK, "Width must be at least 64.");
        });
        h.run();
        let text = h.get_by_label("Width must be at least 64.").rect();
        let icon = h.get_by_label("Error").rect();
        assert!(icon.right() <= text.left(), "the icon leads the message");
    }
}
