//! The tool rail at the left: adding a node, finding things and placing them. A window with no room for it
//! keeps the button that adds a node, in the lower left corner.
use super::super::*;
use super::entries::{Control, Entry, Place};
use super::{Drawn, Frame, Room, Wants, bar};
use crate::controls;

/// The rail's buttons in order, without the agent's, which a line sets apart.
const TOOLS: [Entry; 6] = [Entry::Add, Entry::Search, Entry::Techniques, Entry::Elements, Entry::Sheets, Entry::Comments];

/// The side of its buttons, the room round them, between two of them, and round the line.
struct Metrics {
    width: f32,
    button: f32,
    gap: f32,
    line: f32,
}

impl Metrics {
    fn of(room: Room, t: &Tokens) -> Self {
        if room == Room::Wide {
            Self { width: t.rail_width, button: t.rail_height, gap: t.space_xs, line: t.space_m }
        } else {
            Self { width: t.rail_width_small, button: t.control_height, gap: t.space_xs / 2.0, line: t.space_s + t.space_xs / 2.0 }
        }
    }

    fn around(&self) -> f32 {
        (self.width - self.button) / 2.0
    }
}

pub(super) fn rect(viewport: Rect, room: Room, wants: &Wants, t: &Tokens) -> Option<Rect> {
    let m = Metrics::of(room, t);
    let margin = room.margin(t);
    if room == Room::Tiny {
        let corner = viewport.left_bottom() + Vec2::new(margin, -margin - m.width);
        return (!wants.sheet).then(|| Rect::from_min_size(corner, Vec2::splat(m.width)));
    }
    let count = TOOLS.len() as f32;
    let agent = if wants.agent { m.line + t.stroke_hairline + m.button } else { 0.0 };
    let height = m.around() * 2.0 + count * m.button + (count - 1.0) * m.gap + agent;
    Some(Rect::from_min_size(viewport.min + Vec2::new(margin, margin * 2.0 + room.bar_height(t)), Vec2::new(m.width, height)))
}

impl NodeCraftApp {
    /// Whether the agent beside the canvas is open; `None` where there is none.
    pub fn agent_open(&self) -> Option<bool> {
        self.shell.agent
    }

    /// The host has an agent beside the canvas, open or not. Its button in the rail only asks for
    /// it ([`Self::take_agent_toggle`]): the agent belongs to the host.
    pub fn set_agent_open(&mut self, open: bool) {
        self.shell.agent = Some(open);
    }

    /// Whether the person asked to show or hide the agent since the last call.
    pub fn take_agent_toggle(&mut self) -> bool {
        std::mem::take(&mut self.shell.agent_asked)
    }

    pub(super) fn rail(&mut self, ui: &mut egui::Ui, controls: &[Control], frame: &Frame, drawn: &mut Drawn, action: &mut Option<Entry>) {
        self.shell.search = None;
        self.shell.comments = None;
        let t = self.theme.tokens();
        let tiny = frame.room == Room::Tiny;
        // A panel that fills the smallest window has its corner too.
        let Some(rect) = frame.rail.filter(|_| !(tiny && self.navigation.covered)) else { return };
        let m = Metrics::of(frame.room, t);
        let mut places = [None, None];
        let mut waiting = Vec::new();
        let layer = bar(ui, egui::Id::new("nodecraft.shell.rail"), rect, t, |ui| {
            let mut at = rect.min + Vec2::splat(m.around());
            for control in controls.iter().filter(|control| control.place(frame.room, frame.fold) == Place::Rail) {
                if control.entry == Entry::Agent {
                    let y = at.y - m.gap + m.line / 2.0 + t.stroke_hairline / 2.0;
                    let span = rect.shrink2(Vec2::new(m.around() + t.space_xs, 0.0)).x_range();
                    ui.painter().hline(span, y, egui::Stroke::new(t.stroke_hairline, t.hairline));
                    at.y += m.line + t.stroke_hairline - m.gap;
                }
                let place = Rect::from_min_size(at, Vec2::splat(m.button));
                at.y += m.button + m.gap;
                let name = control.name(ui.ctx());
                let mut child = ui.new_child(egui::UiBuilder::new().id_salt(control.entry.label()).max_rect(place));
                let response = control.gate(&mut child, |ui, off| {
                    let lit = control.entry == Entry::Add;
                    controls::tool(ui, t, control.entry.icon(), &name, m.button, lit, control.active, off)
                });
                if !control.enabled {
                    waiting.push(place);
                }
                match control.entry {
                    Entry::Search => places[0] = Some(place),
                    Entry::Comments => places[1] = Some(place),
                    _ => {}
                }
                if response.clicked() {
                    *action = Some(control.entry);
                }
                tip(response, &name, &control.hint, t);
            }
        });
        drawn.layers.push((layer, rect));
        drawn.off.append(&mut waiting);
        [self.shell.search, self.shell.comments] = places;
    }
}

/// What the button is, and why it can't be used when it can't, to its right: below it is the next button.
fn tip(response: egui::Response, name: &str, hint: &str, t: &Tokens) {
    let mut tooltip = if response.enabled() { egui::Tooltip::for_enabled(&response) } else { egui::Tooltip::for_disabled(&response) };
    tooltip.popup = tooltip.popup.align(egui::RectAlign::RIGHT).gap(t.space_s);
    tooltip.show(|ui| {
        ui.label(crate::type_roles::Role::Name.text(name, t.text));
        if !response.enabled() {
            ui.label(crate::type_roles::Role::Hint.text(hint, t.text_muted));
        }
    });
}
