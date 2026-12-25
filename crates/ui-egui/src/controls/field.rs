//! What takes a value: a field in a panel or dialog, and a card's setting in one row.
use std::ops::RangeInclusive;

use egui::{Color32, Key, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2};

use super::{fill, info, line, outline, paint_switch, ring, state, switched};
use crate::icons::Icon;
use crate::stock::{StockChoice as _, StockUi as _};
use crate::theme::{State, Tokens};
use crate::type_roles::Role;

/// A field with its label above it. Start from `Field { label: "Project name", ..Default::default() }`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Field<'a> {
    pub label: &'a str,
    /// Something to know first, on a quiet line below.
    pub hint: Option<&'a str>,
    /// What is wrong and what to do about it, in one sentence; it takes the hint's place.
    pub error: Option<&'a str>,
    /// What the value is counted in, at the right inside the field ("USD").
    pub unit: Option<&'a str>,
    /// What an empty field stands for ("No cap").
    pub empty: Option<&'a str>,
    /// The most characters it takes.
    pub limit: Option<usize>,
    /// Whoever sees it could use it: it is shown as dots.
    pub secret: bool,
    /// Its own id, for a field whose focus is asked for by name.
    pub id: Option<egui::Id>,
}

impl Field<'_> {
    /// A line of text.
    pub fn text(self, ui: &mut Ui, t: &Tokens, value: &mut String) -> Response {
        self.labelled(ui, t, |ui| {
            let id = self.id.unwrap_or_else(|| ui.make_persistent_id(("field", self.label)));
            // "No cap USD" would say nothing: the unit belongs to a number.
            let unit = self.unit.filter(|_| self.empty.is_none() || !value.is_empty() || ui.memory(|memory| memory.has_focus(id)));
            let mut edit = egui::TextEdit::singleline(value).id(id).password(self.secret).desired_width(f32::INFINITY);
            if let Some(empty) = self.empty {
                edit = edit.hint_text(empty);
            }
            if let Some(unit) = unit {
                edit = edit.suffix(Role::Hint.text(unit, t.text_muted));
            }
            if let Some(limit) = self.limit {
                edit = edit.char_limit(limit);
            }
            ui.add_field(edit)
        })
    }

    /// One of several: `shown` is the one in use, and `choices` adds the rows of its menu.
    pub fn choice(self, ui: &mut Ui, t: &Tokens, shown: &str, choices: impl FnOnce(&mut Ui)) -> Response {
        self.labelled(ui, t, |ui| {
            let width = ui.available_width();
            let response = egui::ComboBox::from_id_salt(("field", self.label))
                .width(width)
                .selected_text(Role::Name.text(shown, t.text))
                .show_choice(ui, choices)
                .response;
            response.widget_info(|| info(WidgetType::ComboBox, ui.is_enabled(), self.label, Some(shown)));
            response
        })
    }

    fn labelled(self, ui: &mut Ui, t: &Tokens, add: impl FnOnce(&mut Ui) -> Response) -> Response {
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, t.space_xs);
        let response = ui
            .vertical(|ui| {
                // Whatever the controls around it are: a field is one height everywhere.
                ui.spacing_mut().interact_size.y = t.control_height;
                let label = ui.label(Role::Label.text(self.label, t.text_muted));
                let response = add(ui).labelled_by(label.id);
                if let Some(error) = self.error {
                    // The outline of a field in use says where the keyboard is, which matters more.
                    if !response.has_focus() {
                        ui.painter().rect_stroke(response.rect, t.control_radius, Stroke::new(t.stroke_medium, t.danger), StrokeKind::Inside);
                    }
                    let said = ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = t.space_xs;
                        super::mark(ui, t, Icon::Error, t.danger, Role::Hint.line_height());
                        ui.add(egui::Label::new(Role::Hint.text(error, t.text)).wrap()).id
                    });
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_invalid(egui::accesskit::Invalid::True);
                        node.push_described_by(said.inner.accesskit_id());
                    });
                } else if let Some(hint) = self.hint {
                    let said = ui.add(egui::Label::new(Role::Hint.text(hint, t.text_muted)).wrap()).id;
                    ui.ctx().accesskit_node_builder(response.id, |node| node.push_described_by(said.accesskit_id()));
                }
                response
            })
            .inner;
        ui.spacing_mut().item_spacing.y = gap;
        // The parts sit close together; what follows keeps the caller's own distance.
        ui.add_space((gap - t.space_xs).max(0.0));
        response
    }
}

/// A line to search a list with, `width` wide: no label of its own, but its sign and `hint`, what an
/// empty one stands for. It takes at most `limit` characters.
pub fn search_field(ui: &mut Ui, t: &Tokens, text: &mut String, hint: &str, limit: usize, width: f32) -> Response {
    let sign = Icon::Search.image(ui.ctx(), t.icon_size, t).tint(t.text_muted);
    let edit = egui::TextEdit::singleline(text).prefix(sign).hint_text(hint).char_limit(limit).desired_width(width.max(0.0));
    ui.add_field(edit)
}

/// What a [`setting_row`] holds.
#[derive(Debug)]
pub enum Setting<'a> {
    /// A number in `range`, in steps of `step` (0 for none).
    Slider {
        value: &'a mut f64,
        range: RangeInclusive<f64>,
        step: f64,
    },
    /// One of several, `shown` the one in use: the caller opens the menu when the row is clicked.
    Choice {
        shown: &'a str,
    },
    Switch(&'a mut bool),
    /// Something edited elsewhere, once the row is clicked.
    Text(&'a str),
    /// The same while it has no value, and what that means ("Not set").
    Unset(&'a str),
}

/// A setting in one row: its name at the left, its value at the right. A slider's row fills up to its
/// value: drag it, use the arrow keys, or type after a double-click or Enter. A reason in `why_not`
/// switches the row off and is said on hover.
pub fn setting_row(ui: &mut Ui, t: &Tokens, label: &str, setting: Setting<'_>, why_not: Option<&str>) -> Response {
    let off = why_not.is_some();
    switched(ui, why_not, |ui| match setting {
        Setting::Slider { value, range, step } => slider(ui, t, label, value, Scale::new(range, step), off, true).0,
        Setting::Choice { shown } => {
            let (rect, response) = row(ui, Sense::click(), off, t);
            response.widget_info(|| info(WidgetType::ComboBox, ui.is_enabled(), label, Some(shown)));
            let side = Vec2::splat(t.icon_small_size);
            let arrow = Rect::from_center_size(pos2(rect.right() - INSET - side.x / 2.0, rect.center().y), side);
            Icon::Down.paint(ui.ctx(), ui.painter(), arrow, if off { t.text_off } else { t.text_muted }, t);
            words(ui, t, rect, label, shown, arrow.left() - t.space_xs, off, &response);
            response
        }
        Setting::Switch(on) => {
            let (rect, mut response) = row(ui, Sense::click(), off, t);
            if response.clicked() {
                *on = !*on;
                response.mark_changed();
            }
            response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *on, label));
            let track = vec2(t.switch_width, t.switch_height) * SMALL_SWITCH;
            let track = Rect::from_center_size(pos2(rect.right() - INSET - track.x / 2.0, rect.center().y), track);
            paint_switch(ui, &response, track, *on, off, t);
            words(ui, t, rect, label, "", track.left() - t.space_s, off, &response);
            response
        }
        Setting::Text(text) => {
            let (rect, response) = row(ui, Sense::click(), off, t);
            response.widget_info(|| info(WidgetType::Button, ui.is_enabled(), label, Some(text)));
            words(ui, t, rect, label, text, rect.right() - INSET, off, &response);
            response
        }
        Setting::Unset(means) => {
            let (rect, response) = row(ui, Sense::click(), off, t);
            response.widget_info(|| info(WidgetType::Button, ui.is_enabled(), label, Some(means)));
            let shown = line(ui, means, Role::Label.weight(400.0));
            let at = pos2(rect.right() - INSET - shown.size().x, rect.center().y - shown.size().y / 2.0);
            words(ui, t, rect, label, "", at.x, off, &response);
            ui.painter().galley(at, shown, if off { t.text_off } else { t.text_muted });
            response
        }
    })
}

/// A slider's row whose number is typed elsewhere: whether typing was asked for, by a double-click or
/// Enter, comes with the response. For a caller that keeps what is typed and says what is wrong with it.
pub fn slider_row(ui: &mut Ui, t: &Tokens, label: &str, value: &mut f64, range: RangeInclusive<f64>, step: f64, why_not: Option<&str>) -> (Response, bool) {
    let mut asked = false;
    let response = switched(ui, why_not, |ui| {
        let (response, typing) = slider(ui, t, label, value, Scale::new(range, step), why_not.is_some(), false);
        asked = typing;
        response
    });
    (response, asked)
}

/// A row that is being typed in: the label at its left and `edit`, a line of text, in the rest of it.
/// `wide` for words rather than a number.
pub(crate) fn typed_row(ui: &mut Ui, t: &Tokens, label: &str, wide: bool, edit: egui::TextEdit<'_>) -> Response {
    let (rect, response) = row(ui, Sense::hover(), false, t);
    let right = rect.right() - INSET;
    let field = if wide { ((rect.width() - INSET) * 0.6).max(TYPED) } else { TYPED * 1.5 };
    words(ui, t, rect, label, "", right - field, false, &response);
    let place = Rect::from_min_max(pos2(right - field, rect.top() + t.inset), pos2(rect.right() - t.inset, rect.bottom() - t.inset));
    let edit = edit.margin(vec2(t.space_s, t.space_xs / 2.0)).desired_width(f32::INFINITY);
    let edit = if wide { edit } else { edit.horizontal_align(egui::Align::RIGHT) };
    ui.field(|ui| ui.put(place, edit))
}

/// From a row's edges to its words.
pub(super) const INSET: f32 = 10.0;
/// A switch in a row is a little smaller than one on its own.
const SMALL_SWITCH: f32 = 0.8;

/// The ground of a setting, full width.
fn row(ui: &mut Ui, sense: Sense, off: bool, t: &Tokens) -> (Rect, Response) {
    let width = ui.available_width().max(t.min_target);
    let (rect, response) = ui.allocate_exact_size(vec2(width, t.card_row_height), sense);
    if off {
        outline(ui, rect, t.hairline, t);
    } else {
        ui.painter().rect_filled(rect, t.control_radius, fill(ui, &response, t.control_fill, t.control_fill_hover, t.control_fill_pressed));
        if t.control_fill == Color32::TRANSPARENT {
            // On a bypassed card nothing has a ground.
            outline(ui, rect, t.hairline, t);
        }
    }
    ring(ui, &response, rect, f32::from(t.control_radius), t);
    (rect, response)
}

/// A setting's name, and its value ending at `right`; the longer of the two is cut. Returns where each
/// was painted.
#[allow(clippy::too_many_arguments)]
fn words(ui: &Ui, t: &Tokens, rect: Rect, label: &str, value: &str, right: f32, off: bool, response: &Response) -> [Rect; 2] {
    let left = rect.left() + INSET;
    let room = (right - left).max(0.0);
    let name = line(ui, label, Role::Label.weight(500.0));
    // The value gives way last, and keeps at least half of the row.
    let shown = super::cut(ui, value, Role::Name.weight(500.0), (room - name.size().x - t.space_s).max(room / 2.0));
    let name = super::cut(ui, label, Role::Label.weight(500.0), (room - shown.size().x - t.space_s).max(0.0));
    let quiet = match state(ui, response) {
        _ if off => t.text_off,
        State::Pressed => t.text,
        _ => t.text_muted,
    };
    let middle = rect.center().y;
    let places = [
        Rect::from_min_size(pos2(left, middle - name.size().y / 2.0), name.size()),
        Rect::from_min_size(pos2(right - shown.size().x, middle - shown.size().y / 2.0), shown.size()),
    ];
    let [name_at, shown_at] = places;
    ui.painter().galley(name_at.min, name, quiet);
    ui.painter().galley(shown_at.min, shown, if off { t.text_off } else { t.text });
    places
}

/// The numbers a slider goes through. Whatever it is made with, `start <= end` and all are finite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scale {
    pub(super) start: f64,
    pub(super) end: f64,
    step: f64,
}

impl Scale {
    pub(super) fn new(range: RangeInclusive<f64>, step: f64) -> Self {
        let finite = |value: f64| if value.is_finite() { value } else { 0.0 };
        let (start, end) = (finite(*range.start()), finite(*range.end()));
        Self { start: start.min(end), end: start.max(end), step: finite(step).abs() }
    }

    fn span(self) -> f64 {
        // Two huge ends of opposite sign overflow.
        (self.end - self.start).min(f64::MAX)
    }

    /// `value` on the nearest step within the range.
    fn fit(self, value: f64) -> f64 {
        let value = if value.is_nan() { self.start } else { value.clamp(self.start, self.end) };
        let steps = ((value - self.start) / self.step).round();
        if self.step > 0.0 && steps.is_finite() { (self.start + steps * self.step).clamp(self.start, self.end) } else { value }
    }

    /// How far along the range `value` is, 0 to 1.
    pub(super) fn part(self, value: f64) -> f32 {
        if self.span() > 0.0 { ((self.fit(value) - self.start) / self.span()).clamp(0.0, 1.0) as f32 } else { 0.0 }
    }

    pub(super) fn at(self, part: f32) -> f64 {
        self.fit(self.start + f64::from(part.clamp(0.0, 1.0)) * self.span())
    }

    /// What one arrow key moves.
    pub(super) fn stride(self) -> f64 {
        if self.step > 0.0 { self.step } else { self.span() / 100.0 }
    }

    /// The digits after the point that tell one step from the next.
    fn digits(self) -> usize {
        let stride = self.stride();
        if stride > 0.0 { (-stride.log10() - 1e-9).ceil().clamp(0.0, 6.0) as usize } else { 0 }
    }

    fn write(self, value: f64) -> String {
        let text = format!("{value:.*}", self.digits());
        // A number between two steps, from a file or a wider range, isn't passed off as one of them.
        let on_step = text.parse::<f64>().is_ok_and(|said| (said - value).abs() <= self.stride() * 1e-3);
        // Where there are a thousand steps or more, one of them is nothing to anyone.
        let fine = self.span() >= self.stride() * 1e3;
        if on_step || fine || !value.is_finite() || value.abs() >= 1e9 {
            return text;
        }
        format!("{value:.*}", self.digits() + 2).trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// `types`: the number is typed here. Otherwise the second of what it returns says when to type it.
#[allow(clippy::too_many_arguments)]
fn slider(ui: &mut Ui, t: &Tokens, label: &str, value: &mut f64, scale: Scale, off: bool, types: bool) -> (Response, bool) {
    let before = *value;
    let (rect, mut response) = row(ui, Sense::click_and_drag(), off, t);
    let typing = response.id.with("typing");
    let mut typed: Option<String> = ui.data(|data| data.get_temp(typing)).filter(|_| types);
    let mut asked = false;
    if typed.is_none() && !off {
        if response.dragged()
            && let Some(at) = response.interact_pointer_pos()
        {
            *value = scale.at((at.x - rect.left()) / rect.width().max(1.0));
        }
        *value = steps(ui, &response, *value, scale);
        // Enter on the focused row clicks it, as it does a button.
        if response.double_clicked() || (response.has_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
            asked = true;
            typed = types.then(|| scale.write(*value));
        }
    }
    // The part up to the value, and the line it ends in.
    let along = rect.left() + rect.width() * scale.part(*value);
    if !off && t.control_fill != Color32::TRANSPARENT {
        let done = Rect::from_min_max(rect.min, pos2(along, rect.bottom()));
        ui.painter().with_clip_rect(done.intersect(ui.clip_rect())).rect_filled(rect, t.control_radius, t.control_fill_hover);
    }
    let shown = scale.write(*value);
    let right = rect.right() - INSET;
    if let Some(mut text) = typed {
        words(ui, t, rect, label, "", right - TYPED, off, &response);
        let place = Rect::from_min_max(pos2(right - TYPED, rect.top() + t.inset), pos2(rect.right() - t.inset, rect.bottom() - t.inset));
        let id = typing.with("field");
        let new = ui.data(|data| data.get_temp::<String>(typing)).is_none();
        let edit = egui::TextEdit::singleline(&mut text).id(id).char_limit(32).horizontal_align(egui::Align::RIGHT).margin(vec2(t.space_s, t.space_xs / 2.0));
        let edit = ui.field(|ui| ui.put(place, edit));
        edit.widget_info(|| info(WidgetType::TextEdit, ui.is_enabled(), label, Some(&text)));
        if new {
            edit.request_focus();
            select_all(ui, id, &text);
        }
        if edit.lost_focus() {
            ui.data_mut(|data| data.remove::<String>(typing));
            // Escape leaves the number as it was, and so does what isn't one.
            if !ui.input(|i| i.key_pressed(Key::Escape))
                && let Ok(number) = text.trim().replace(',', ".").parse::<f64>()
                && number.is_finite()
            {
                *value = scale.fit(number);
            }
            response.request_focus();
        } else {
            ui.data_mut(|data| data.insert_temp(typing, text));
        }
    } else {
        let places = words(ui, t, rect, label, &shown, right, off, &response);
        marker(ui, rect, along, places, if off { t.text_off } else { t.text }, t);
    }
    if *value != before {
        response.mark_changed();
    }
    let now = *value;
    response.widget_info(|| {
        let mut info = WidgetInfo::slider(ui.is_enabled(), now, label);
        info.current_text_value = Some(shown.clone());
        info
    });
    ui.ctx().accesskit_node_builder(response.id, |node| {
        use egui::accesskit::Action;
        node.set_min_numeric_value(scale.start);
        node.set_max_numeric_value(scale.end);
        node.set_numeric_value_step(scale.stride());
        if !off {
            node.add_action(Action::SetValue);
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
        }
    });
    (response, asked)
}

/// How wide the field is that a number is typed in.
const TYPED: f32 = 72.0;

/// `value` after this frame's arrow keys and a screen reader's requests.
pub(super) fn steps(ui: &Ui, response: &Response, value: f64, scale: Scale) -> f64 {
    use egui::accesskit::{Action, ActionData};
    let mut by = 0i32;
    if response.has_focus() {
        // Left and right are the slider's, not a way to the next control.
        let filter = egui::EventFilter { horizontal_arrows: true, ..Default::default() };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, filter));
        by = ui.input(|i| count(i.num_presses(Key::ArrowRight)) - count(i.num_presses(Key::ArrowLeft)));
    }
    ui.input(|i| {
        let asked = |action| count(i.num_accesskit_action_requests(response.id, action));
        by = by.saturating_add(asked(Action::Increment)).saturating_sub(asked(Action::Decrement));
        let set = i.accesskit_action_requests(response.id, Action::SetValue).filter_map(|request| match request.data {
            Some(ActionData::NumericValue(value)) => Some(value),
            _ => None,
        });
        match set.last() {
            Some(value) => scale.fit(value),
            None if by != 0 => scale.fit(value + f64::from(by) * scale.stride()),
            None => value,
        }
    })
}

fn count(presses: usize) -> i32 {
    i32::try_from(presses).unwrap_or(i32::MAX / 2)
}

/// Marks the whole number, so that typing replaces it.
pub(crate) fn select_all(ui: &Ui, id: egui::Id, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))));
    egui::TextEdit::store_state(ui.ctx(), id, state);
}

/// The line a slider's fill ends in. Where it meets the words only its two ends are drawn, over and under
/// them, so that nothing is struck through.
fn marker(ui: &Ui, rect: Rect, along: f32, words: [Rect; 2], color: Color32, t: &Tokens) {
    const END: f32 = 4.0;
    const UNDER: f32 = 2.0;
    const MARGIN: f32 = 6.0;
    let stroke = Stroke::new(t.stroke_strong, color);
    // Clear of the round corners.
    let along = along.clamp(rect.left() + t.space_xs, (rect.right() - t.space_xs).max(rect.left() + t.space_xs));
    let painter = ui.painter();
    if words.iter().any(|word| word.width() > 0.0 && word.expand(t.space_xs).x_range().contains(along)) {
        for start in [rect.top() + UNDER, rect.bottom() - UNDER - END] {
            painter.vline(along, start..=start + END, stroke);
        }
    } else {
        painter.vline(along, rect.top() + MARGIN..=rect.bottom() - MARGIN, stroke);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scale_keeps_to_its_range_and_steps_whatever_it_is_given() {
        let scale = Scale::new(0.0..=2.0, 0.05);
        assert_eq!(scale.fit(1.279), 1.3);
        assert_eq!(scale.write(scale.fit(1.279)), "1.30");
        assert_eq!((scale.at(0.0), scale.at(1.0), scale.at(7.0)), (0.0, 2.0, 2.0));
        assert_eq!(Scale::new(1.0..=8.0, 1.0).write(3.0), "3");
        assert_eq!(Scale::new(0.0..=1.0, 0.0).digits(), 2);
        assert_eq!((scale.write(1.3), scale.write(0.333)), ("1.30".into(), "0.333".into()), "what lies between two steps isn't rounded to one");
        assert_eq!(Scale::new(0.0..=360.0, 1.0).write(34.377468), "34.38", "nor written out to the last digit");
        assert_eq!(Scale::new(-360.0..=360.0, 0.01).write(34.377468), "34.38", "a step this small is nothing to anyone");
        for range in [f64::NAN..=1.0, 5.0..=-5.0, 0.0..=0.0, f64::NEG_INFINITY..=f64::INFINITY, f64::MIN..=f64::MAX] {
            for step in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e-300] {
                let scale = Scale::new(range.clone(), step);
                for value in [0.0, f64::NAN, f64::INFINITY, -1e308, 3.0] {
                    let fitted = scale.fit(value);
                    assert!(fitted.is_finite() && fitted >= scale.start && fitted <= scale.end, "{range:?} {step} {value}: {fitted}");
                    assert!((0.0..=1.0).contains(&scale.part(value)), "{range:?} {step} {value}");
                    assert!(scale.at(0.5).is_finite());
                    assert!(scale.write(fitted).len() < 400);
                }
            }
        }
    }
}
