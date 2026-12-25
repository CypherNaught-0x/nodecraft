//! The frame of the window: the project bar, the chip of an active tag filter, the tool rail, the
//! run bar at the right and the one that formats several selected cards.
//!
//! Where each piece is comes from [`Frame::lay`] and nowhere else. It is worked out from the window's
//! size and how wide the pieces want to be, so panels (`floating_bounds`), the free canvas
//! (`usable_canvas`) and the pieces themselves always agree, in the frame a window is resized too.
//!
//! `project_bar` and `project_menu` are the left end, `rail` the tools, `run_bar` the right end, and
//! `entries` everything they open.
use super::*;
use crate::theme::Tokens;

pub(super) mod changed_price;
pub(super) mod dock;
pub(super) mod entries;
pub(super) mod notice_place;
pub(super) mod open_charges;
pub(super) mod project_bar;
pub(super) mod project_menu;
pub(super) mod rail;
pub(super) mod run_bar;
pub(crate) mod zoom_pill;

/// How much of the frame a window has room for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Room {
    Wide,
    /// Lower bars, a slimmer rail, and words that say nothing is wrong are left out.
    Small,
    /// The project's name and the rail go too, all but the button that adds a node; the rest is in
    /// the project menu.
    Tiny,
}

impl Room {
    pub(super) fn of(viewport: Rect, t: &Tokens) -> Self {
        let (width, height) = (viewport.width(), viewport.height());
        if width < t.tiny_width || height < t.tiny_height {
            Self::Tiny
        } else if width < t.minimap_hide_width || height < t.minimap_hide_height {
            Self::Small
        } else {
            Self::Wide
        }
    }

    /// Between the pieces and the window's edge, and between a bar and what is below it.
    pub(super) fn margin(self, t: &Tokens) -> f32 {
        if self == Self::Wide { t.navigation_margin } else { t.space_s }
    }

    pub(super) fn bar_height(self, t: &Tokens) -> f32 {
        if self == Self::Wide { t.bar_height } else { t.bar_height_small }
    }
}

/// How wide something wants to be, and how narrow it can get.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Want {
    pub full: f32,
    pub least: f32,
}

/// What stands in the frame now, and how wide.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Wants {
    project: Want,
    /// An active tag filter.
    pub chip: Option<Want>,
    /// The run bar, saying less and less.
    actions: run_bar::Steps,
    /// Several cards are selected.
    pub format: Option<f32>,
    /// The host has an agent, so the rail has a button for it.
    pub agent: bool,
    /// A sheet is open, where nothing can be added.
    pub sheet: bool,
    /// The search on this canvas is open.
    pub search: bool,
    /// A panel is docked, and how wide it is to be.
    pub dock: Option<f32>,
    /// How much of the window's bottom a panel leaves to notices that found no other room.
    pub strip: f32,
}

/// Where the pieces are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub room: Room,
    pub project: Rect,
    pub chip: Option<Rect>,
    /// The run bar, and how much it says.
    pub actions: Rect,
    pub fold: run_bar::Fold,
    pub format: Option<Rect>,
    /// The tools; in the smallest windows the one button that adds a node.
    pub rail: Option<Rect>,
    /// Search, beside the button that opens it.
    pub search: Option<Rect>,
    /// The docked panel, beside the canvas or, in a small window, over all of it.
    pub dock: Option<Rect>,
    pub beside: bool,
    /// Where what stands at the right begins: below the bars, whether or not the bar for several
    /// cards has a row of its own at the left.
    pub top: f32,
    /// What the bars, the rail and a dock beside the canvas leave: floating panels, tables and free
    /// canvas are here.
    pub content: Rect,
}

impl Frame {
    pub(super) fn lay(viewport: Rect, wants: &Wants, t: &Tokens) -> Self {
        let room = Room::of(viewport, t);
        let (margin, height, gap) = (room.margin(t), room.bar_height(t), t.space_s);
        let (left, right, top) = (viewport.left() + margin, (viewport.right() - margin).max(viewport.left() + margin), viewport.top() + margin);
        let width = |wanted: f32, most: f32| if wanted.is_finite() { wanted.min(most).max(0.0) } else { most.max(0.0) };
        let bar = |left: f32, top: f32, width: f32| Rect::from_min_size(Pos2::new(left, top), Vec2::new(width, height));

        // The run bar keeps its words as long as the project's name keeps a few letters of its own.
        let beside = |chip: f32| if chip > 0.0 { chip + gap } else { 0.0 };
        let (chip_full, mut chip_least) = wants.chip.map_or((0.0, 0.0), |chip| (chip.full, chip.least));
        let fit = |chip: f32| run_bar::fit(&wants.actions, room, right - left - gap - wants.project.least - beside(chip));
        let (mut fold, mut actions) = fit(chip_least);
        // Before the run bar leaves out a number, the chip is its sign alone.
        if fold > run_bar::Fold::Few && chip_least > height {
            chip_least = height;
            (fold, actions) = fit(chip_least);
        }
        let actions = width(actions, right - left);
        let free = (right - left - gap - actions).max(0.0);
        let chip = if wants.project.full + beside(chip_full) <= free { chip_full } else { chip_least };
        let project = bar(left, top, width(wants.project.full, free - beside(chip)));
        let chip = wants.chip.map(|_| bar(project.right() + gap, top, width(chip, right - project.right() - gap)));
        let actions = bar(right - actions, top, actions);

        // A panel that fills the smallest window has the button's corner too.
        let rail = rail::rect(viewport, room, wants, t).filter(|_| room != Room::Tiny || wants.dock.is_none() || dock::beside(viewport, t));
        let mut content = viewport;
        content.min.y = (project.bottom() + margin).min(viewport.bottom());
        if let Some(rail) = rail.filter(|_| room != Room::Tiny) {
            content.min.x = (rail.right() + margin).min(viewport.right());
        }
        let begins = content.top();
        // The smallest windows have it in a card's own menu only.
        let format = wants.format.filter(|_| room != Room::Tiny).map(|wanted| {
            let after = chip.unwrap_or(project).right() + gap;
            if after + wanted + gap <= actions.left() {
                return bar(after, top, wanted);
            }
            let below = bar(content.left(), content.top(), width(wanted, right - content.left()));
            content.min.y = (below.bottom() + margin).min(viewport.bottom());
            below
        });
        let mut under = content;
        let search = wants.search.then(|| {
            let from = content.left().max(left);
            // A dock beside the canvas is narrower than what is left, so it is never in the way.
            let most = match wants.dock.map(|wanted| dock::place(viewport, room, content, wanted, wants.strip, t)) {
                Some((dock, true)) => dock.left() - margin - from,
                _ => right - from,
            };
            let size = Vec2::new(t.search_width.min(most.max(1.0)), t.search_height.min((viewport.bottom() - content.top()).max(1.0)));
            Rect::from_min_size(Pos2::new(from, content.top()), size)
        });
        if let Some(search) = search.filter(|_| !dock::beside(viewport, t)) {
            under.min.y = (search.bottom() + t.navigation_gap).min(viewport.bottom());
        }
        // The bar for several cards comes and goes with the selection: a dock that ends right of it
        // keeps its place.
        let clear = |right: f32| format.is_none_or(|format: Rect| format.top() < begins || format.right() + margin <= right);
        let stand = |wanted: f32| {
            let whole = dock::place(viewport, room, under.with_min_y(begins), wanted, wants.strip, t);
            if whole.1 && clear(whole.0.left()) { whole } else { dock::place(viewport, room, under, wanted, wants.strip, t) }
        };
        let (dock, beside) = wants.dock.map(stand).unzip();
        let beside = beside == Some(true);
        if let Some(dock) = dock.filter(|_| beside) {
            content.max.x = (dock.left() - margin).max(content.left());
        }
        let panel = actions.right().min(content.right()) - t.side_panel_width;
        let top = if clear(panel) { begins } else { content.top() };
        Self { room, project, chip, actions, fold, format, rail, search, dock, beside, top, content }
    }

    /// Every piece that is there, with what it is called in a test's message.
    pub(super) fn pieces(&self) -> impl Iterator<Item = (&'static str, Rect)> {
        [
            ("project", Some(self.project)),
            ("chip", self.chip),
            ("actions", Some(self.actions)),
            ("format", self.format),
            ("rail", self.rail),
            ("search", self.search),
            ("dock", self.dock),
        ]
        .into_iter()
        .filter_map(|(name, rect)| rect.map(|rect| (name, rect)))
    }
}

/// What the frame remembers from one frame to the next.
#[derive(Default)]
pub(super) struct Shell {
    /// How wide the pieces were when last drawn; [`NodeCraftApp::shell_frame`] adds the rest.
    project: Want,
    chip: Want,
    actions: run_bar::Steps,
    format: f32,
    /// The rail's buttons for Search and Comments, for what opens beside them.
    pub search: Option<Rect>,
    pub comments: Option<Rect>,
    /// The button that opens the project menu, which is always there.
    file: Option<egui::Id>,
    pub dock: dock::Dock,
    /// What may have been billed and nobody has settled.
    pub charges: open_charges::OpenCharges,
    /// The point of the canvas that stays in the middle while the interface size changes.
    pub middle: Option<Pos2>,
    /// Run changed was pressed: how many frames it has waited for an editor to hand in its text.
    run_asked: Option<u8>,
    /// Whether the host's agent is open, and `None` for a host without one.
    agent: Option<bool>,
    agent_asked: bool,
    /// The panels whose `view.*` commands this session has so far.
    offered: Vec<nodecraft_engine::shell_view_cmds::View>,
    /// What of the zoom pill was chosen in the project menu, done once that has closed.
    pub view_asked: Option<&'static str>,
    /// What the project bar says in a test whose session has no file.
    #[cfg(test)]
    pub words: Option<fn(Room) -> project_bar::Words>,
    /// The canvas's own id, which its zoom pill's comes from.
    #[cfg(test)]
    pub canvas_id: Option<egui::Id>,
}

impl Shell {
    /// A run was asked for, which takes in the text being written.
    pub(super) fn wants_text(&self) -> bool {
        self.run_asked.is_some()
    }

    /// What belongs to the host rather than to the project that is open.
    pub(super) fn keep_host(&mut self, before: &Self) {
        self.agent = before.agent;
        self.agent_asked = before.agent_asked;
        self.dock.keep(&before.dock);
        (self.project, self.chip, self.actions, self.format) = (before.project, before.chip, before.actions, before.format);
    }
}

/// What one frame of the pieces found out.
#[derive(Default)]
pub(super) struct Drawn {
    /// Where a control stands that can't be used now.
    pub off: Vec<Rect>,
    pub layers: Vec<(egui::LayerId, Rect)>,
}

impl NodeCraftApp {
    pub(super) fn shell_frame(&self) -> Frame {
        let sheet = self.on_sheet();
        let t = self.theme.tokens();
        let wants = Wants {
            project: self.shell.project,
            chip: (!sheet && self.tag_filter.active()).then_some(self.shell.chip),
            actions: self.shell.actions,
            format: (!sheet && self.selection.len() >= 2).then_some(self.shell.format),
            agent: self.shell.agent.is_some(),
            sheet,
            search: !sheet && self.search.open,
            dock: self.shell.dock.want(t),
            strip: self.notices.strip(),
        };
        Frame::lay(self.viewport, &wants, t)
    }

    /// Where a panel at the left starts: beside the rail, or at the window's margin.
    pub(super) fn panel_left(&self) -> f32 {
        let frame = self.shell_frame();
        frame.content.left().max(frame.project.left())
    }

    /// Whether an editor has the whole window.
    pub(super) fn window_editor(&self) -> bool {
        self.layer_editor.is_some() || self.deck_editor.is_some() || self.timeline_editor.is_some() || self.mask_editor.is_some()
    }

    /// What notices keep clear of.
    pub(super) fn notice_ground(&self, ctx: &egui::Context) -> notice_place::Ground {
        let t = self.theme.tokens();
        if self.app_mode.is_some() {
            // Over the form, not over its price and its run.
            let (viewport, margin) = super::app_mode::notices(ctx.content_rect(), t);
            let (center, strip) = (viewport.center().x, viewport.height() / 2.0);
            return notice_place::Ground { viewport, margin, center, fixed: Vec::new(), about: Vec::new(), left: None, strip, panels: Vec::new() };
        }
        if self.window_editor() {
            // Below the editor's row of tools; nothing else of the canvas is in sight.
            let (viewport, margin) = super::editor_frame::notices(ctx.content_rect(), t);
            let (center, strip) = (viewport.center().x, viewport.height() / 2.0);
            return notice_place::Ground { viewport, margin, center, fixed: Vec::new(), about: Vec::new(), left: None, strip, panels: Vec::new() };
        }
        let frame = self.shell_frame();
        let beside = self.beside_dock();
        let mut fixed: Vec<_> = frame.pieces().filter(|(name, _)| !matches!(*name, "rail" | "dock")).map(|(_, rect)| rect).collect();
        // Whether or not something hides them just now, or notices would come and go with them.
        if !self.on_sheet() && frame.room != Room::Tiny && (frame.dock.is_none() || frame.beside) {
            let corner = crate::navigation::layout(beside, self.navigation.visible, t);
            fixed.extend([corner.toolbar, corner.map]);
        }
        let mut panels = crate::floating::open_panels(ctx);
        panels.extend(frame.dock);
        if self.tag_filter.open && !self.on_sheet() {
            panels.push(self.tag_rect());
        }
        notice_place::Ground {
            viewport: self.viewport,
            margin: frame.room.margin(t),
            center: beside.center().x,
            fixed,
            about: if self.on_sheet() { Vec::new() } else { self.told_cards() },
            left: frame.rail,
            strip: frame.content.with_max_y(self.viewport.bottom()).height() / 2.0,
            panels,
        }
    }

    /// Where the cards are that the notices on screen are about, each with its toolbar.
    fn told_cards(&self) -> Vec<Rect> {
        let here = self.notices.cards().filter(|(canvas, _)| *canvas == self.canvas).filter_map(|(_, node)| Some((node, *self.painted.get(&node)?)));
        let place = |(node, card): (NodeId, Rect)| {
            let card = self.view.rect_to_screen(self.viewport.min, card);
            // Only one that is selected alone has it.
            self.toolbar.filter(|_| self.selection.contains(node)).map_or(card, |toolbar| card.union(toolbar))
        };
        here.map(place).filter(|card| card.intersects(self.viewport)).collect()
    }

    /// Draws the frame. Returns whether the pointer is on it.
    pub(super) fn shell(&mut self, ui: &mut egui::Ui) -> bool {
        let t = self.theme.tokens();
        #[cfg(test)]
        self.shell.canvas_id.replace(ui.id());
        self.offer_views();
        self.run_what_changed(ui.ctx());
        // One settled by an agent or in another place is off the list at once.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(runs) = &self.runs {
            runs.sync_usage(&mut self.session);
        }
        self.shell.charges.read(&self.session);
        let controls = self.shell_entries(ui.ctx());
        let says = self.run_bar_says();
        let room = Room::of(self.viewport, t);
        let project = self.project_words(room);
        let measured = (
            project.want(ui, room, t),
            project_bar::chip_want(ui, room, self.tag_filter.results.len(), t),
            run_bar::steps(ui, room, &controls, &says, t),
            layout::format_width(ui, room, self.compares_two(), t),
        );
        if measured != (self.shell.project, self.shell.chip, self.shell.actions, self.shell.format) {
            (self.shell.project, self.shell.chip, self.shell.actions, self.shell.format) = measured;
            // Panels drawn earlier in this frame stood by the old widths.
            ui.ctx().request_repaint();
        }
        let frame = self.shell_frame();
        let mut drawn = Drawn::default();
        let mut action = None;
        // Tab goes through them in this order.
        self.project_bar(ui, &project, &controls, &frame, &mut drawn, &mut action);
        self.tag_chip(ui, &controls, &frame, &mut drawn, &mut action);
        self.rail(ui, &controls, &frame, &mut drawn, &mut action);
        self.run_bar(ui, &says, &controls, &frame, &mut drawn, &mut action);
        let pointer = ui.ctx().pointer_interact_pos();
        let exposed = pointer.is_some_and(|pos| drawn.layers.iter().any(|(layer, rect)| rect.contains(pos) && ui.ctx().layer_id_at(pos) == Some(*layer)));
        self.keep_editor(ui.ctx(), &drawn);
        if let Some(action) = action {
            self.open_entry(action, ui.ctx());
        }
        exposed
    }

    /// Pressing a control that waits for a text editor to finish leaves the editor its keyboard
    /// focus rather than blurring it.
    fn keep_editor(&self, ctx: &egui::Context, drawn: &Drawn) {
        if self.text_focused
            && !egui::Popup::is_any_open(ctx)
            && let Some(owner) = self.last_text_focus
            && ctx.memory(|m| m.focused()).is_none_or(|id| id == owner)
            && ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_released())
            && let Some(pointer) = ctx.input(|i| i.pointer.interact_pos())
            && drawn.off.iter().any(|rect| rect.contains(pointer))
            && drawn.layers.iter().any(|(layer, _)| ctx.layer_id_at(pointer) == Some(*layer))
        {
            ctx.memory_mut(|m| m.request_focus(owner));
            ctx.options_mut(|o| o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never);
        }
    }

    /// Gives the session a `view.*` command for every panel this window has. Some arrive after the
    /// session: sharing, the MCP server and the agent are given to the app by its host.
    pub(super) fn offer_views(&mut self) {
        use nodecraft_engine::shell_view_cmds::{View, install};
        for view in View::ALL.iter().copied() {
            let here = match view {
                View::Share => self.sharing.is_some(),
                View::Comfy => cfg!(not(target_arch = "wasm32")),
                View::Providers => self.browser_providers.is_some(),
                View::Automation => self.automation.installed(),
                View::Agent => self.shell.agent.is_some(),
                _ => true,
            };
            if !here || self.shell.offered.contains(&view) {
                continue;
            }
            self.shell.offered.push(view);
            if let Err(error) = install(&mut self.session, &self.asked_views, view) {
                log::warn!("{} isn't in the palette: {}", view.id(), error.message);
            }
        }
    }
}

/// A bar's surface at `rect` and what stands in it. Returns the layer it is in.
pub(super) fn bar(ui: &egui::Ui, id: egui::Id, rect: Rect, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) -> egui::LayerId {
    // In the canvas's layer, below the bar and every panel.
    crate::theme::lift(ui.painter(), rect, t);
    let area = egui::Area::new(id).order(egui::Order::Foreground).movable(false).constrain(false).fixed_pos(rect.min).show(ui.ctx(), |ui| {
        ui.set_min_size(rect.size());
        ui.set_max_size(rect.size());
        crate::theme::paint_bar(ui.painter(), rect, t);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        add(ui);
    });
    area.response.layer_id
}

#[cfg(test)]
#[path = "shell/dock_tests.rs"]
pub(in crate::app) mod dock_tests;
#[cfg(test)]
#[path = "shell/tests.rs"]
mod tests;
#[cfg(test)]
#[path = "shell/zoom_pill_tests.rs"]
mod zoom_pill_tests;
