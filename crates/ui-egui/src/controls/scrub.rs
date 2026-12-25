//! Where something that plays is: a thin line that fills up to a mark.
use std::ops::RangeInclusive;

use egui::{Rect, Response, Sense, Stroke, Ui, WidgetInfo, vec2};

use super::field::{Scale, steps};
use super::{fill, ring};
use crate::theme::Tokens;

/// How thick the line is.
const LINE: f32 = 4.0;

/// A place in `range`, `width` wide: press or drag it, or use the arrow keys. The response has changed when
/// `value` has.
pub fn scrubber(ui: &mut Ui, t: &Tokens, name: &str, value: &mut f64, range: RangeInclusive<f64>, width: f32) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(width.max(t.min_target), t.min_target), Sense::drag());
    let scale = Scale::new(range.clone(), 0.0);
    // The mark stays whole at both ends.
    let line = Rect::from_center_size(rect.center(), vec2(rect.width() - t.stroke_strong, LINE));
    if let Some(at) = response.interact_pointer_pos().filter(|_| response.is_pointer_button_down_on()) {
        let to = scale.at((at.x - line.left()) / line.width().max(1.0));
        if to != *value {
            *value = to;
            response.mark_changed();
        }
    }
    slides(ui, &mut response, name, value, range, 0.0);
    if ui.is_rect_visible(rect) {
        let along = egui::lerp(line.x_range(), scale.part(*value));
        let radius = LINE / 2.0;
        ui.painter().rect_filled(line, radius, fill(ui, &response, t.control_fill_hover, t.control_fill_pressed, t.control_fill_pressed));
        ui.painter().rect_filled(line.with_max_x(along), radius, t.text_muted);
        let mark = Stroke::new(t.stroke_strong, t.text);
        ui.painter().vline(along, rect.center().y - t.icon_small_size / 2.0..=rect.center().y + t.icon_small_size / 2.0, mark);
        ring(ui, &response, Rect::from_center_size(rect.center(), vec2(rect.width(), t.icon_size)), f32::from(t.key_radius), t);
    }
    response
}

/// Makes a slider of `response`, which something else draws: arrow keys and a screen reader move `value` through
/// `range` in steps of `step` (a hundredth of it for 0), and it is read out as `name`.
pub(crate) fn slides(ui: &Ui, response: &mut Response, name: &str, value: &mut f64, range: RangeInclusive<f64>, step: f64) {
    use egui::accesskit::Action;
    let scale = Scale::new(range, step);
    let to = steps(ui, response, *value, scale);
    if to != *value {
        *value = to;
        response.mark_changed();
    }
    let now = *value;
    response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), now, name));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_min_numeric_value(scale.start);
        node.set_max_numeric_value(scale.end);
        node.set_numeric_value_step(scale.stride());
        if ui.is_enabled() {
            node.add_action(Action::SetValue);
            node.add_action(Action::Increment);
            node.add_action(Action::Decrement);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::controls_tests::{key, small};
    use super::*;
    use egui::{Event, Key, Modifiers, PointerButton, accesskit::Role};
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    #[test]
    fn a_press_a_drag_and_the_arrow_keys_move_the_mark() {
        let mut h = small((2.0, 0), |ui, t, (at, changes): &mut (f64, i32)| {
            *changes += i32::from(scrubber(ui, t, "Position", at, 0.0..=10.0, 202.0).changed());
        });
        let node = h.get_by_role_and_label(Role::Slider, "Position");
        assert_eq!((node.accesskit_node().numeric_value(), node.rect().width()), (Some(2.0), 202.0));
        let rect = node.rect();
        let press = |h: &mut egui_kittest::Harness<'static, (f64, i32)>, pos, pressed| {
            h.event(Event::PointerMoved(pos));
            h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            h.step();
        };
        press(&mut h, rect.center(), true);
        h.step();
        assert_eq!(h.state().0, 5.0, "a press jumps there");
        h.event(Event::PointerMoved(rect.right_center() + vec2(40.0, 60.0)));
        h.run();
        press(&mut h, rect.right_center() + vec2(40.0, 60.0), false);
        assert_eq!(h.state().0, 10.0, "a drag stops at the end");
        let changes = h.state().1;
        h.run();
        assert_eq!(h.state().1, changes, "it says so only when it has moved");
        h.get_by_role_and_label(Role::Slider, "Position").focus();
        h.run();
        key(&mut h, Key::ArrowLeft);
        assert!((h.state().0 - 9.9).abs() < 1e-6, "{}", h.state().0);
    }

    #[test]
    fn something_with_no_length_has_one_place() {
        let h = small(3.0, |ui, t, at: &mut f64| {
            scrubber(ui, t, "Position", at, 0.0..=0.0, f32::NAN);
        });
        assert!(h.get_by_role_and_label(Role::Slider, "Position").rect().is_finite());
    }
}
