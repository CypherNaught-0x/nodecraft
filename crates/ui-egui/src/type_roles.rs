//! The six roles of text in the interface: every size, weight and line height comes from here.
//!
//! Weights are a variation of the bundled fonts' `wght` axis. A context without them (egui's own
//! fonts) ignores the axis and draws the plain weight.

use egui::epaint::text::VariationCoords;
use egui::text::TextFormat;
use egui::{Color32, FontId, RichText};

/// What a piece of text is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Titles of panels and dialogs.
    Title,
    /// Buttons, names in lists, values.
    Name,
    /// Prompts and sentences.
    Body,
    /// Field labels, port names, words for a state: muted, `text` when active.
    Label,
    /// Second lines, units, times: always muted.
    Hint,
    /// Heads of sections in a list, sample numbers. Never a button or a card's title.
    Caps,
}

/// A role at a weight other than its own, for the few names that stand out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyledRole {
    role: Role,
    weight: f32,
}

/// Size, line height, weight, letter spacing and whether it is monospaced.
struct Face {
    size: f32,
    line: f32,
    weight: f32,
    spacing: f32,
    mono: bool,
}

impl Role {
    pub const ALL: [Self; 6] = [Self::Title, Self::Name, Self::Body, Self::Label, Self::Hint, Self::Caps];

    const fn face(self) -> Face {
        // Sizes are the same in both themes.
        let t = &crate::theme::DARK;
        let (size, line, weight, spacing, mono) = match self {
            Self::Title => (t.title_size, 20.0, 600.0, 0.0, false),
            Self::Name => (t.body_size, 18.0, 500.0, 0.0, false),
            Self::Body => (t.body_size, 18.0, 400.0, 0.0, false),
            Self::Label => (t.label_size, 16.0, 500.0, 0.0, false),
            Self::Hint => (t.label_size, 16.0, 400.0, 0.0, false),
            Self::Caps => (t.caps_size, 14.0, 500.0, 0.6, true),
        };
        Face { size, line, weight, spacing, mono }
    }

    /// How tall one line of it is.
    pub const fn line_height(self) -> f32 {
        self.face().line
    }

    /// This role in `color`, for text laid out by hand.
    pub fn format(self, color: Color32) -> TextFormat {
        self.weight(self.face().weight).format(color)
    }

    /// `text` in this role and `color`, for a label or a button.
    pub fn text(self, text: impl Into<String>, color: Color32) -> RichText {
        self.weight(self.face().weight).text(text, color)
    }

    /// This role at another weight, 400 to 600.
    pub const fn weight(self, weight: f32) -> StyledRole {
        StyledRole { role: self, weight }
    }
}

impl StyledRole {
    pub fn format(self, color: Color32) -> TextFormat {
        let face = self.role.face();
        TextFormat {
            font_id: if face.mono { FontId::monospace(face.size) } else { FontId::proportional(face.size) },
            extra_letter_spacing: face.spacing,
            line_height: Some(face.line),
            coords: VariationCoords::new([(b"wght", self.weight)]),
            color,
            ..Default::default()
        }
    }

    pub fn text(self, text: impl Into<String>, color: Color32) -> RichText {
        let face = self.role.face();
        let text =
            RichText::new(text).size(face.size).line_height(Some(face.line)).extra_letter_spacing(face.spacing).variation(b"wght", self.weight).color(color);
        if face.mono { text.monospace() } else { text }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_have_the_sizes_and_weights_of_the_type_scale() {
        let shown: Vec<_> = Role::ALL.map(|role| role.face()).iter().map(|face| (face.size, face.line, face.weight, face.mono)).collect();
        assert_eq!(
            shown,
            [
                (15.0, 20.0, 600.0, false),
                (13.0, 18.0, 500.0, false),
                (13.0, 18.0, 400.0, false),
                (12.0, 16.0, 500.0, false),
                (12.0, 16.0, 400.0, false),
                (10.5, 14.0, 500.0, true)
            ]
        );
        let name = Role::Name.weight(600.0).format(Color32::WHITE);
        assert_eq!(name.coords, VariationCoords::new([(b"wght", 600.0)]));
        assert_eq!((name.font_id, name.line_height), (FontId::proportional(13.0), Some(18.0)));
    }

    /// Text in a role draws in a context that has only egui's own fonts, and in one with ours, where
    /// a heavier weight is wider.
    #[test]
    fn a_weight_never_needs_a_font_that_is_missing() {
        let widths = |ours: bool| {
            let ctx = egui::Context::default();
            if ours {
                ctx.set_fonts(crate::fonts::definitions());
            }
            let mut widths = Vec::new();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                widths = [400.0, 500.0, 600.0]
                    .map(|weight| ui.label(Role::Name.weight(weight).text("Clear finished, up to 0.08 USD", Color32::WHITE)).rect.width())
                    .to_vec();
            });
            output.textures_delta.clear();
            widths
        };
        assert!(widths(false).windows(2).all(|pair| pair[0] == pair[1]), "egui's fonts have one weight");
        assert!(widths(true).windows(2).all(|pair| pair[0] < pair[1]), "{:?}", widths(true));
    }
}
