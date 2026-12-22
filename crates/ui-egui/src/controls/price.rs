//! The run button of a card, with its price.
use egui::{Color32, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetType, vec2};

use super::{fill, info, line, ring, state};
use crate::icons::Icon;
use crate::theme::{State, Tokens};
use crate::type_roles::Role;

/// What a run may cost, as far as it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Price<'a> {
    /// The most it can cost: an amount and its currency ("0.08 USD").
    UpTo(&'a str),
    Free,
    /// It can't be worked out before the run.
    Unknown,
    /// Not worked out yet: nothing is said.
    Pending,
}

impl Price<'_> {
    pub fn words(self) -> Option<String> {
        match self {
            Self::UpTo(amount) => Some(format!("up to {amount}")),
            Self::Free => Some("Free".to_owned()),
            Self::Unknown => Some("Price not known".to_owned()),
            Self::Pending => None,
        }
    }
}

/// How a run button stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    /// On the selected card: the one light on the canvas.
    Lit,
    /// On the other cards.
    Quiet,
    /// Its job is running, and pressing stops it.
    Stop,
    /// It can't run now.
    Off,
}

/// The run button: what it costs and an arrow, or a square while it runs. All of it is one button,
/// named "Generate" or "Stop", whose value is the price. The price is never cut.
pub fn price_key(ui: &mut Ui, t: &Tokens, price: Price<'_>, key: KeyState) -> Response {
    super::switched(ui, (key == KeyState::Off).then_some(""), |ui| paint(ui, t, price, key))
}

fn paint(ui: &mut Ui, t: &Tokens, price: Price<'_>, key: KeyState) -> Response {
    let height = t.submit_size + t.inset * 2.0;
    let words = price.words();
    let galley = words.as_deref().map(|words| line(ui, words, Role::Name.weight(500.0)));
    let width = galley.as_ref().map_or(0.0, |galley| t.space_m + galley.size().x + t.space_s - t.inset);
    let (rect, response) = ui.allocate_exact_size(vec2(width + height, height), Sense::click());
    let name = if key == KeyState::Stop { "Stop" } else { "Generate" };
    response.widget_info(|| info(WidgetType::Button, ui.is_enabled(), name, words.as_deref()));
    if ui.is_rect_visible(rect) {
        let radius = height / 2.0;
        let painter = ui.painter();
        let off = key == KeyState::Off;
        let ground = if off { Color32::TRANSPARENT } else { fill(ui, &response, t.control_fill, t.control_fill_hover, t.control_fill_pressed) };
        let edge = if off { t.hairline } else { t.button_stroke };
        painter.rect(rect, radius, ground, Stroke::new(t.stroke_hairline, edge), StrokeKind::Inside);
        let knob = rect.right_center() - vec2(radius, 0.0);
        let pressed = state(ui, &response) == State::Pressed;
        let (disc, ink) = match key {
            KeyState::Lit => (fill(ui, &response, t.accent, t.accent_hover, t.accent_pressed), t.accent_ink),
            // The disc stays apart from the pressed ground.
            KeyState::Quiet | KeyState::Stop => (if pressed { t.control_fill } else { t.control_fill_pressed }, t.text),
            KeyState::Off => (Color32::TRANSPARENT, t.text_off),
        };
        painter.circle_filled(knob, t.submit_size / 2.0, disc);
        let icon = if key == KeyState::Stop { Icon::Stop } else { Icon::Run };
        icon.paint(ui.ctx(), painter, Rect::from_center_size(knob, Vec2::splat(t.icon_size)), ink, t);
        if let Some(galley) = galley {
            let at = rect.left_center() + vec2(t.space_m, -galley.size().y / 2.0);
            painter.galley(at, galley, if off { t.text_off } else { t.text });
        }
        ring(ui, &response, rect, radius, t);
    }
    response
}
