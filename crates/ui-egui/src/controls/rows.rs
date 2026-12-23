//! Rows that are one button each: a menu's, a list of things to choose, and a list of things made.
use egui::{Color32, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2};

use super::{cut, fill, info, keys, line, ring, state};
use crate::icons::Icon;
use crate::theme::{State, Tokens};
use crate::type_roles::Role;

/// The small picture that leads a row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tile<'a> {
    /// What kind of thing it is, in the colour of its type.
    Kind(Icon, Color32),
    /// The first letter of a name.
    Letter(&'a str),
    /// A picture of the thing itself, and its size: its middle is shown.
    Picture(egui::TextureId, [u32; 2]),
}

impl Tile<'_> {
    /// The kind of thing as an outline, for a card that is switched off.
    pub(crate) fn outline(self, ui: &Ui, rect: Rect, t: &Tokens) {
        let Self::Kind(icon, color) = self else { return self.paint(ui, rect, t) };
        ui.painter().rect_stroke(rect, t.tile_radius, Stroke::new(t.stroke_hairline, color), StrokeKind::Inside);
        icon.paint(ui.ctx(), ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(t.icon_small_size)), color, t);
    }

    pub(crate) fn paint(self, ui: &Ui, rect: Rect, t: &Tokens) {
        let radius = if rect.height() < t.control_height { t.tile_radius } else { t.control_radius };
        let painter = ui.painter();
        match self {
            Self::Kind(icon, color) => {
                painter.rect_filled(rect, radius, color.gamma_multiply(t.tile_tint));
                let side = if rect.height() < t.control_height {
                    t.icon_small_size
                } else if rect.height() < t.object_picture {
                    t.icon_size
                } else {
                    t.icon_rail_size
                };
                icon.paint(ui.ctx(), painter, Rect::from_center_size(rect.center(), Vec2::splat(side)), color, t);
            }
            Self::Letter(name) => {
                painter.rect_filled(rect, radius, t.control_fill);
                let first: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                let letter = line(ui, &first, Role::Name.weight(600.0));
                painter.galley(rect.center() - letter.size() / 2.0, letter, t.text);
            }
            Self::Picture(texture, size) => {
                let [w, h] = size.map(|side| side.max(1) as f32);
                let middle = Rect::from_center_size(pos2(0.5, 0.5), Vec2::splat(w.min(h)) / vec2(w, h));
                egui::Image::new((texture, rect.size())).uv(middle).corner_radius(radius).paint_at(ui, rect);
            }
        }
    }
}

/// A tile `side` across. It is decoration: the words beside it name the thing.
pub fn tile(ui: &mut Ui, t: &Tokens, tile: Tile<'_>, side: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    if ui.is_rect_visible(rect) {
        tile.paint(ui, rect, t);
    }
    response
}

/// The ground of a row, full width, and its response. `lit` is the row the keyboard is on.
fn ground(ui: &mut Ui, height: f32, lit: bool, t: &Tokens) -> (Rect, Response) {
    let width = ui.available_width().max(t.control_height);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if ui.is_rect_visible(rect) {
        let rest = if lit { t.control_fill_hover } else { Color32::TRANSPARENT };
        ui.painter().rect_filled(rect, t.control_radius, fill(ui, &response, rest, t.control_fill_hover, t.control_fill_pressed));
        ring(ui, &response, rect.shrink(t.focus_ring_gap + t.focus_ring_width), f32::from(t.control_radius) - t.focus_ring_width, t);
    }
    (rect, response)
}

/// A line of a menu: what it does, and its shortcut. The column for the icon is always kept free, so
/// that the words line up.
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuRow<'a> {
    pub icon: Option<Icon>,
    pub name: &'a str,
    /// Something to know first, such as a price.
    pub detail: Option<&'a str>,
    /// The shortcut, as a person reads it.
    pub keys: Option<&'a str>,
    /// It opens another menu.
    pub submenu: bool,
    /// That menu is open.
    pub open: bool,
    /// It is one of several choices, and whether it is the one in use: that has a check where the
    /// others have no icon.
    pub chosen: Option<bool>,
    /// Why it can't be chosen now, said on hover.
    pub why_not: Option<&'a str>,
}

impl MenuRow<'_> {
    pub fn show(self, ui: &mut Ui, t: &Tokens) -> Response {
        super::switched(ui, self.why_not, |ui| self.paint(ui, t))
    }

    fn paint(self, ui: &mut Ui, t: &Tokens) -> Response {
        let (rect, response) = ground(ui, t.control_height, self.open, t);
        response.widget_info(|| match self.chosen {
            Some(chosen) => WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), chosen, self.name),
            None => info(WidgetType::Button, ui.is_enabled(), self.name, self.detail),
        });
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let off = self.why_not.is_some();
        let quiet = match state(ui, &response) {
            _ if off => t.text_off,
            State::Pressed => t.text,
            _ => t.text_muted,
        };
        let inner = rect.shrink2(vec2(t.space_s, 0.0));
        let icon =
            |icon: Icon, x: f32| icon.paint(ui.ctx(), ui.painter(), Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(t.icon_size)), quiet, t);
        if let Some(shown) = self.chosen.map_or(self.icon, |chosen| chosen.then_some(Icon::Check)) {
            icon(shown, inner.left() + t.icon_size / 2.0);
        }
        let mut right = inner.right();
        if self.submenu {
            icon(Icon::Right, right - t.icon_size / 2.0);
            right -= t.icon_size + t.space_s;
        }
        for galley in [self.keys.map(|text| keys(ui, t, text)), self.detail.map(|text| line(ui, text, Role::Hint.weight(400.0)))].into_iter().flatten() {
            right -= galley.size().x;
            ui.painter().galley(pos2(right, rect.center().y - galley.size().y / 2.0), galley, quiet);
            right -= t.space_m;
        }
        let left = inner.left() + t.icon_size + t.space_s;
        let name = cut(ui, self.name, Role::Name.weight(500.0), (right - left).max(0.0));
        ui.painter().galley(pos2(left, rect.center().y - name.size().y / 2.0), name, if off { t.text_off } else { t.text });
        response
    }
}

/// Something to choose from a list: what it is, what it does, and the key that does the same.
#[derive(Clone, Copy, Debug)]
pub struct ChoiceRow<'a> {
    pub tile: Tile<'a>,
    pub name: &'a str,
    pub hint: &'a str,
    pub key: Option<&'a str>,
    /// The keyboard is on it.
    pub lit: bool,
}

impl ChoiceRow<'_> {
    pub fn show(self, ui: &mut Ui, t: &Tokens) -> Response {
        let (rect, response) = ground(ui, t.bar_height, self.lit, t);
        response.widget_info(|| {
            let mut info = WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), self.lit, self.name);
            info.current_text_value = Some(self.hint.to_owned());
            info
        });
        if ui.is_rect_visible(rect) {
            let quiet = if state(ui, &response) == State::Pressed { t.text } else { t.text_muted };
            let picture = Rect::from_center_size(rect.left_center() + vec2(TILE_INSET + t.control_height / 2.0, 0.0), Vec2::splat(t.control_height));
            self.tile.paint(ui, picture, t);
            let mut right = rect.right() - t.space_m;
            if let Some(key) = self.key {
                let key = keys(ui, t, key);
                right -= key.size().x;
                ui.painter().galley(pos2(right, rect.center().y - key.size().y / 2.0), key, quiet);
                right -= t.space_m;
            }
            two_lines(ui, picture.right() + t.space_m, right, rect.center().y, [self.name, self.hint], quiet, t);
        }
        response
    }
}

/// From a row's edge to its tile.
const TILE_INSET: f32 = 6.0;

/// Something that was made or can be used, with two facts about it at the right (its price and its
/// time). `chosen` is the one in use: it has an outline, and says so to a screen reader; the row's
/// words have to say it too.
#[derive(Clone, Copy, Debug)]
pub struct ObjectRow<'a> {
    pub picture: Tile<'a>,
    pub name: &'a str,
    pub hint: &'a str,
    pub right: [&'a str; 2],
    pub chosen: bool,
}

impl ObjectRow<'_> {
    pub fn show(self, ui: &mut Ui, t: &Tokens) -> Response {
        let (rect, response) = ground(ui, t.object_row_height, false, t);
        response.widget_info(|| {
            let mut info = WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), self.chosen, self.name);
            let facts: Vec<&str> = [self.hint].into_iter().chain(self.right).filter(|fact| !fact.is_empty()).collect();
            info.current_text_value = Some(facts.join(", "));
            info
        });
        if ui.is_rect_visible(rect) {
            let quiet = if state(ui, &response) == State::Pressed { t.text } else { t.text_muted };
            if self.chosen {
                ui.painter().rect_stroke(rect, t.control_radius, Stroke::new(t.stroke_medium, t.accent), StrokeKind::Inside);
            }
            let picture = Rect::from_center_size(rect.left_center() + vec2(t.space_s + t.object_picture / 2.0, 0.0), Vec2::splat(t.object_picture));
            self.picture.paint(ui, picture, t);
            let [first, second] = self.right;
            let facts = [line(ui, first, Role::Name.weight(500.0)), line(ui, second, Role::Hint.weight(400.0))];
            let widest = facts.iter().map(|fact| fact.size().x).fold(0.0, f32::max);
            let right = rect.right() - t.space_m;
            let [name_line, hint_line] = [Role::Name.line_height(), Role::Hint.line_height()];
            let top = rect.center().y - (name_line + hint_line) / 2.0;
            for (fact, (y, ink)) in facts.into_iter().zip([(top, t.text), (top + name_line, quiet)]) {
                ui.painter().galley(pos2(right - fact.size().x, y), fact, ink);
            }
            let room = if widest > 0.0 { right - widest - t.space_m } else { right };
            two_lines(ui, picture.right() + t.space_m, room, rect.center().y, [self.name, self.hint], quiet, t);
        }
        response
    }
}

/// A name with a quieter line under it, centred on `middle` and cut at `right`. Without a second line
/// the name stands alone in the middle.
fn two_lines(ui: &Ui, left: f32, right: f32, middle: f32, text: [&str; 2], quiet: Color32, t: &Tokens) {
    let [name, hint] = text;
    let room = (right - left).max(0.0);
    let below = if hint.is_empty() { 0.0 } else { Role::Hint.line_height() };
    let top = middle - (Role::Name.line_height() + below) / 2.0;
    let name = cut(ui, name, Role::Name.weight(500.0), room);
    ui.painter().galley(pos2(left, top), name, t.text);
    if !hint.is_empty() {
        let hint = cut(ui, hint, Role::Hint.weight(400.0), room);
        ui.painter().galley(pos2(left, top + Role::Name.line_height()), hint, quiet);
    }
}
