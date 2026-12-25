//! The shell's own controls: one family of buttons, switches, fields and rows, each with its states,
//! its focus ring and its name for screen readers.
//!
//! Every function takes the [`Tokens`] and returns egui's `Response`. What a control is called and
//! what kind of thing it is stays as it is with egui's own widgets, so replacing one of those keeps
//! its name and role. `docs/ui-design.md` ("Controls") has the table of states.
//!
//! Which look: one [`Look::Primary`] at most on a surface, at the far right of its buttons (see
//! [`crate::floating::answers`]), with a [`Look::Quiet`] way out to its left.
mod blank;
mod entry;
mod field;
mod part;
mod price;
mod rows;
mod scrub;
mod typed;

use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{Color32, Galley, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2};

use crate::icons::Icon;
use crate::theme::{State, Tokens};
use crate::type_roles::{Role, StyledRole};

pub use blank::{cant_load, empty, loading};
pub use entry::{Entry, entry, entry_buttons, entry_row, fold, note, standing};
pub use field::{Field, Setting, search_field, setting_row, slider_row};
pub(crate) use field::{select_all, typed_row};
pub use part::{PartPress, PartRow, PartTool, part_head};
pub use price::{FREE, KeyState, Price, price_key, price_key_height, price_key_width};
pub(crate) use rows::TILE_INSET;
pub use rows::{ChoiceRow, MenuRow, ObjectRow, StartRow, Tile, first_head, name_link, rows_in_view, section_head, section_height, tile};
pub use scrub::scrubber;
pub(crate) use scrub::slides;
pub(crate) use typed::{number_row, text_block, text_row};

/// What a button is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The main action of a surface: at most one on each.
    Primary,
    /// An ordinary action.
    Secondary,
    /// A way out, or an action beside a stronger one.
    Quiet,
    /// Takes something away, but can be undone or asks first.
    Danger,
    /// The last step of something that can't be undone.
    DangerFinal,
}

/// How tall a control is, which is where it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// On a card and in a row of a list: 28 (an icon alone 24).
    Card,
    /// In panels and dialogs: 32 (an icon alone 28).
    Panel,
    /// In the rail and toolbars: 36.
    Rail,
}

impl Size {
    fn height(self, t: &Tokens) -> f32 {
        match self {
            Self::Card => t.card_row_height,
            Self::Panel => t.control_height,
            Self::Rail => t.rail_height,
        }
    }

    fn padding(self, t: &Tokens) -> f32 {
        let [card, panel, rail] = t.button_padding_x;
        match self {
            Self::Card => card,
            Self::Panel => panel,
            Self::Rail => rail,
        }
    }

    /// The side of a button that is only an icon.
    pub fn side(self, t: &Tokens) -> f32 {
        self.icon(t).0
    }

    /// The same, and that of its icon.
    fn icon(self, t: &Tokens) -> (f32, f32) {
        match self {
            Self::Card => (t.icon_button_height, t.icon_size),
            Self::Panel => (t.card_row_height, t.icon_size),
            Self::Rail => (t.rail_height, t.icon_rail_size),
        }
    }
}

/// A button with words; make one with [`button`].
#[must_use = "a button is drawn by `show`"]
pub struct Button<'a> {
    text: String,
    look: Look,
    size: Size,
    icon: Option<Icon>,
    /// The icon stands after the words.
    onward: bool,
    detail: Option<&'a str>,
    name: Option<&'a str>,
    why_not: Option<&'a str>,
    at_least: f32,
}

/// A button that says `text`: a verb and its object ("Clear finished"). [`Look::Secondary`] and
/// [`Size::Panel`] unless told.
pub fn button<'a>(text: impl Into<String>) -> Button<'a> {
    Button { text: text.into(), look: Look::Secondary, size: Size::Panel, icon: None, onward: false, detail: None, name: None, why_not: None, at_least: 0.0 }
}

impl<'a> Button<'a> {
    pub fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// An icon before the words.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// An icon after the words, for a way on ("Next").
    pub fn icon_after(mut self, icon: Icon) -> Self {
        self.onward = true;
        self.icon(icon)
    }

    /// Muted text after the words, such as a price. A screen reader hears it as the button's value.
    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = Some(detail);
        self
    }

    /// The name a screen reader hears, when the words alone don't say enough. It has to contain them.
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// A reason switches the button off, and is said on hover. Write what to do ("Select a row first").
    pub fn enabled(mut self, why_not: Option<&'a str>) -> Self {
        self.why_not = why_not;
        self
    }

    /// At least this wide.
    pub fn at_least(mut self, width: f32) -> Self {
        self.at_least = width;
        self
    }

    /// How wide it is with its words on one line.
    pub fn width(&self, ui: &Ui, t: &Tokens) -> f32 {
        let words = line(ui, &self.text, Role::Name.weight(500.0)).size().x;
        let detail = self.detail.map_or(0.0, |detail| line(ui, detail, Role::Name.weight(400.0)).size().x + t.space_s);
        (self.size.padding(t) * 2.0 + self.icon.map_or(0.0, |_| t.icon_size + ICON_GAP) + words + detail).max(self.at_least)
    }

    pub fn show(self, ui: &mut Ui, t: &Tokens) -> Response {
        let why_not = self.why_not;
        switched(ui, why_not, |ui| self.paint(ui, t))
    }

    fn paint(self, ui: &mut Ui, t: &Tokens) -> Response {
        let padding = self.size.padding(t);
        let icon = self.icon.map_or(0.0, |_| t.icon_size + ICON_GAP);
        // One line, unless it is wider than the whole surface: words, and prices above all, are
        // never cut.
        let room = (ui.max_rect().width() - padding * 2.0 - icon).max(t.control_height);
        let words = wrapped(ui, &self.text, Role::Name.weight(500.0), room);
        let detail = self.detail.map(|detail| line(ui, detail, Role::Name.weight(400.0)));
        let detail_width = detail.as_ref().map_or(0.0, |detail| detail.size().x + t.space_s);
        let text = vec2(words.size().x + detail_width, words.size().y);
        let height = self.size.height(t);
        let padding_y = ((height - Role::Name.line_height()) / 2.0).max(0.0);
        let size = vec2((padding * 2.0 + icon + text.x).max(self.at_least), (text.y + padding_y * 2.0).max(height));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let off = self.why_not.is_some();
        let (name, value) = (self.name.unwrap_or(&self.text), self.detail);
        response.widget_info(|| info(WidgetType::Button, ui.is_enabled(), name, value));
        if ui.is_rect_visible(rect) {
            let ink = self.look.paint(ui, &response, rect, off, t);
            let mut at = rect.center() - vec2((icon + text.x) / 2.0, 0.0);
            if let Some(shown) = self.icon {
                let side = Vec2::splat(t.icon_size);
                let before = if self.onward { text.x + ICON_GAP } else { 0.0 };
                shown.paint(ui.ctx(), ui.painter(), Rect::from_center_size(at + vec2(before + side.x / 2.0, 0.0), side), ink, t);
                at.x += if self.onward { 0.0 } else { icon };
            }
            let width = words.size().x;
            ui.painter().galley(at - vec2(0.0, text.y / 2.0), words, ink);
            if let Some(detail) = detail {
                let quiet = if off { t.text_off } else { self.look.quiet_ink(ui, &response, t) };
                ui.painter().galley(at + vec2(width + t.space_s, -detail.size().y / 2.0), detail, quiet);
            }
            ring(ui, &response, rect, f32::from(t.control_radius), t);
        }
        response
    }
}

/// How wide `text` is on one line in `role`.
pub(crate) fn width_of(ui: &Ui, text: &str, role: StyledRole) -> f32 {
    line(ui, text, role).size().x
}

/// Between an icon and the words after it.
const ICON_GAP: f32 = 6.0;

impl Look {
    /// Paints the ground of a button in `rect` and says what colour is written on it.
    fn paint(self, ui: &Ui, response: &Response, rect: Rect, off: bool, t: &Tokens) -> Color32 {
        #[cfg(test)]
        if self == Self::Primary {
            controls_tests::only_primary(ui, response);
        }
        let framed = !matches!(self, Self::Quiet | Self::Danger);
        if off {
            if framed {
                outline(ui, rect, t.hairline, t);
            }
            return t.text_off;
        }
        let state = state(ui, response);
        let (rest, over, pressed) = match self {
            Self::Primary => (t.accent, t.accent_hover, t.accent_pressed),
            Self::Secondary => (t.control_fill, t.control_fill_hover, t.control_fill_pressed),
            // Over: the same fill without its light, so that it fades in rather than jumps.
            Self::Quiet | Self::Danger => (Color32::TRANSPARENT, t.control_fill_hover, t.control_fill_pressed),
            Self::DangerFinal => (t.danger_fill, t.danger_fill_hover, t.danger_fill_pressed),
        };
        ui.painter().rect_filled(rect, t.control_radius, fill(ui, response, rest, over, pressed));
        if self == Self::Secondary {
            outline(ui, rect, t.button_stroke, t);
        }
        match (self, state) {
            (Self::Primary, _) => t.accent_ink,
            (Self::DangerFinal, _) => t.danger_ink,
            (Self::Quiet, State::Rest) => t.text_muted,
            // `danger` on the pressed fill is under 4.5:1.
            (Self::Danger, State::Rest | State::Hovered) => t.danger,
            _ => t.text,
        }
    }

    /// The colour of the muted text after a button's words.
    fn quiet_ink(self, ui: &Ui, response: &Response, t: &Tokens) -> Color32 {
        match self {
            Self::Primary => t.accent_ink,
            Self::DangerFinal => t.danger_ink,
            // Muted text on the pressed fill is under 4.5:1.
            _ if state(ui, response) == State::Pressed => t.text,
            _ => t.text_muted,
        }
    }
}

/// The ground of a button that draws what is in it itself. Returns what its words are written in.
pub(crate) fn ground(ui: &Ui, response: &Response, rect: Rect, look: Look, off: bool, t: &Tokens) -> Color32 {
    look.paint(ui, response, rect, off, t)
}

/// A button that is only `icon`. `name` is what a screen reader hears and, with `keys` (a shortcut as
/// the engine writes it, "Command+D"), what the tooltip says. `on` while what it opens is open.
pub fn icon_button(ui: &mut Ui, t: &Tokens, icon: Icon, name: &str, keys: Option<&str>, size: Size, on: bool) -> Response {
    let response = glyph(ui, t, icon, name, size, on, false);
    let tip = keys.map_or_else(|| name.to_owned(), |keys| crate::shortcut::with_shortcut(ui.ctx(), name, keys));
    response.on_hover_text(&tip).on_disabled_hover_text(tip)
}

/// An [`icon_button`] of a toolbar, which says what it is `about` on hover. A reason switches it off.
pub fn tool_button(ui: &mut Ui, t: &Tokens, icon: Icon, name: &str, keys: Option<&str>, about: &str, why_not: Option<&str>) -> Response {
    let response = switched(ui, why_not, |ui| glyph(ui, t, icon, name, Size::Panel, false, why_not.is_some()));
    let name = keys.map_or_else(|| name.to_owned(), |keys| crate::shortcut::with_shortcut(ui.ctx(), name, keys));
    response.on_hover_ui(|ui| {
        ui.set_max_width(t.tooltip_width);
        ui.label(name);
        ui.label(Role::Hint.text(about, t.text_muted));
    })
}

/// A tool as small as those on a card, in a row that repeats it: the caller says what it does on hover. A
/// reason switches it off.
pub fn small_tool(ui: &mut Ui, t: &Tokens, icon: Icon, name: &str, why_not: Option<&str>) -> Response {
    switched(ui, why_not, |ui| glyph(ui, t, icon, name, Size::Card, false, why_not.is_some()))
}

/// [`icon_button`] without its tooltip; `off` is painted as what can't be used now.
fn glyph(ui: &mut Ui, t: &Tokens, icon: Icon, name: &str, size: Size, on: bool, off: bool) -> Response {
    let (side, mark) = size.icon(t);
    // Never a smaller target than an unsteady hand can hit.
    let (hit, response) = ui.allocate_exact_size(Vec2::splat(side.max(t.min_target)), Sense::click());
    response.widget_info(|| {
        if on { WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), true, name) } else { WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), name) }
    });
    if ui.is_rect_visible(hit) {
        let rect = Rect::from_center_size(hit.center(), Vec2::splat(side));
        let ink = if off {
            t.text_off
        } else {
            let rest = if on { t.control_fill } else { Color32::TRANSPARENT };
            ui.painter().rect_filled(rect, t.control_radius, fill(ui, &response, rest, t.control_fill_hover, t.control_fill_pressed));
            if on || state(ui, &response) != State::Rest { t.text } else { t.text_muted }
        };
        icon.paint(ui.ctx(), ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(mark)), ink, t);
        ring(ui, &response, rect, f32::from(t.control_radius), t);
    }
    response
}

/// A tool of the rail: an icon in a square of `side`. `lit` for the one that is used most, `on` while
/// what it opens is open, `off` painted as what can't be used now.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tool(ui: &mut Ui, t: &Tokens, icon: Icon, name: &str, side: f32, lit: bool, on: bool, off: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), on, name));
    if ui.is_rect_visible(rect) {
        let look = if lit { Look::Primary } else { Look::Quiet };
        let ink = if on && !off {
            ui.painter().rect_filled(rect, t.control_radius, fill(ui, &response, t.control_fill, t.control_fill_hover, t.control_fill_pressed));
            t.text
        } else {
            look.paint(ui, &response, rect, off, t)
        };
        icon.paint(ui.ctx(), ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(t.icon_rail_size)), ink, t);
        // On the lit one a ring of the same light would not show.
        if lit { ring(ui, &response, rect, f32::from(t.control_radius), t) } else { ring_inside(ui, &response, rect, f32::from(t.control_radius), t) }
    }
    response
}

/// What a [`chip`] shows.
#[derive(Clone, Copy)]
pub enum Chip<'a> {
    Icon(Icon),
    Words(&'a str),
}

impl Chip<'_> {
    /// How wide it is.
    pub fn width(self, ui: &Ui, t: &Tokens) -> f32 {
        match self {
            Self::Icon(_) => t.min_target,
            Self::Words(words) => (width_of(ui, words, Role::Label.weight(500.0)) + t.space_xs * 2.0).max(t.min_target),
        }
    }
}

/// A small button in a row as tall as `interact_size`, for a strip of them on a card. It has no edge;
/// `on` marks the one of them in use, `off` one that can't be used now.
pub fn chip(ui: &mut Ui, t: &Tokens, face: Chip<'_>, name: &str, on: bool, off: bool) -> Response {
    let size = vec2(face.width(ui, t), ui.spacing().interact_size.y);
    switched(ui, off.then_some(""), |ui| {
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        response.widget_info(|| info(WidgetType::Button, ui.is_enabled(), name, None));
        if ui.is_rect_visible(rect) {
            let ink = if off {
                t.text_off
            } else {
                let rest = if on { t.control_fill_pressed } else { Color32::TRANSPARENT };
                let over = if on { t.control_fill_pressed } else { t.control_fill_hover };
                ui.painter().rect_filled(rect, t.key_radius, fill(ui, &response, rest, over, t.control_fill_pressed));
                if on || state(ui, &response) != State::Rest { t.text } else { t.text_muted }
            };
            match face {
                Chip::Icon(icon) => icon.paint(ui.ctx(), ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(t.icon_small_size)), ink, t),
                Chip::Words(words) => {
                    let words = line(ui, words, Role::Label.weight(500.0));
                    ui.painter().galley(rect.center() - words.size() / 2.0, words, ink);
                }
            }
            ring(ui, &response, rect, f32::from(t.key_radius), t);
        }
        response
    })
}

/// One of a few, side by side in a trough. `name` says what is being chosen; every part keeps its own
/// name and stays a button that is pressed or not, as a selectable label is. The response has changed
/// when `value` has.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, t: &Tokens, name: &str, value: &mut T, items: &[(T, &str)]) -> Response {
    parts(ui, t, name, value, items, WidgetType::SelectableLabel, false)
}

/// [`segmented`] on a line of its own, all of it.
pub(crate) fn segmented_across<T: PartialEq + Copy>(ui: &mut Ui, t: &Tokens, name: &str, value: &mut T, items: &[(T, &str)]) -> Response {
    parts(ui, t, name, value, items, WidgetType::SelectableLabel, true)
}

/// [`segmented`] for the answer to a question: a screen reader hears radio buttons, one of which is
/// chosen.
pub fn radios<T: PartialEq + Copy>(ui: &mut Ui, t: &Tokens, name: &str, value: &mut T, items: &[(T, &str)]) -> Response {
    parts(ui, t, name, value, items, WidgetType::RadioButton, false)
}

fn parts<T: PartialEq + Copy>(ui: &mut Ui, t: &Tokens, name: &str, value: &mut T, items: &[(T, &str)], kind: WidgetType, across: bool) -> Response {
    let words: Vec<_> = items.iter().map(|(_, text)| line(ui, text, Role::Label.weight(500.0))).collect();
    let [_, padding, _] = t.button_padding_x;
    let wanted: f32 = words.iter().map(|words| words.size().x + padding * 2.0).sum();
    let room = (ui.available_width() - t.inset * 2.0).max(t.control_height);
    // Too narrow for all of them: every part gives way in proportion, and says its name on hover.
    let share = if wanted > room || across && wanted > 0.0 { room / wanted } else { 1.0 };
    let (rect, mut all) = ui.allocate_exact_size(vec2(wanted * share + t.inset * 2.0, t.control_height), Sense::hover());
    all.widget_info(|| WidgetInfo::labeled(WidgetType::RadioGroup, ui.is_enabled(), name));
    ui.painter().rect_filled(rect, t.control_radius, t.prompt_fill);
    outline(ui, rect, t.hairline, t);
    let mut left = rect.left() + t.inset;
    for (n, ((item, text), words)) in items.iter().zip(words).enumerate() {
        let width = (words.size().x + padding * 2.0) * share;
        let part = Rect::from_min_size(pos2(left, rect.top() + t.inset), vec2(width, rect.height() - t.inset * 2.0));
        left += width;
        let response = ui.interact(part, all.id.with(n), Sense::click());
        let chosen = *value == *item;
        response.widget_info(|| WidgetInfo::selected(kind, ui.is_enabled(), chosen, *text));
        let rest = if chosen { t.control_fill_pressed } else { Color32::TRANSPARENT };
        let over = if chosen { t.control_fill_pressed } else { t.control_fill_hover };
        ui.painter().rect_filled(part, t.tile_radius, fill(ui, &response, rest, over, t.control_fill_pressed));
        let ink = if chosen || state(ui, &response) != State::Rest { t.text } else { t.text_muted };
        let words = if share < 1.0 { cut(ui, text, Role::Label.weight(500.0), (width - t.space_xs * 2.0).max(0.0)) } else { words };
        ui.painter().galley(part.center() - words.size() / 2.0, words, ink);
        ring(ui, &response, part, f32::from(t.tile_radius), t);
        if response.clicked() && !chosen {
            *value = *item;
            all.mark_changed();
        }
        if share < 1.0 {
            response.on_hover_text(*text);
        }
    }
    all
}

/// How wide a [`segmented`] is that has the room it wants.
pub fn segmented_width<T>(ui: &Ui, t: &Tokens, items: &[(T, &str)]) -> f32 {
    let [_, padding, _] = t.button_padding_x;
    items.iter().map(|(_, text)| width_of(ui, text, Role::Label.weight(500.0)) + padding * 2.0).sum::<f32>() + t.inset * 2.0
}

/// On or off, at once. `name` is what it switches; the words beside it are the caller's.
pub fn switch(ui: &mut Ui, t: &Tokens, name: &str, on: &mut bool) -> Response {
    let (hit, mut response) = ui.allocate_exact_size(vec2(t.switch_width, t.switch_height.max(t.min_target)), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *on, name));
    if ui.is_rect_visible(hit) {
        let rect = Rect::from_center_size(hit.center(), vec2(t.switch_width, t.switch_height));
        paint_switch(ui, &response, rect, *on, false, t);
        ring(ui, &response, rect, t.switch_height / 2.0, t);
    }
    response
}

/// A switch's track and knob in `rect`, for a control that is answered elsewhere.
fn paint_switch(ui: &Ui, response: &Response, rect: Rect, on: bool, off: bool, t: &Tokens) {
    let radius = rect.height() / 2.0;
    let slid = ui.ctx().animate_bool_with_time(response.id.with("slid"), on, crate::theme::press_time(ui.ctx()));
    let painter = ui.painter();
    let (track, knob) = if off {
        (Color32::TRANSPARENT, t.text_off)
    } else if on {
        (fill(ui, response, t.accent, t.accent_hover, t.accent_pressed), t.accent_ink)
    } else {
        (fill(ui, response, t.prompt_fill, t.control_fill_hover, t.control_fill_pressed), t.control_stroke)
    };
    painter.rect_filled(rect, radius, track);
    if !on || off {
        painter.rect_stroke(rect, radius, Stroke::new(t.stroke_medium, if off { t.hairline } else { t.control_stroke }), StrokeKind::Inside);
    }
    let reach = egui::lerp(rect.left() + radius..=rect.right() - radius, slid);
    painter.circle_filled(pos2(reach, rect.center().y), radius - t.space_xs, knob);
}

/// A checkbox and what it means. The words are part of it: a press on them counts.
pub fn checkbox(ui: &mut Ui, t: &Tokens, label: &str, on: &mut bool) -> Response {
    let room = check_room(ui, t);
    let words = wrapped(ui, label, Role::Body.weight(400.0), room);
    check(ui, t, label, words, on)
}

/// A [`checkbox`] that picks a thing out of a list by its name, on one line: a name cut short is said
/// in full on hover. A reason in `why_not` switches it off, and is said instead.
pub fn pick(ui: &mut Ui, t: &Tokens, name: &str, on: &mut bool, why_not: Option<&str>) -> Response {
    let words = cut(ui, name, Role::Name.weight(500.0), check_room(ui, t));
    let elided = words.elided;
    let response = switched(ui, why_not, |ui| check(ui, t, name, words, on));
    if elided { response.on_hover_text(name) } else { response }
}

fn check_room(ui: &Ui, t: &Tokens) -> f32 {
    (ui.available_width() - t.check_size - t.space_s).max(t.control_height)
}

fn check(ui: &mut Ui, t: &Tokens, label: &str, words: Arc<Galley>, on: &mut bool) -> Response {
    let lead = t.check_size + t.space_s;
    let (rect, mut response) = ui.allocate_exact_size(vec2(lead + words.size().x, words.size().y.max(t.min_target)), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *on, label));
    if ui.is_rect_visible(rect) {
        // Beside the first line of what may be several.
        let first = rect.top() + (rect.height() - words.size().y) / 2.0 + Role::Body.line_height() / 2.0;
        let tick = tick_box(ui, &response, pos2(rect.left() + t.check_size / 2.0, first), Some(*on), t);
        let ink = if ui.is_enabled() { t.text } else { t.text_off };
        ui.painter().galley(pos2(rect.left() + lead, rect.center().y - words.size().y / 2.0), words, ink);
        ring(ui, &response, tick, f32::from(t.check_radius), t);
    }
    response
}

/// A checkbox without words, for a row that says what it is: `name` is what a screen reader hears. All
/// of `size` takes the press.
pub fn tick(ui: &mut Ui, t: &Tokens, name: &str, on: &mut bool, size: Vec2) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *on, name));
    paint_tick(ui, t, &response, rect, Some(*on));
    response
}

/// A button that looks like the checkbox of everything below it, `name` saying what a press does. `all`
/// is `None` while only some of it is checked.
pub fn tick_all(ui: &mut Ui, t: &Tokens, name: &str, all: Option<bool>, size: Vec2) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| info(WidgetType::Button, ui.is_enabled(), name, None));
    paint_tick(ui, t, &response, rect, all);
    response
}

fn paint_tick(ui: &Ui, t: &Tokens, response: &Response, rect: Rect, on: Option<bool>) {
    if ui.is_rect_visible(rect) {
        let tick = tick_box(ui, response, rect.center(), on, t);
        ring(ui, response, tick, f32::from(t.check_radius), t);
    }
}

/// The box of a checkbox round `middle`, a dash in it when `on` is `None`; where it stands.
pub(crate) fn tick_box(ui: &Ui, response: &Response, middle: egui::Pos2, on: Option<bool>, t: &Tokens) -> Rect {
    let tick = Rect::from_center_size(middle, Vec2::splat(t.check_size));
    if on == Some(false) {
        ui.painter().rect_filled(tick, t.check_radius, fill(ui, response, t.prompt_fill, t.control_fill_hover, t.control_fill_pressed));
        ui.painter().rect_stroke(tick, t.check_radius, Stroke::new(t.stroke_medium, t.control_stroke), StrokeKind::Inside);
    } else {
        let mark = if on.is_some() { Icon::Check } else { Icon::Minus };
        ui.painter().rect_filled(tick, t.check_radius, fill(ui, response, t.accent, t.accent_hover, t.accent_pressed));
        mark.paint(ui.ctx(), ui.painter(), Rect::from_center_size(middle, Vec2::splat(t.icon_small_size)), t.accent_ink, t);
    }
    tick
}

/// Between them a [`stepper`] keeps this much for its number: the plus stays under the pointer.
const COUNT: f32 = 18.0;

/// How wide a [`stepper`] is.
pub fn stepper_width(t: &Tokens) -> f32 {
    t.min_target * 2.0 + COUNT
}

/// How many: a number between a minus and a plus, named by `names` ("Fewer variations", "More
/// variations"). Returns the step asked for: -1, 0 or 1. A button is off at its end of `range`.
pub fn stepper(ui: &mut Ui, t: &Tokens, value: u32, range: std::ops::RangeInclusive<u32>, names: [&str; 2]) -> i32 {
    steps(ui, t, &format!("{value}×"), |_| COUNT, [value > *range.start(), value < *range.end()], names)
}

/// [`stepper`] for any number, `shown` with its unit. `can` says which of the two buttons there is a
/// step for.
pub fn number_stepper(ui: &mut Ui, t: &Tokens, shown: &str, can: [bool; 2], names: [&str; 2]) -> i32 {
    steps(ui, t, shown, |words| words.max(t.min_target), can, names)
}

/// Both steppers. `keep` says how much room the number gets, from how wide its words are.
fn steps(ui: &mut Ui, t: &Tokens, shown: &str, keep: impl FnOnce(f32) -> f32, can: [bool; 2], names: [&str; 2]) -> i32 {
    let ([fewer, more], [down, up]) = (names, can);
    let mut step = 0i32;
    // The minus is at the left whichever way the row around it runs.
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let words = line(ui, shown, Role::Name.weight(500.0));
    let number = keep(words.size().x);
    let (side, _) = Size::Card.icon(t);
    ui.allocate_ui_with_layout(vec2(number + side * 2.0, side.max(t.min_target)), layout, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let end = |ui: &mut Ui, icon, name, can: bool| {
            let response = switched(ui, (!can).then_some(""), |ui| glyph(ui, t, icon, name, Size::Card, false, !can));
            response.on_hover_text(name).clicked()
        };
        if end(ui, Icon::Minus, fewer, down) {
            step = step.saturating_sub(1);
        }
        // Two digits lean into the blank round the signs.
        let (rect, label) = ui.allocate_exact_size(vec2(number, t.min_target), Sense::hover());
        label.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, shown));
        ui.painter().galley(rect.center() - words.size() / 2.0, words, t.text);
        if end(ui, Icon::Plus, more, up) {
            step = step.saturating_add(1);
        }
    });
    step
}

/// Something is under way, for as long as nobody knows: a small ring that turns, and what it is.
pub fn busy(ui: &mut Ui, t: &Tokens, words: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_s;
        ui.spacing_mut().interact_size.y = t.min_target;
        turning(ui, t);
        ui.add(egui::Label::new(Role::Body.text(words, t.text)).wrap());
    });
}

/// That ring. With less motion it stands still, but still looks now and then whether the work is done, as
/// what waits for it may only ask while it is drawn.
pub fn turning(ui: &mut Ui, t: &Tokens) -> Response {
    if !crate::theme::reduced_motion(ui.ctx()) {
        return ui.add(egui::Spinner::new().size(t.icon_size).color(t.text_muted));
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(t.icon_size), Sense::hover());
    response.widget_info(|| WidgetInfo::new(egui::WidgetType::ProgressIndicator));
    // Three quarters of a circle, as the one that turns has.
    let radius = rect.width() / 2.0 - t.stroke_strong;
    let points = (0..=18).map(|step| rect.center() + radius * Vec2::angled(std::f32::consts::TAU * 0.75 * step as f32 / 18.0));
    ui.painter().add(egui::Shape::line(points.collect(), Stroke::new(t.stroke_strong, t.text_muted)));
    response
}

/// How far something is, as a thin line. The words beside it say the same.
pub fn progress(ui: &mut Ui, t: &Tokens, fraction: f32) {
    meter(ui, t, fraction, t.accent);
}

/// How full something is, as a thin line in `color`. The words beside it say the same.
pub fn meter(ui: &mut Ui, t: &Tokens, fraction: f32, color: Color32) -> Response {
    let done = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), t.focus_ring_width), Sense::hover());
    response.widget_info(|| WidgetInfo { value: Some(f64::from(done * 100.0).floor()), ..WidgetInfo::new(WidgetType::ProgressIndicator) });
    ui.painter().rect_filled(rect, rect.height() / 2.0, t.control_fill_pressed);
    let made = Rect::from_min_size(rect.min, vec2(rect.width() * done, rect.height()));
    ui.painter().rect_filled(made, rect.height() / 2.0, color);
    response
}

/// How wide a [`key_cap`] is.
pub fn key_cap_width(ui: &Ui, t: &Tokens, text: &str) -> f32 {
    (keys(ui, t, text).size().x + t.space_xs * 2.0).max(t.key_cap_height)
}

/// A key to press, as it is written on it.
pub fn key_cap(ui: &mut Ui, t: &Tokens, text: &str) -> Response {
    let words = keys(ui, t, text);
    let size = vec2((words.size().x + t.space_xs * 2.0).max(t.key_cap_height), t.key_cap_height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, text));
    ui.painter().rect(rect, t.key_radius, t.control_fill, Stroke::new(t.stroke_hairline, t.button_stroke), StrokeKind::Inside);
    ui.painter().galley(rect.center() - words.size() / 2.0, words, t.text_muted);
    response
}

/// A small icon before a line of words `height` tall. It is decoration: the words say the same.
pub fn mark(ui: &mut Ui, t: &Tokens, icon: Icon, color: Color32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(t.icon_small_size, height), Sense::hover());
    icon.paint(ui.ctx(), ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(t.icon_small_size)), color, t);
}

/// Adds a control that `why_not` switches off, which it says on hover. It isn't faded: what is off
/// has colours of its own.
fn switched(ui: &mut Ui, why_not: Option<&str>, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    let Some(why) = why_not else { return add(ui) };
    let response = crate::stock::waiting(ui, true, |ui| ui.add_enabled(false, add));
    if why.is_empty() { response } else { response.on_disabled_hover_text(why) }
}

/// A control's name and kind for a screen reader, and what it holds.
fn info(kind: WidgetType, enabled: bool, name: &str, value: Option<&str>) -> WidgetInfo {
    let mut info = WidgetInfo::labeled(kind, enabled, name);
    info.current_text_value = value.map(str::to_owned);
    info
}

/// What the pointer is doing to `response`.
///
/// A picture test can ask for a state, to draw all of them at once.
#[cfg_attr(not(test), allow(unused_variables))]
fn state(ui: &Ui, response: &Response) -> State {
    #[cfg(test)]
    if let Some(forced) = controls_tests::forced(ui) {
        return forced;
    }
    State::of(response)
}

/// A control's ground, which fades to `over` as the pointer arrives and answers a press at once.
pub(crate) fn fill(ui: &Ui, response: &Response, rest: Color32, over: Color32, pressed: Color32) -> Color32 {
    let state = state(ui, response);
    let near = ui.ctx().animate_bool_with_time(response.id.with("near"), state != State::Rest, crate::theme::press_time(ui.ctx()));
    if state == State::Pressed { pressed } else { rest.lerp_to_gamma(over, near) }
}

fn outline(ui: &Ui, rect: Rect, color: Color32, t: &Tokens) {
    ui.painter().rect_stroke(rect, t.control_radius, Stroke::new(t.stroke_hairline, color), StrokeKind::Inside);
}

/// The focus ring round `rect`, when the keyboard brought the focus here.
pub(crate) fn ring(ui: &Ui, response: &Response, rect: Rect, radius: f32, t: &Tokens) {
    crate::focus::ring_if_focused(ui, ui.painter(), response, rect, radius, 1.0, t);
    #[cfg(test)]
    if controls_tests::forced_focus(ui) {
        crate::focus::paint_ring(ui.painter(), rect, radius, 1.0, t);
    }
}

/// [`ring`] just inside `rect`, for a control of a bar or the rail: outside it there is no room between
/// its neighbours and the bar's edge.
pub(crate) fn ring_inside(ui: &Ui, response: &Response, rect: Rect, radius: f32, t: &Tokens) {
    let inset = t.focus_ring_gap + t.focus_ring_width;
    ring(ui, response, rect.shrink(inset), (radius - inset).max(0.0), t);
}

/// `text` on one line, whatever its width; its colour is given when it is painted.
fn line(ui: &Ui, text: &str, role: StyledRole) -> Arc<Galley> {
    wrapped(ui, text, role, f32::INFINITY)
}

/// `text` over as many lines as `width` asks for.
fn wrapped(ui: &Ui, text: &str, role: StyledRole, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), role.format(Color32::PLACEHOLDER));
    job.wrap.max_width = width;
    ui.painter().layout_job(job)
}

/// `text` on one line of at most `width`, ending in … when it is longer.
pub(crate) fn cut(ui: &Ui, text: &str, role: StyledRole, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), role.format(Color32::PLACEHOLDER));
    job.wrap = TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// A shortcut, as [`key_cap`] and the rows of a menu write it: "Equals" and "Minus" are for ears.
fn keys(ui: &Ui, t: &Tokens, text: &str) -> Arc<Galley> {
    let mut format = Role::Caps.format(Color32::PLACEHOLDER);
    format.font_id.size = t.key_cap_size;
    format.extra_letter_spacing = 0.0;
    let text = text.replace("Equals", "=").replace("Minus", "−");
    ui.painter().layout_job(LayoutJob::single_section(text, format))
}

/// How wide [`small_choice`] is.
pub fn small_choice_width(ui: &Ui, t: &Tokens, shown: &str) -> f32 {
    // The arrow has its own blank round it.
    line(ui, shown, Role::Label.weight(500.0)).size().x + t.space_xs * 2.0 + t.icon_small_size
}

/// One of several where there is no room for a label: `shown`, the one in use, and a small arrow.
/// `name` says what is chosen. The caller opens the menu when it is clicked.
pub fn small_choice(ui: &mut Ui, t: &Tokens, name: &str, shown: &str, why_not: Option<&str>) -> Response {
    let off = why_not.is_some();
    switched(ui, why_not, |ui| {
        let words = line(ui, shown, Role::Label.weight(500.0));
        let (rect, response) = ui.allocate_exact_size(vec2(small_choice_width(ui, t, shown), t.min_target), Sense::click());
        response.widget_info(|| info(WidgetType::ComboBox, ui.is_enabled(), name, Some(shown)));
        let ink = if off {
            t.text_off
        } else {
            ui.painter().rect_filled(rect, t.tile_radius, fill(ui, &response, Color32::TRANSPARENT, t.control_fill_hover, t.control_fill_pressed));
            if state(ui, &response) == State::Rest { t.text_muted } else { t.text }
        };
        let arrow = Rect::from_center_size(pos2(rect.right() - t.space_xs - t.icon_small_size / 2.0, rect.center().y), Vec2::splat(t.icon_small_size));
        Icon::Down.paint(ui.ctx(), ui.painter(), arrow, ink, t);
        ui.painter().galley(pos2(rect.left() + t.space_xs, rect.center().y - words.size().y / 2.0), words, ink);
        ring(ui, &response, rect, f32::from(t.tile_radius), t);
        response
    })
}

/// A setting that is counted, in one row: its name, then `shown` between a minus and a plus named by
/// `names`. `can` says which of the two there is a step for. Returns the step asked for.
pub fn count_row(ui: &mut Ui, t: &Tokens, label: &str, shown: &str, can: [bool; 2], names: [&str; 2]) -> i32 {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width().max(t.min_target), t.card_row_height), Sense::hover());
    ui.painter().rect_filled(rect, t.control_radius, t.control_fill);
    let name = line(ui, label, Role::Label.weight(500.0));
    ui.painter().galley(pos2(rect.left() + t.space_s + t.inset, rect.center().y - name.size().y / 2.0), name, t.text_muted);
    let words = line(ui, shown, Role::Name.weight(500.0));
    let side = t.min_target;
    let number = words.size().x.max(side);
    let mut place = Rect::from_min_size(pos2(rect.right() - t.inset - side * 2.0 - number, rect.center().y - side / 2.0), Vec2::splat(side));
    let mut step = 0;
    for ((icon, by), (can, name)) in [(Icon::Minus, -1), (Icon::Plus, 1)].into_iter().zip(can.into_iter().zip(names)) {
        let mut half = ui.new_child(egui::UiBuilder::new().id_salt((response.id, name)).max_rect(place));
        let clicked = switched(&mut half, (!can).then_some(""), |ui| glyph(ui, t, icon, name, Size::Card, false, !can));
        if clicked.on_hover_text(name).clicked() {
            step = by;
        }
        place = place.translate(vec2(side + number, 0.0));
    }
    let middle = pos2(rect.right() - t.inset - side - number / 2.0, rect.center().y);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, format!("{label}: {shown}")));
    ui.painter().galley(middle - words.size() / 2.0, words, t.text);
    step
}

#[cfg(test)]
#[path = "controls/controls_tests.rs"]
mod controls_tests;

#[cfg(test)]
#[path = "controls/card_tests.rs"]
mod card_tests;

#[cfg(test)]
#[path = "controls/bare_tests.rs"]
mod bare_tests;
