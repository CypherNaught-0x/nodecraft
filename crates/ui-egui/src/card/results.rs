//! A card's results: a chip that says which one it shows, steps through them, and opens the strip with
//! all of them. A single one has nothing to step through: its chip opens what can be done with it.
use super::*;
use crate::icons::Icon;
use crate::type_roles::Role;

/// What the strip of results is called, before the number of the one shown.
const RESULTS: &str = "Results";
/// The side of an arrow.
const ARROW: f32 = 22.0;
/// From the number to the arrows, which have room round them already.
const BESIDE_NUMBER: f32 = 2.0;

/// The number in the chip of `node`, where it has several.
fn words(node: &Node) -> Option<String> {
    let count = node.history.len();
    let active = node.active.and_then(|id| node.history.iter().position(|g| g.id == id));
    match (count, active) {
        (0..=1, _) => None,
        (_, Some(index)) => Some(format!("{} of {count}", index.saturating_add(1))),
        // None is in use.
        (_, None) => Some(format!("– of {count}")),
    }
}

fn number(ui: &egui::Ui, words: String) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_job(egui::text::LayoutJob::single_section(words, Role::Label.weight(500.0).format(egui::Color32::PLACEHOLDER)))
}

/// How wide the chip of `node` is; nothing for a card without results.
pub(super) fn width(ui: &egui::Ui, node: &Node) -> f32 {
    if node.history.is_empty() {
        return 0.0;
    }
    words(node).map_or(states::CHIP + BESIDE_NUMBER * 4.0, |words| ARROW * 2.0 + BESIDE_NUMBER * 2.0 + number(ui, words).size().x)
}

/// Draws the chip with its bottom right corner at `corner`, on a picture or (not `over`) on the card. What
/// it opens hangs under the place `under` on the `card`, as wide as that.
/// ← and → step through the results while the card or a part of the chip has the keyboard's focus.
pub(super) fn chip(
    ui: &mut egui::Ui,
    (corner, under, card): (Pos2, Rect, Rect),
    over: bool,
    node: &Node,
    card_focused: bool,
    choosing: &history::Choosing,
    t: &Tokens,
) -> Option<HistoryIntent> {
    let count = node.history.len();
    if count == 0 {
        return None;
    }
    let active = node.active.and_then(|id| node.history.iter().position(|g| g.id == id));
    let place = Rect::from_min_max(corner - Vec2::new(width(ui, node), states::CHIP), corner);
    let round = states::CHIP / 2.0;
    let ink = if over { t.chip_text } else { t.text };
    states::chip_ground(ui.painter(), place, over, t);
    let lift = ink.gamma_multiply(0.16);
    let lit = |ui: &egui::Ui, response: &egui::Response, part: Rect| {
        let fill = match crate::theme::State::of(response) {
            crate::theme::State::Rest => return,
            crate::theme::State::Hovered => lift,
            crate::theme::State::Pressed => ink.gamma_multiply(0.28),
        };
        ui.painter().rect_filled(part.shrink(1.0), round, fill);
    };

    // Open for as long as it was drawn in the frame before: a card that leaves the view closes it.
    let open_id = ui.id().with("results open");
    let pass = ui.ctx().cumulative_pass_nr();
    let mut open = ui.data(|data| data.get_temp::<u64>(open_id)).is_some_and(|last| count > 1 && pass.saturating_sub(last) <= 2);
    let was_open = open;

    let mut intent = None;
    let mut focused = card_focused;
    let shown = words(node);
    let middle = if shown.is_some() { place.shrink2(Vec2::new(ARROW, 0.0)) } else { place };
    let parts = [
        (Icon::Left, "Previous result", "Previous result (←)", active.is_none_or(|n| n > 0), HistoryIntent::Previous, place.left() + ARROW / 2.0),
        (Icon::Right, "Next result", "Next result (→)", active.is_none_or(|n| n.saturating_add(1) < count), HistoryIntent::Next, place.right() - ARROW / 2.0),
    ];
    let steps = [parts[0].3, parts[1].3];
    if shown.is_some() {
        for (icon, name, about, can, step, x) in parts {
            let part = Rect::from_center_size(Pos2::new(x, place.center().y), Vec2::new(ARROW, states::CHIP));
            let mark = Rect::from_center_size(part.center(), Vec2::splat(t.icon_small_size));
            let response = ui.interact(part, ui.id().with(name), if can { Sense::click() } else { Sense::hover() });
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled() && can, name));
            if can {
                lit(ui, &response, part);
            }
            crate::focus::ring_if_focused(ui, ui.painter(), &response, part, round, 1.0, t);
            if response.clicked() {
                response.request_focus();
                intent = Some(step);
            }
            focused |= response.has_focus();
            response.on_hover_text(about);
            icon.paint(ui.ctx(), ui.painter(), mark, if can { ink } else { ink.gamma_multiply(0.4) }, t);
        }
    }
    let all = ui.interact(middle, ui.id().with("results"), Sense::click());
    let name = shown.as_ref().map_or_else(|| RESULTS.to_owned(), |shown| format!("{RESULTS}: {shown}"));
    all.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), was_open, name.as_str()));
    if was_open {
        ui.painter().rect_filled(middle.shrink(1.0), round, lift);
    } else {
        lit(ui, &all, middle);
    }
    match shown {
        Some(shown) => {
            let galley = number(ui, shown);
            ui.painter().galley(middle.center() - galley.size() / 2.0, galley, ink);
        }
        None => Icon::History.paint(ui.ctx(), ui.painter(), Rect::from_center_size(middle.center(), Vec2::splat(t.icon_small_size)), ink, t),
    }
    crate::focus::ring_if_focused(ui, ui.painter(), &all, middle, round, 1.0, t);
    focused |= all.has_focus();
    // In the window: the card is on a layer that is moved and scaled.
    let on_screen = |rect: Rect| ui.ctx().layer_transform_to_global(ui.layer_id()).map_or(rect, |to_global| to_global * rect);
    let menu =
        (count == 1).then(|| crate::stock::menu_popup(egui::Popup::menu(&all)).gap(t.space_xs).show(|ui| history::only(ui, node, choosing.edits, t))).flatten();
    // Opening lays the strip out in a second pass of the same frame, which sees the same click.
    if count > 1 && all.clicked() && ui.ctx().current_pass_index() == 0 {
        open = !open;
    }
    let about = if count > 1 {
        "Every result of this card: use, copy, extract, export or delete one"
    } else {
        "What this card made: use, copy, extract, export or delete it"
    };
    let all = if open || menu.is_some() { all } else { all.on_hover_text(about) };
    if open {
        // Its entries have menus, and egui keeps one popup open at a time: this one keeps itself.
        let mut keeps = true;
        let menu = egui::Popup::is_any_open(ui.ctx());
        let hung = on_screen(under);
        let frame = egui::Frame::popup(ui.style()).inner_margin(t.space_s);
        let inner = hung.width() - frame.total_margin().sum().x;
        let around = {
            let crate::floating::Bounds { area: free, corner: taken, .. } = crate::floating::bounds(ui.ctx(), t);
            // Where there is no room under that, it goes over the chip.
            let row = hung.with_min_y(on_screen(place).top());
            super::popover::Around { free, taken, card: on_screen(card), row, left: hung.left(), hangs: true }
        };
        let popup = egui::Popup::from_response(&all).id(open_id.with("strip"));
        let size = ui.ctx().read_response(open_id.with("strip")).and_then(|_| popup.get_expected_size());
        let at = around.place(hung.width(), size, t);
        let popup = popup
            .open_bool(&mut keeps)
            .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
            .anchor(at.anchor)
            .align(at.align)
            .align_alternatives(&[])
            .gap(0.0)
            .width(hung.width())
            .frame(frame)
            .show(|ui| {
                ui.set_width(inner);
                ui.style_mut().spacing.item_spacing = Vec2::splat(t.control_gap);
                history::strip(ui, node, focused, choosing, t)
            });
        if let Some(strip) = popup {
            let pressed = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten());
            let elsewhere = pressed.is_some_and(|at| !strip.response.rect.contains(at) && !on_screen(place).contains(at));
            // A press in such a menu is for the menu, which may have closed by now.
            let menu = menu || egui::Popup::is_any_open(ui.ctx());
            if !menu && was_open && (elsewhere || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))) {
                open = false;
            }
            intent = intent.or(strip.inner);
        }
        open &= !matches!(intent, Some(HistoryIntent::Clear | HistoryIntent::Continue(_)));
    } else if let Some(menu) = menu {
        intent = menu.inner;
    } else if focused && intent.is_none() {
        let (left, right) = ui.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)));
        if left && steps[0] {
            intent = Some(HistoryIntent::Previous);
        } else if right && steps[1] {
            intent = Some(HistoryIntent::Next);
        }
    }
    ui.data_mut(|data| {
        if open {
            data.insert_temp(open_id, pass);
        } else {
            data.remove::<u64>(open_id);
        }
    });
    intent
}
