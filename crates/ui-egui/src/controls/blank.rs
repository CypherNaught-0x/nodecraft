//! What a list or a panel shows while it has nothing to show: it is on its way ([`loading`]), there
//! is none ([`empty`]), or it couldn't be read ([`cant_load`]).
use egui::{Rect, Response, Sense, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2};

use super::{Look, button};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::type_roles::Role;

/// Grey bars where `rows` rows, each `height` tall, will be, so that nothing jumps when they come.
/// `what` says it in words ("Loading models…") to a screen reader, and on hover.
pub fn loading(ui: &mut Ui, t: &Tokens, what: &str, rows: usize, height: f32) -> Response {
    let gap = ui.spacing().item_spacing.y;
    let count = rows.max(1) as f32;
    let size = vec2(ui.available_width(), height * count + gap * (count - 1.0));
    let (all, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, what));
    let side = if height < t.object_row_height { t.control_height } else { t.object_picture };
    let bar = |left: f32, middle: f32, width: f32| {
        let rect = Rect::from_center_size(pos2(left + width / 2.0, middle), vec2(width, t.space_s));
        ui.painter().rect_filled(rect, t.key_radius, t.control_fill);
    };
    for n in 0..rows.max(1) {
        let row = Rect::from_min_size(all.min + vec2(0.0, n as f32 * (height + gap)), vec2(all.width(), height));
        if !ui.is_rect_visible(row) {
            continue;
        }
        let picture = Rect::from_center_size(row.left_center() + vec2(t.space_s + side / 2.0, 0.0), Vec2::splat(side));
        ui.painter().rect_filled(picture, t.control_radius, t.control_fill);
        let (left, room) = (picture.right() + t.space_m, (row.right() - picture.right() - t.space_l * 2.0).max(0.0));
        // Not all alike, as names aren't.
        let share = [0.42, 0.3, 0.5].get(n % 3).copied().unwrap_or(0.4);
        bar(left, row.center().y - t.space_s, room * share);
        bar(left, row.center().y + t.space_s, room * (share + 0.2));
    }
    response.on_hover_text(what)
}

/// There is nothing here: what isn't, what to do about it, and at most one button for that. Returns
/// whether it was pressed.
pub fn empty(ui: &mut Ui, t: &Tokens, icon: Icon, name: &str, hint: &str, action: Option<&str>) -> bool {
    let [pressed, _] = blank(ui, t, (icon, t.text_muted), name, hint, [action, None]);
    pressed
}

/// It couldn't be read: what, and why. Returns whether to try again, which it offers when `again`. It
/// copies the cause itself.
pub fn cant_load(ui: &mut Ui, t: &Tokens, name: &str, cause: &str, again: bool) -> bool {
    let [retry, copy] = blank(ui, t, (Icon::Error, t.danger), name, cause, [again.then_some("Try again"), Some("Copy details")]);
    if copy {
        ui.ctx().copy_text(format!("{name}\n{cause}"));
    }
    retry
}

fn blank(ui: &mut Ui, t: &Tokens, sign: (Icon, egui::Color32), name: &str, hint: &str, actions: [Option<&str>; 2]) -> [bool; 2] {
    let (icon, color) = sign;
    // Little room is for the words.
    let roomy = ui.available_height() >= t.object_picture * 4.0;
    let around = if roomy { vec2(t.space_xl, t.space_xl) } else { vec2(t.space_s, t.space_xs) };
    let mut pressed = [false; 2];
    egui::Frame::NONE.inner_margin(around).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = t.space_xs;
            if roomy {
                super::tile(ui, t, super::Tile::Kind(icon, color), t.object_picture);
                ui.add_space(t.space_s);
            }
            ui.add(egui::Label::new(Role::Name.text(name, t.text)).wrap());
            if !hint.is_empty() {
                ui.add(egui::Label::new(Role::Hint.text(hint, t.text_muted)).wrap());
            }
        });
        let [first, second] = actions;
        let shown = [first.map(button), second.map(|text| button(text).look(Look::Quiet))];
        let widths: Vec<f32> = shown.iter().flatten().map(|button| button.width(ui, t)).collect();
        if widths.is_empty() {
            return;
        }
        ui.add_space(t.space_s);
        let wide = widths.iter().sum::<f32>() + t.space_s * (widths.len() - 1) as f32;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_s;
            ui.add_space(((ui.available_width() - wide) / 2.0 - t.space_s).max(0.0));
            for (button, pressed) in shown.into_iter().zip(&mut pressed) {
                *pressed = button.is_some_and(|button| button.show(ui, t).clicked());
            }
        });
    });
    pressed
}
