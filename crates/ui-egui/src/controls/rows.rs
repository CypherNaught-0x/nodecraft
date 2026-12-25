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

impl Default for Tile<'_> {
    fn default() -> Self {
        Self::Letter("")
    }
}

impl Tile<'_> {
    /// The kind of thing as an outline, for a card that is switched off.
    pub(crate) fn outline(self, ui: &Ui, rect: Rect, t: &Tokens) {
        let Self::Kind(icon, color) = self else { return self.paint(ui, rect, false, t) };
        ui.painter().rect_stroke(rect, t.tile_radius, Stroke::new(t.stroke_hairline, color), StrokeKind::Inside);
        icon.paint(ui.ctx(), ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(t.icon_small_size)), color, t);
    }

    /// `off` is for a thing that can't be chosen now.
    pub(crate) fn paint(self, ui: &Ui, rect: Rect, off: bool, t: &Tokens) {
        let radius = if rect.height() < t.control_height { t.tile_radius } else { t.control_radius };
        let painter = ui.painter();
        match self {
            Self::Kind(icon, color) => {
                let color = if off { t.text_off } else { color };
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
                painter.galley(rect.center() - letter.size() / 2.0, letter, if off { t.text_off } else { t.text });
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
        tile.paint(ui, rect, false, t);
    }
    response
}

/// The rows of a long list, `height` tall each, in a panel that scrolls: only those in sight are drawn.
/// `key` tells one from another wherever it stands.
pub fn rows_in_view<K: std::hash::Hash + std::fmt::Debug>(
    ui: &mut Ui,
    height: f32,
    count: usize,
    key: impl Fn(usize) -> K,
    mut add: impl FnMut(&mut Ui, usize),
) {
    if count == 0 {
        return;
    }
    let gap = ui.spacing().item_spacing.y;
    let step = (height + gap).max(1.0);
    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), step * count as f32 - gap), Sense::hover());
    let view = ui.clip_rect().intersect(all);
    if !view.is_positive() {
        return;
    }
    let first = ((view.top() - all.top()) / step).floor().max(0.0) as usize;
    let end = (((view.bottom() - all.top()) / step).ceil().max(0.0) as usize).min(count);
    for at in first..end {
        let rect = Rect::from_min_size(pos2(all.left(), all.top() + at as f32 * step), vec2(all.width(), height));
        let id = ui.id().with(("row", key(at)));
        add(&mut ui.new_child(egui::UiBuilder::new().id(id).max_rect(rect)), at);
    }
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
    /// A colour it stands for, as a dot in the icon's place.
    pub dot: Option<Color32>,
    pub name: &'a str,
    /// The name a screen reader hears, when it says more. It has to contain `name`.
    pub say: Option<&'a str>,
    /// Something to know first, such as a price.
    pub detail: Option<&'a str>,
    /// `detail` asks for something to be done.
    pub alert: bool,
    /// The shortcut, as a person reads it.
    pub keys: Option<&'a str>,
    /// It opens another menu.
    pub submenu: bool,
    /// That menu is open, or the keyboard is on the row while the focus is elsewhere.
    pub open: bool,
    /// It is one of several choices, and whether it is the one in use: that has a check where the
    /// others have no icon.
    pub chosen: Option<bool>,
    /// It is a checkbox, and whether it is on: the box stands in the icon's place, before the dot.
    pub ticked: Option<bool>,
    /// Why it can't be chosen now, said on hover.
    pub why_not: Option<&'a str>,
}

impl MenuRow<'_> {
    pub fn show(self, ui: &mut Ui, t: &Tokens) -> Response {
        super::switched(ui, self.why_not, |ui| self.paint(ui, t))
    }

    fn paint(self, ui: &mut Ui, t: &Tokens) -> Response {
        let (rect, response) = ground(ui, t.control_height, self.open, t);
        let said = self.say.unwrap_or(self.name);
        response.widget_info(|| match (self.chosen, self.ticked) {
            (_, Some(on)) => WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), on, said),
            (Some(chosen), _) => WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), chosen, said),
            (None, None) => info(WidgetType::Button, ui.is_enabled(), said, self.detail),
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
        let mut left = inner.left() + t.icon_size + t.space_s;
        let column = pos2(inner.left() + t.icon_size / 2.0, rect.center().y);
        let dot = |at| ui.painter().circle_filled(at, t.tag_marker_width, self.dot.filter(|_| !off).unwrap_or(t.text_off));
        if let Some(on) = self.ticked {
            super::tick_box(ui, &response, column, Some(on), t);
            if self.dot.is_some() {
                dot(pos2(left + t.tag_marker_width, column.y));
                left += t.tag_marker_width * 2.0 + t.space_s;
            }
        } else if let Some(shown) = self.chosen.map_or(self.icon, |chosen| chosen.then_some(Icon::Check)) {
            icon(shown, column.x);
        } else if self.dot.is_some() {
            dot(column);
        }
        let mut right = inner.right();
        if self.submenu {
            icon(Icon::Right, right - t.icon_size / 2.0);
            right -= t.icon_size + t.space_s;
        }
        let detail = self.detail.map(|text| (line(ui, text, Role::Hint.weight(400.0)), if self.alert && !off { t.stale } else { quiet }));
        for (galley, color) in [self.keys.map(|text| (keys(ui, t, text), quiet)), detail].into_iter().flatten() {
            right -= galley.size().x;
            ui.painter().galley(pos2(right, rect.center().y - galley.size().y / 2.0), galley, color);
            right -= t.space_m;
        }
        let name = cut(ui, self.name, Role::Name.weight(500.0), (right - left).max(0.0));
        ui.painter().galley(pos2(left, rect.center().y - name.size().y / 2.0), name, if off { t.text_off } else { t.text });
        response
    }
}

/// Something to choose from a list: what it is, what it does, and the key that does the same.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChoiceRow<'a> {
    pub tile: Tile<'a>,
    pub name: &'a str,
    /// The name a screen reader hears, when it says more, such as the key. It has to contain `name`.
    pub say: Option<&'a str>,
    pub hint: &'a str,
    /// What sort of thing it is, in a list that mixes several. Before the key.
    pub sort: Option<&'a str>,
    pub key: Option<&'a str>,
    /// The keyboard is on it.
    pub lit: bool,
    /// Why it can't be chosen now. It takes the place of the hint.
    pub why_not: Option<&'a str>,
}

impl ChoiceRow<'_> {
    pub fn show(self, ui: &mut Ui, t: &Tokens) -> Response {
        super::switched(ui, self.why_not, |ui| self.paint(ui, t))
    }

    fn paint(self, ui: &mut Ui, t: &Tokens) -> Response {
        let (rect, response) = ground(ui, t.bar_height, self.lit, t);
        let hint = self.why_not.unwrap_or(self.hint);
        response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), self.lit, self.say.unwrap_or(self.name)));
        if !hint.is_empty() {
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(hint));
        }
        let mut whole = true;
        if ui.is_rect_visible(rect) {
            let [strong, quiet] = inks(ui, &response, self.why_not.is_some(), t);
            let picture = Rect::from_center_size(rect.left_center() + vec2(TILE_INSET + t.control_height / 2.0, 0.0), Vec2::splat(t.control_height));
            self.tile.paint(ui, picture, self.why_not.is_some(), t);
            let beside = [self.key.map(|key| keys(ui, t, key)), self.sort.map(|sort| line(ui, sort, Role::Hint.weight(400.0)))];
            let wide: f32 = beside.iter().flatten().map(|galley| galley.size().x + t.space_m).sum();
            let mut right = rect.right() - t.space_m;
            whole = two_lines(ui, picture.right() + t.space_m, right - wide, rect.center().y, [(self.name, strong), (hint, quiet)]);
            for galley in beside.into_iter().flatten() {
                right -= galley.size().x;
                ui.painter().galley(pos2(right, rect.center().y - galley.size().y / 2.0), galley, quiet);
                right -= t.space_m;
            }
        }
        if whole { response } else { in_full(response, self.name, hint, t) }
    }
}

/// A way to begin: a large button that says what it does and, under that, what to know first. An arrow at
/// its right end says that it leads somewhere.
#[derive(Clone, Copy, Debug, Default)]
pub struct StartRow<'a> {
    pub tile: Tile<'a>,
    pub name: &'a str,
    pub hint: &'a str,
}

impl StartRow<'_> {
    /// `width` wide.
    pub fn show(self, ui: &mut Ui, t: &Tokens, width: f32) -> Response {
        let (rect, response) = ui.allocate_exact_size(vec2(width, t.object_row_low), Sense::click());
        response.widget_info(|| info(WidgetType::Button, ui.is_enabled(), self.name, None));
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(self.hint));
        if ui.is_rect_visible(rect) {
            // It stands on the canvas, which has a control's colour in the light theme: a panel's fill then.
            let ground = super::fill(ui, &response, t.panel_fill, t.control_fill_hover, t.control_fill_pressed);
            ui.painter().rect_filled(rect, t.control_radius, ground);
            super::outline(ui, rect, t.button_stroke, t);
            let [strong, quiet] = inks(ui, &response, false, t);
            let side = t.control_height;
            let picture = Rect::from_center_size(rect.left_center() + vec2((rect.height() - side) / 2.0 + side / 2.0, 0.0), Vec2::splat(side));
            self.tile.paint(ui, picture, false, t);
            let arrow = Rect::from_center_size(pos2(rect.right() - t.space_m - t.icon_size / 2.0, rect.center().y), Vec2::splat(t.icon_size));
            Icon::Right.paint(ui.ctx(), ui.painter(), arrow, quiet, t);
            two_lines(ui, picture.right() + t.space_m, arrow.left() - t.space_xs, rect.center().y, [(self.name, strong), (self.hint, quiet)]);
            ring(ui, &response, rect, f32::from(t.control_radius), t);
        }
        response
    }
}

/// From a row's edge to its tile.
pub(crate) const TILE_INSET: f32 = 6.0;

/// The colours of a row's name and of its quieter words.
fn inks(ui: &Ui, response: &Response, off: bool, t: &Tokens) -> [Color32; 2] {
    if off {
        // Why it can't be used now has to be readable.
        return [t.text_off, t.text_muted];
    }
    [t.text, if state(ui, response) == State::Pressed { t.text } else { t.text_muted }]
}

/// Something that was made or can be used, with two facts about it at the right (its price and its
/// time).
#[derive(Clone, Copy, Debug, Default)]
pub struct ObjectRow<'a> {
    pub picture: Tile<'a>,
    pub name: &'a str,
    pub hint: &'a str,
    pub right: [&'a str; 2],
    /// Shorter words to draw for the name and the hint, where the place around it says the rest. A screen reader
    /// and the hover have them in full.
    pub short: Option<[&'a str; 2]>,
    /// It is the one in use, and what to call that ("In use"): an outline, and a check with the word.
    pub chosen: Option<&'a str>,
    /// The keyboard is on it.
    pub lit: bool,
    /// Why it can't be chosen now. It takes the place of the hint.
    pub why_not: Option<&'a str>,
    /// A lower row with a smaller picture, for a long list to choose from.
    pub low: bool,
}

impl ObjectRow<'_> {
    pub fn show(self, ui: &mut Ui, t: &Tokens) -> Response {
        super::switched(ui, self.why_not, |ui| self.paint(ui, t))
    }

    fn paint(self, ui: &mut Ui, t: &Tokens) -> Response {
        let (height, side) = if self.low { (t.object_row_low, t.control_height) } else { (t.object_row_height, t.object_picture) };
        let (rect, response) = ground(ui, height, self.lit, t);
        let off = self.why_not.is_some();
        let hint = self.why_not.unwrap_or(self.hint);
        response.widget_info(|| {
            let mut info = WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), self.lit || self.chosen.is_some(), self.name);
            let facts: Vec<&str> = self.chosen.into_iter().chain([hint]).chain(self.right).filter(|fact| !fact.is_empty()).collect();
            info.current_text_value = Some(facts.join(", "));
            info
        });
        let mut whole = true;
        if ui.is_rect_visible(rect) {
            let [strong, quiet] = inks(ui, &response, off, t);
            if self.chosen.is_some() {
                ui.painter().rect_stroke(rect, t.control_radius, Stroke::new(t.stroke_medium, t.accent), StrokeKind::Inside);
            }
            let picture = Rect::from_center_size(rect.left_center() + vec2(t.space_s + side / 2.0, 0.0), Vec2::splat(side));
            self.picture.paint(ui, picture, off, t);
            let [first, second] = self.right;
            let facts = [line(ui, first, Role::Name.weight(500.0)), line(ui, second, Role::Hint.weight(400.0))];
            let widest = facts.iter().map(|fact| fact.size().x).fold(0.0, f32::max);
            let mut right = rect.right() - t.space_m;
            let [name_line, hint_line] = [Role::Name.line_height(), Role::Hint.line_height()];
            let top = rect.center().y - (name_line + hint_line) / 2.0;
            for (fact, (y, ink)) in facts.into_iter().zip([(top, strong), (top + name_line, quiet)]) {
                ui.painter().galley(pos2(right - fact.size().x, y), fact, ink);
            }
            if widest > 0.0 {
                right -= widest + t.space_m;
            }
            let left = picture.right() + t.space_m;
            let [name, brief] = self.short.unwrap_or([self.name, hint]);
            let brief = if off { hint } else { brief };
            let mut first = "";
            if let Some(word) = self.chosen {
                let words = line(ui, word, Role::Label.weight(500.0));
                let wide = t.icon_small_size + t.space_xs + words.size().x;
                if right - left - wide >= t.control_height * 4.0 {
                    let at = right - wide;
                    let sign = Rect::from_center_size(pos2(at + t.icon_small_size / 2.0, rect.center().y), Vec2::splat(t.icon_small_size));
                    Icon::Check.paint(ui.ctx(), ui.painter(), sign, t.text, t);
                    ui.painter().galley(pos2(sign.right() + t.space_xs, rect.center().y - words.size().y / 2.0), words, t.text);
                    right = at - t.space_m;
                } else {
                    // No room beside the name: said first in the line under it.
                    first = word;
                }
            }
            let taken = if first.is_empty() { 0.0 } else { super::width_of(ui, &format!("{first}. "), Role::Hint.weight(400.0)) };
            let said = phrases(ui, brief, right - left - taken);
            whole = said == hint && name == self.name;
            let below = [first, said].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(". ");
            whole &= two_lines(ui, left, right, rect.center().y, [(name, strong), (&below, quiet)]);
        }
        if whole { response } else { in_full(response, self.name, hint, t) }
    }
}

/// The most of `text` that fits into `room` and still reads as a phrase: whole sentences, or else the
/// first one up to where it goes on. Text without such a place stays whole, to be cut.
fn phrases<'a>(ui: &Ui, text: &'a str, room: f32) -> &'a str {
    const GOES_ON: [&str; 9] = [". ", "; ", ", ", " (", " from ", " with ", " for ", " at ", " in "];
    /// Shorter than this it would say next to nothing.
    const LEAST: usize = 12;
    let fits = |text: &str| super::width_of(ui, text, Role::Hint.weight(400.0)) <= room;
    let mut out = text;
    while !fits(out) {
        let ends = GOES_ON.iter().filter_map(|sign| out.rfind(sign)).max();
        let Some(shorter) = ends.and_then(|end| out.get(..end)).filter(|shorter| shorter.len() >= LEAST) else {
            return text.split_once(". ").map_or(text, |(first, _)| first);
        };
        out = shorter;
    }
    // Not from the middle of something in brackets.
    if out.matches('(').count() > out.matches(')').count() { out.rsplit_once(" (").map_or(out, |(before, _)| before) } else { out }
}

/// A name with a quieter line under it, centred on `middle` and cut at `right`. Without a second line
/// the name stands alone in the middle. Returns whether both have room for all they say.
pub(super) fn two_lines(ui: &Ui, left: f32, right: f32, middle: f32, text: [(&str, Color32); 2]) -> bool {
    let [(name, ink), (hint, quiet)] = text;
    let room = (right - left).max(0.0);
    let below = if hint.is_empty() { 0.0 } else { Role::Hint.line_height() };
    let top = middle - (Role::Name.line_height() + below) / 2.0;
    let name = cut(ui, name, Role::Name.weight(500.0), room);
    let name_cut = name.elided;
    ui.painter().galley(pos2(left, top), name, ink);
    let hint = cut(ui, hint, Role::Hint.weight(400.0), room);
    let whole = !hint.elided && !name_cut;
    ui.painter().galley(pos2(left, top + Role::Name.line_height()), hint, quiet);
    whole
}

/// What a row had to cut short, said in full on hover.
pub(super) fn in_full(response: Response, name: &str, hint: &str, t: &Tokens) -> Response {
    response.on_hover_ui(|ui| {
        ui.label(Role::Name.text(name, t.text));
        if !hint.is_empty() {
            ui.label(Role::Hint.text(hint, t.text_muted));
        }
    })
}

/// The name of a thing in a row, which goes to it when clicked: cut where the row ends, underlined under
/// the pointer.
pub fn name_link(ui: &mut Ui, t: &Tokens, name: &str) -> Response {
    let words = cut(ui, name, Role::Name.weight(500.0), ui.available_width());
    let (rect, response) = ui.allocate_exact_size(vec2(words.size().x, t.min_target), Sense::click());
    response.widget_info(|| info(WidgetType::Button, true, name, None));
    if ui.is_rect_visible(rect) {
        let at = egui::Align2::LEFT_CENTER.align_size_within_rect(words.size(), rect);
        if state(ui, &response) != State::Rest {
            ui.painter().hline(at.x_range(), at.bottom(), Stroke::new(t.stroke_hairline, t.text_muted));
        }
        ui.painter().galley(at.min, words, t.text);
        ring(ui, &response, at, f32::from(t.control_radius), t);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// How tall a [`section_head`] is.
pub fn section_height(t: &Tokens) -> f32 {
    t.space_m + Role::Caps.line_height() + t.space_xs
}

/// The [`section_head`] a panel starts with, without the room that sets one off from what is above it.
pub fn first_head(ui: &mut Ui, t: &Tokens, title: &str) -> Response {
    head(ui, t, title, "", section_height(t) - t.space_m)
}

/// The head of a part of a list, and a quiet word at its right end. A screen reader hears `title` as
/// it is written; it is drawn in capitals.
pub fn section_head(ui: &mut Ui, t: &Tokens, title: &str, aside: &str) -> Response {
    head(ui, t, title, aside, section_height(t))
}

fn head(ui: &mut Ui, t: &Tokens, title: &str, aside: &str, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    response.widget_info(|| info(WidgetType::Label, true, title, None));
    if !aside.is_empty() {
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(aside));
    }
    if ui.is_rect_visible(rect) {
        let bottom = rect.bottom() - t.space_xs;
        let aside = line(ui, aside, Role::Hint.weight(400.0));
        let right = rect.right() - aside.size().x;
        ui.painter().galley(pos2(right, bottom - aside.size().y), aside, t.text_muted);
        let words = cut(ui, &title.to_uppercase(), Role::Caps.weight(500.0), (right - t.space_s - rect.left()).max(0.0));
        ui.painter().galley(pos2(rect.left(), bottom - words.size().y), words, t.text_muted);
    }
    response
}
