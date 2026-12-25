//! Things listed with what can be done to each: a row isn't one button here, it has its own.
use egui::{Layout, Rect, Response, Sense, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType, pos2, vec2};

use super::rows::{Tile, in_full, tile, two_lines};
use crate::icons::Icon;
use crate::theme::{State, Tokens};
use crate::type_roles::Role;

/// A thing and what `add` says and offers about it, beside its picture. `column` stays free at the
/// right. Its first line is as tall as a target, the ones below follow close; end with
/// [`entry_buttons`]. Returns the picture, to say what it shows if the words don't.
pub fn entry(ui: &mut Ui, t: &Tokens, picture: Tile<'_>, column: f32, add: impl FnOnce(&mut Ui)) -> Response {
    let shown = ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = t.space_m;
        let shown = tile(ui, t, picture, t.object_picture);
        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - column).max(t.control_height));
            ui.spacing_mut().item_spacing = Vec2::new(t.space_s, 0.0);
            // A target of its own height for the title.
            ui.spacing_mut().interact_size.y = t.min_target;
            add(ui);
        });
        shown
    });
    ui.add_space(t.space_xs);
    shown.inner
}

/// The buttons under the words of an [`entry`], of [`super::Size::Card`].
pub fn entry_buttons(ui: &mut Ui, t: &Tokens, add: impl FnOnce(&mut Ui)) {
    ui.add_space(t.space_s);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(t.space_s);
        ui.spacing_mut().interact_size.y = t.card_row_height;
        add(ui);
    });
}

/// A thing in one row with what can be done to it at the right end.
#[derive(Clone, Copy, Debug, Default)]
pub struct Entry<'a> {
    pub picture: Option<Tile<'a>>,
    pub name: &'a str,
    /// The name a screen reader hears, when it says more.
    pub say: Option<&'a str>,
    /// A quieter line under the name.
    pub hint: &'a str,
    /// The hint is said over as many lines as it takes, below the buttons too.
    pub whole: bool,
}

impl Entry<'_> {
    /// `add` puts the buttons in, the one at the far right first. What the words have no room for is
    /// said on hover.
    pub fn show(self, ui: &mut Ui, t: &Tokens, add: impl FnOnce(&mut Ui)) -> Response {
        let width = ui.available_width().max(t.control_height);
        let lead = if self.picture.is_some() { t.control_height + t.space_m } else { 0.0 };
        let below =
            (self.whole && !self.hint.is_empty()).then(|| super::wrapped(ui, self.hint, Role::Hint.weight(400.0), (width - lead).max(t.control_height)));
        let height = below.as_ref().map_or(t.bar_height, |below| t.control_height + below.size().y + t.space_s);
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        // Where the name, the picture and the buttons stand.
        let first = if below.is_some() { rect.with_max_y(rect.top() + t.control_height) } else { rect };
        let said = |name: &str| WidgetInfo::labeled(WidgetType::Label, true, name);
        response.widget_info(|| said(self.say.unwrap_or(self.name)));
        if !self.hint.is_empty() {
            // Read out after the name, as two labels would be.
            ui.interact(rect, response.id.with("hint"), Sense::hover()).widget_info(|| said(self.hint));
        }
        let layout = Layout::right_to_left(egui::Align::Center);
        let mut beside = ui.new_child(UiBuilder::new().max_rect(first).layout(layout));
        beside.spacing_mut().item_spacing.x = t.space_s;
        beside.spacing_mut().interact_size.y = t.card_row_height;
        add(&mut beside);
        let taken = beside.min_rect();
        let right = if taken.width() > 0.0 { taken.left() - t.space_m } else { rect.right() };
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let left = rect.left() + lead;
        if let Some(picture) = self.picture {
            let side = Vec2::splat(t.control_height);
            picture.paint(ui, Rect::from_center_size(first.left_center() + vec2(side.x / 2.0, 0.0), side), false, t);
        }
        if let Some(below) = below {
            let middle = first.center().y;
            if !two_lines(ui, left, right, middle, [(self.name, t.text), ("", t.text_muted)]) {
                let words = Rect::from_x_y_ranges(left..=right.max(left), first.y_range());
                in_full(ui.interact(words, response.id.with("whole"), Sense::hover()), self.name, "", t);
            }
            ui.painter().galley(pos2(left, rect.top() + t.control_height), below, t.text_muted);
            return response;
        }
        let words = [(self.name, t.text), (self.hint, t.text_muted)];
        if two_lines(ui, left, right, rect.center().y, words) {
            return response;
        }
        let words = Rect::from_x_y_ranges(left..=right.max(left), rect.y_range());
        in_full(ui.interact(words, response.id.with("whole"), Sense::hover()), self.name, self.hint, t);
        response
    }
}

/// A thing in a list with a control among its words, such as a [`super::pick`], and what can be done
/// with it at the right end, `column` wide (0 for nothing): its picture, what the picture is called, then the words.
pub fn entry_row(ui: &mut Ui, t: &Tokens, picture: (Tile<'_>, &str), column: f32, words: impl FnOnce(&mut Ui), buttons: impl FnOnce(&mut Ui)) {
    let (picture, name) = picture;
    let size = vec2(ui.available_width(), t.object_picture + t.space_s);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = t.space_m;
        tile(ui, t, picture, t.object_picture).widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, name));
        let room = (ui.available_width() - if column > 0.0 { column + t.space_m } else { 0.0 }).max(t.control_height);
        // A line as tall as a target and a quieter one, in the middle of the row.
        let height = t.min_target + Role::Hint.line_height();
        ui.allocate_ui_with_layout(vec2(room, height), Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(vec2(room, height));
            ui.spacing_mut().item_spacing = vec2(t.space_s, 0.0);
            ui.spacing_mut().interact_size.y = t.min_target;
            words(ui);
        });
        // Nothing there would still take the space before it, and make the list wider than its panel.
        if column > 0.0 {
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t.space_s;
                ui.spacing_mut().interact_size.y = t.card_row_height;
                buttons(ui);
            });
        }
    });
}

/// A sentence that explains what is above or below it.
pub fn note(ui: &mut Ui, t: &Tokens, text: &str) -> Response {
    ui.add(egui::Label::new(Role::Hint.text(text, t.text_muted)).wrap())
}

/// The state of a thing, after its sign: a colour is never the only cue.
pub fn standing(ui: &mut Ui, t: &Tokens, icon: Icon, color: egui::Color32, text: &str) -> Response {
    let layout = Layout::left_to_right(egui::Align::Min);
    let shown = ui.allocate_ui_with_layout(vec2(ui.available_width(), 0.0), layout, |ui| {
        ui.spacing_mut().item_spacing.x = t.space_xs;
        super::mark(ui, t, icon, color, Role::Hint.line_height());
        // The colour is the sign's; what went wrong is not to be overlooked.
        let words = if color == t.danger { t.text } else { t.text_muted };
        ui.add(egui::Label::new(Role::Hint.text(text, words)).wrap())
    });
    shown.inner
}

/// More about something, folded away under `name` until it is asked for.
pub fn fold(ui: &mut Ui, t: &Tokens, salt: impl egui::AsIdSalt, name: &str, add: impl FnOnce(&mut Ui)) -> Response {
    let id = ui.make_persistent_id(salt);
    let mut open = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
    let words = super::cut(ui, name, Role::Label.weight(500.0), (ui.available_width() - t.icon_small_size - t.space_xs).max(0.0));
    let size = vec2(t.icon_small_size + t.space_xs + words.size().x, t.min_target);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let response = ui.interact(rect, id.with("head"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        open = !open;
        ui.data_mut(|data| data.insert_temp(id, open));
    }
    response.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, ui.is_enabled(), name));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_expanded(open));
    if ui.is_rect_visible(rect) {
        let ink = if super::state(ui, &response) == State::Rest { t.text_muted } else { t.text };
        let arrow = Rect::from_center_size(pos2(rect.left() + t.icon_small_size / 2.0, rect.center().y), Vec2::splat(t.icon_small_size));
        let icon = if open { Icon::Down } else { Icon::Right };
        icon.paint(ui.ctx(), ui.painter(), arrow, ink, t);
        ui.painter().galley(pos2(arrow.right() + t.space_xs, rect.center().y - words.size().y / 2.0), words, ink);
        super::ring(ui, &response, rect, f32::from(t.control_radius), t);
    }
    if open {
        add(ui);
    }
    response
}
