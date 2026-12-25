//! The run button of a card, with its price.
use egui::{Color32, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetType, vec2};

use super::{fill, info, line, ring, state};
use crate::icons::Icon;
use crate::theme::{State, Tokens};
use crate::type_roles::Role;

/// What everything that costs nothing is called, on a card, in a question and in the queue.
pub const FREE: &str = "Free";

/// What a run may cost, as far as it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Price<'a> {
    /// The most it can cost: an amount and its currency ("0.08 USD").
    UpTo(&'a str),
    /// An amount in words that say themselves how sure it is ("up to 0.08 USD so far").
    Said(&'a str),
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
            Self::Said(words) => Some(words.to_owned()),
            Self::Free => Some(FREE.to_owned()),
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

/// How tall a run button is.
pub fn price_key_height(t: &Tokens) -> f32 {
    t.submit_size + t.inset * 2.0
}

/// How wide a run button with `price` is.
pub fn price_key_width(ui: &Ui, t: &Tokens, price: Price<'_>) -> f32 {
    let words = price.words().map(|words| line(ui, &words, Role::Name.weight(500.0)).size().x);
    width_with(words, t)
}

/// The width of a button whose words are `words` wide.
fn width_with(words: Option<f32>, t: &Tokens) -> f32 {
    price_key_height(t) + words.map_or(0.0, |words| t.space_m + words + t.space_s - t.inset)
}

fn paint(ui: &mut Ui, t: &Tokens, price: Price<'_>, key: KeyState) -> Response {
    let height = price_key_height(t);
    let words = price.words();
    let galley = words.as_deref().map(|words| line(ui, words, Role::Name.weight(500.0)));
    let width = width_with(galley.as_ref().map(|galley| galley.size().x), t);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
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
