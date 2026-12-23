//! The bar at the right of the window: what runs and who takes part (#956). What it has no room for
//! goes into More (#1115).
use super::shell::entries::{Control, Entry, Place};
use super::shell::project_bar::{bar_control, bar_size};
use super::shell::{Drawn, Frame, Room, Steps, bar};
use super::*;
use crate::controls::{self, Look};
use crate::icons::Icon;

pub(super) fn popup_id() -> egui::Id {
    egui::Id::new("nodecraft.topbar.more")
}

impl Control {
    /// When the entry moves into More: lower ranks go first, and within a rank the rightmost. Jobs
    /// that run and results that wait stay longest, and then an open panel's entry.
    fn rank(&self) -> u8 {
        if waiting(self).is_some() { 2 } else { u8::from(self.active) }
    }
}

/// How many jobs run and paid results wait, which has to show without opening a menu.
fn waiting(control: &Control) -> Option<&str> {
    control.badge.as_deref().filter(|_| control.entry == Entry::Queue)
}

/// Which entries the bar shows (#1115); the rest go into More. `widths` are the entries' own
/// widths, `ranks` when each leaves ([`Control::rank`]: lowest first, from the right within a rank),
/// `more` the More button's width and `gap` the bar's spacing. The bar never needs more than
/// `available`.
pub(super) fn fit(widths: &[f32], ranks: &[u8], more: f32, available: f32, gap: f32) -> Vec<bool> {
    let needed = |shown: &[bool]| {
        let kept: Vec<f32> = shown.iter().zip(widths).filter(|(show, _)| **show).map(|(_, width)| *width).collect();
        let hidden = kept.len() < widths.len();
        let count = kept.len() + usize::from(hidden);
        kept.iter().sum::<f32>() + if hidden { more } else { 0.0 } + gap * count.saturating_sub(1) as f32
    };
    let mut shown = vec![true; widths.len()];
    // The order entries leave the bar in: by rank, and from the right within a rank.
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by_key(|i| (ranks.get(*i).copied().unwrap_or(0), std::cmp::Reverse(*i)));
    for i in order {
        if needed(&shown) <= available {
            break;
        }
        if let Some(show) = shown.get_mut(i) {
            *show = false;
        }
    }
    shown
}

fn button<'a>(control: &'a Control, room: Room) -> controls::Button<'a> {
    let look = if control.active { Look::Secondary } else { Look::Quiet };
    let button = controls::button(control.entry.label()).icon(control.entry.icon()).look(look).size(bar_size(room));
    match control.badge.as_deref() {
        Some(badge) => button.detail(badge),
        None => button,
    }
}

/// More, which says what the entries in it have to say.
fn more_button(room: Room, said: Option<&str>) -> controls::Button<'_> {
    let button = controls::button("More").icon(Icon::More).look(Look::Quiet).size(bar_size(room));
    match said {
        Some(said) => button.detail(said),
        None => button,
    }
}

fn placed(controls: &[Control]) -> impl Iterator<Item = &Control> {
    controls.iter().filter(|control| control.entry.place(Room::Wide) == Place::Actions)
}

/// Between the bar's edge and its buttons.
fn around(room: Room, t: &Tokens) -> f32 {
    ((room.bar_height(t) - bar_control(room, t)) / 2.0).max(0.0)
}

/// How wide the bar is with every entry in it, and with fewer and fewer beside More.
pub(super) fn steps(ui: &egui::Ui, room: Room, controls: &[Control], t: &Tokens) -> Steps {
    let mut kept: Vec<(u8, f32)> = placed(controls).map(|control| (control.rank(), button(control, room).width(ui, t))).collect();
    let said = placed(controls).find_map(waiting);
    let mut hidden = false;
    std::array::from_fn(|_| {
        let count = kept.len() + usize::from(hidden);
        // The entry that says it is the last to go.
        let more = more_button(room, said.filter(|_| kept.is_empty())).width(ui, t);
        let wide = kept.iter().map(|(_, width)| width).sum::<f32>() + if hidden { more } else { 0.0 };
        let step = wide + t.space_xs * count.saturating_sub(1) as f32 + around(room, t) * 2.0;
        // As `fit` takes them out.
        if let Some((at, _)) = kept.iter().enumerate().min_by_key(|(at, (rank, _))| (*rank, std::cmp::Reverse(*at))) {
            kept.remove(at);
            hidden = true;
        }
        step.ceil()
    })
}

impl NodeCraftApp {
    /// The bar at the right.
    #[cfg(test)]
    pub(super) fn topbar_rect(&self) -> Rect {
        self.shell_frame().actions
    }

    /// Draws the bar. Returns the open More menu's rect.
    pub(super) fn topbar(&mut self, ui: &mut egui::Ui, controls: &[Control], frame: &Frame, drawn: &mut Drawn, action: &mut Option<Entry>) -> Option<Rect> {
        let t = self.theme.tokens();
        let entries: Vec<&Control> = placed(controls).collect();
        let widths: Vec<f32> = entries.iter().map(|control| button(control, frame.room).width(ui, t)).collect();
        let ranks: Vec<u8> = entries.iter().map(|control| control.rank()).collect();
        let around = around(frame.room, t);
        let shown = fit(&widths, &ranks, more_button(frame.room, None).width(ui, t), frame.actions.width() - around * 2.0 + 0.5, t.space_xs);
        let collapsed = shown.iter().any(|show| !show);
        if !collapsed {
            egui::Popup::close_id(ui.ctx(), popup_id());
        }
        let menu_enabled = controls.iter().any(|control| control.enabled)
            && !self.text_focused
            && !canvas::text_input_focused(ui.ctx())
            && self.drag.is_none()
            && self.wiring.is_none()
            && self.marquee.is_none()
            && self.comments.drag.is_none()
            && !self.comments.gesture_cancelled
            && !self.navigation.pointer_owned
            && self.navigation.drag.is_none();
        let mut menu = None;
        let mut off = Vec::new();
        self.shell.more = None;
        let layer = bar(ui, egui::Id::new("comments_toolbar"), frame.actions, t, |ui| {
            let inside = egui::UiBuilder::new().max_rect(frame.actions.shrink(around)).layout(egui::Layout::left_to_right(egui::Align::Center));
            ui.scope_builder(inside, |ui| {
                ui.spacing_mut().item_spacing.x = t.space_xs;
                for control in entries.iter().zip(&shown).filter(|(_, show)| **show).map(|(control, _)| control) {
                    let name = control.name(ui.ctx());
                    let response = control.gate(ui, |ui, off| {
                        let response = button(control, frame.room).name(&name).enabled(off.then_some("")).show(ui, t);
                        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, control.enabled, control.active, name.as_str()));
                        response
                    });
                    if !control.enabled {
                        off.push(response.rect);
                    }
                    if control.hinted(response).clicked() {
                        *action = Some(control.entry);
                    }
                }
                if collapsed {
                    let hidden: Vec<&Control> = entries.iter().zip(&shown).filter(|(_, show)| !**show).map(|(control, _)| *control).collect();
                    menu = self.more(ui, &hidden, frame, menu_enabled, action);
                    if !menu_enabled {
                        off.extend(self.shell.more);
                    }
                }
            });
        });
        drawn.layers.push((layer, frame.actions));
        drawn.off.append(&mut off);
        menu
    }

    /// The More button and its menu, holding the entries the bar has no room for, in their order.
    /// Returns the open menu's rect.
    fn more(&mut self, ui: &mut egui::Ui, hidden: &[&Control], frame: &Frame, enabled: bool, action: &mut Option<Entry>) -> Option<Rect> {
        let t = self.theme.tokens();
        let said = hidden.iter().find_map(|control| waiting(control));
        let response = crate::stock::waiting(ui, true, |ui| ui.add_enabled_ui(enabled, |ui| more_button(frame.room, said).show(ui, t)).inner)
            .on_hover_text("The entries without room in this bar; finish any active editor or gesture before opening")
            .on_disabled_hover_text("Finish the active editor or gesture first");
        self.shell.more = Some(response.rect);
        let menu = crate::stock::menu_popup(egui::Popup::menu(&response).id(popup_id())).show(|ui| {
            let room = (self.viewport.bottom() - frame.actions.bottom() - t.navigation_margin * 2.0).max(t.control_height);
            ui.set_min_width(t.choice_menu_width);
            egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| {
                for control in hidden {
                    if super::shell::project_menu::entry_row(ui, control, t).clicked() {
                        *action = Some(control.entry);
                        ui.close();
                    }
                }
            });
        });
        menu.map(|menu| menu.response.rect)
    }
}
