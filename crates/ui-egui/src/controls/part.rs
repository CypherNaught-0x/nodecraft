//! The parts of something put together, listed: its layers, slides, clips or captions, and at the head of
//! the list what can be done with the one that is picked.
use egui::{Align2, Color32, Rect, Response, Sense, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType, pos2, vec2};

use super::rows::{Tile, in_full, two_lines};
use super::{cut, fill, info, ring_inside, small_tool};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::type_roles::Role;

/// One part: whether it is used, and what it is. A press on its words picks it.
#[derive(Clone, Copy, Debug)]
pub struct PartRow<'a> {
    /// What the checkbox is called, what it does, and whether it is on.
    pub tick: (&'a str, &'a str, bool),
    pub kind: (Icon, Color32),
    pub name: &'a str,
    /// Quieter words under the name.
    pub hint: &'a str,
    /// It can't be changed.
    pub locked: bool,
    /// It is left out, or has nothing to show.
    pub faint: bool,
    pub picked: bool,
}

/// What a [`PartRow`] was asked for.
pub struct PartPress {
    /// The checkbox, as it is now.
    pub ticked: Option<bool>,
    pub words: Response,
}

impl PartRow<'_> {
    pub fn show(self, ui: &mut Ui, t: &Tokens) -> PartPress {
        let height = if self.hint.is_empty() { t.control_height } else { t.bar_height };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().max(t.control_height), height), Sense::hover());
        let [tick, rest] = {
            // The box stands on the edge of the list, as its head does.
            let (left, right) = rect.split_left_right_at_x(rect.left() + t.check_size + t.space_xs);
            [left.with_min_x(rect.left() - t.space_xs), right]
        };
        let (says, about, mut on) = self.tick;
        let mut lead = ui.new_child(UiBuilder::new().id_salt("tick").max_rect(tick));
        let ticked = super::tick(&mut lead, t, says, &mut on, tick.size()).on_hover_text(about).changed().then_some(on);
        let id = ui.make_persistent_id("part");
        let words = ui.interact(rest, id, Sense::click());
        words.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), self.picked, self.name));
        if !ui.is_rect_visible(rect) {
            return PartPress { ticked, words };
        }
        let ground = if self.picked { t.control_fill_hover } else { Color32::TRANSPARENT };
        let ground = fill(ui, &words, ground, t.control_fill_hover, t.control_fill_pressed);
        ui.painter().rect_filled(rest, t.control_radius, ground);
        if self.picked {
            let bar = Rect::from_center_size(rest.left_center() + vec2(t.stroke_strong / 2.0, 0.0), vec2(t.stroke_strong, rest.height() - t.space_s * 2.0));
            ui.painter().rect_filled(bar, t.stroke_strong / 2.0, t.accent);
        }
        let side = Vec2::splat(t.min_target);
        let tile = Rect::from_center_size(rest.left_center() + vec2(t.space_s + side.x / 2.0, 0.0), side);
        let (icon, color) = self.kind;
        Tile::Kind(icon, color).paint(ui, tile, self.faint, t);
        let mut right = rest.right() - t.space_s;
        if self.locked {
            let place = Rect::from_center_size(pos2(right - t.icon_small_size / 2.0, rest.center().y), Vec2::splat(t.icon_small_size));
            ui.interact(place, id.with("locked"), Sense::hover()).widget_info(|| info(WidgetType::Label, true, "locked", None));
            Icon::Lock.paint(ui.ctx(), ui.painter(), place, t.text_muted, t);
            right = place.left() - t.space_xs;
        }
        let ink = if self.faint { t.text_muted } else { t.text };
        let whole = two_lines(ui, tile.right() + t.space_s, right, rest.center().y, [(self.name, ink), (self.hint, t.text_muted)]);
        ring_inside(ui, &words, rest, f32::from(t.control_radius), t);
        if !self.hint.is_empty() {
            let place = Rect::from_min_max(pos2(tile.right() + t.space_s, rest.center().y), rest.max);
            ui.interact(place, id.with("hint"), Sense::hover()).widget_info(|| info(WidgetType::Label, true, self.hint, None));
        }
        PartPress { ticked, words: if whole { words } else { in_full(words, self.name, self.hint, t) } }
    }
}

/// Something to do with the picked part of a list, as an icon at the list's head.
#[derive(Clone, Copy, Debug)]
pub struct PartTool<'a> {
    pub icon: Icon,
    pub name: &'a str,
    pub about: &'a str,
    pub why_not: Option<&'a str>,
}

/// The head of a list with its tools at the right end. Returns which of them was pressed.
pub fn part_head(ui: &mut Ui, t: &Tokens, title: &str, tools: &[PartTool<'_>]) -> Option<usize> {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), t.card_row_height), Sense::hover());
    response.widget_info(|| info(WidgetType::Label, true, title, None));
    let wide = tools.len() as f32 * (t.min_target + t.space_xs);
    let words = cut(ui, &title.to_uppercase(), Role::Caps.weight(500.0), (rect.width() - wide).max(0.0));
    let at = Align2::LEFT_CENTER.align_size_within_rect(words.size(), rect);
    ui.painter().galley(at.min, words, t.text_muted);
    let mut pressed = None;
    let mut left = rect.right() - wide + t.space_xs;
    for (n, tool) in tools.iter().enumerate() {
        let place = Rect::from_center_size(pos2(left + t.min_target / 2.0, rect.center().y), Vec2::splat(t.min_target));
        left += t.min_target + t.space_xs;
        let mut slot = ui.new_child(UiBuilder::new().id_salt((response.id, n)).max_rect(place));
        let button = small_tool(&mut slot, t, tool.icon, tool.name, tool.why_not).on_hover_ui(|ui| {
            ui.set_max_width(t.tooltip_width);
            ui.label(tool.name);
            ui.label(Role::Hint.text(tool.about, t.text_muted));
        });
        if button.clicked() {
            pressed = Some(n);
        }
    }
    pressed
}

#[cfg(test)]
mod tests {
    use super::super::controls_tests::small;
    use super::*;
    use egui::accesskit::{Role as Kind, Toggled};
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    #[test]
    fn the_box_uses_a_part_and_its_words_pick_it() {
        let mut h = small((true, 0), |ui, t, (on, picks): &mut (bool, i32)| {
            let row = PartRow {
                tick: ("Show Sky", "Show in the output", *on),
                kind: (Icon::Image, t.wire_image),
                name: "Sky",
                hint: "6.0 s",
                locked: true,
                faint: !*on,
                picked: *picks > 0,
            };
            let press = row.show(ui, t);
            *on = press.ticked.unwrap_or(*on);
            *picks += i32::from(press.words.clicked());
        });
        for name in ["6.0 s", "locked"] {
            assert_eq!(h.get_by_label(name).accesskit_node().role(), Kind::Label, "{name}");
        }
        h.get_by_label("Show Sky").click();
        h.run();
        assert_eq!(*h.state(), (false, 0));
        h.get_by_label("Sky").click();
        h.run();
        assert_eq!(*h.state(), (false, 1));
        assert_eq!(h.get_by_label("Sky").accesskit_node().toggled(), Some(Toggled::True));
    }

    #[test]
    fn a_heads_tools_say_which_was_pressed_and_why_one_is_off() {
        let mut h = small(None, |ui, t, pressed: &mut Option<usize>| {
            let tool = |icon, name, why_not| PartTool { icon, name, about: "Undo brings it back", why_not };
            let tools = [tool(Icon::Up, "Raise", Some("Select a layer first")), tool(Icon::Trash, "Delete", None)];
            *pressed = part_head(ui, t, "Layers", &tools).or(*pressed);
        });
        h.get_by_label("Raise").click();
        h.run();
        assert!(h.get_by_label("Raise").accesskit_node().is_disabled() && h.state().is_none());
        h.get_by_label("Delete").click();
        h.run();
        assert_eq!(*h.state(), Some(1));
        assert_eq!(h.get_by_label("Layers").accesskit_node().role(), Kind::Label);
    }
}
