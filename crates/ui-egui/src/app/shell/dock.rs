//! The dock: the place at the right of the window for one panel at a time.
//!
//! The panels the bars and the project menu open share it. A newly opened one takes the place of the
//! one before, which closes as its close button would close it. In a wide window it stands beside the
//! canvas, whose free part gets narrower ([`Frame::content`](super::Frame)), so closing it gives the
//! room back; in a small one it fills what the bars and the rail leave. Dragging a panel by its header
//! takes it out, to float as `crate::floating` says, until it is docked again.
//!
//! Which panels are open stays with each of them (`queue_open`, `keys.open`, …), because commands,
//! notices and tests open them in many ways: [`NodeCraftApp::arrange_dock`] only looks at what changed.
use super::super::*;
use super::Room;
use crate::floating::{self, DockMove};

/// A panel that can stand in the dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Dockable {
    Queue,
    Comments,
    Techniques,
    Elements,
    Sheets,
    Share,
    Budgets,
    Spending,
    Versions,
    Details,
    Keys,
    #[cfg(not(target_arch = "wasm32"))]
    Comfy,
    Providers,
    Automation,
    Plugins,
    Storage,
    Settings,
    Shortcuts,
}

#[cfg(not(target_arch = "wasm32"))]
const COUNT: usize = 18;
#[cfg(target_arch = "wasm32")]
const COUNT: usize = 17;

impl Dockable {
    pub(in crate::app) const ALL: [Self; COUNT] = [
        Self::Queue,
        Self::Comments,
        Self::Techniques,
        Self::Elements,
        Self::Sheets,
        Self::Share,
        Self::Budgets,
        Self::Spending,
        Self::Versions,
        Self::Details,
        Self::Keys,
        #[cfg(not(target_arch = "wasm32"))]
        Self::Comfy,
        Self::Providers,
        Self::Automation,
        Self::Plugins,
        Self::Storage,
        Self::Settings,
        Self::Shortcuts,
    ];

    /// Its window's or its area's.
    pub(in crate::app) fn id(self) -> egui::Id {
        egui::Id::new(match self {
            Self::Queue => "nodecraft.queue",
            Self::Comments => "discussions_panel",
            Self::Techniques => "nodecraft.techniques",
            Self::Elements => "nodecraft.element_library",
            Self::Sheets => "nodecraft.sheets",
            Self::Share => "nodecraft.share",
            Self::Budgets => "nodecraft.budgets",
            Self::Spending => return crate::spending::panel_id(),
            Self::Versions => "nodecraft.versions",
            Self::Details => super::super::result_details::PANEL,
            Self::Keys => "nodecraft.keys",
            #[cfg(not(target_arch = "wasm32"))]
            Self::Comfy => "nodecraft.comfy_server",
            Self::Providers => "nodecraft.browser_providers",
            Self::Automation => "nodecraft.automation",
            Self::Plugins => "nodecraft.plugins",
            Self::Storage => "nodecraft.project_storage",
            Self::Settings => super::super::settings_panel::PANEL_ID,
            Self::Shortcuts => super::super::shortcuts::PANEL_ID,
        })
    }

    fn layer(self) -> egui::LayerId {
        if self == Self::Comments { egui::LayerId::new(egui::Order::Foreground, self.id()) } else { floating::layer(self.id()) }
    }
}

/// A flag for each of [`Dockable::ALL`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Flags([bool; COUNT]);

impl Flags {
    fn of(on: impl Fn(Dockable) -> bool) -> Self {
        Self(Dockable::ALL.map(on))
    }

    fn has(&self, panel: Dockable) -> bool {
        Dockable::ALL.iter().zip(self.0).any(|(of, on)| *of == panel && on)
    }

    fn set(&mut self, panel: Dockable, to: bool) {
        for (of, on) in Dockable::ALL.iter().zip(&mut self.0) {
            if *of == panel {
                *on = to;
            }
        }
    }
}

/// The layer a widget is in, of those drawn in this pass or the last. (`Context::read_response` is no way
/// to ask: it takes the keyboard from a widget that was clicked beside.)
fn layer_of(ctx: &egui::Context, id: egui::Id) -> Option<egui::LayerId> {
    ctx.viewport(|viewport| {
        let drawn = viewport.this_pass.widgets.get(id).or_else(|| viewport.prev_pass.widgets.get(id));
        drawn.map(|widget| widget.layer_id)
    })
}

/// Whose the dock is, and what it remembers of its panels.
#[derive(Default)]
pub(in crate::app) struct Dock {
    holder: Option<Dockable>,
    /// Those open when last looked at.
    open: Flags,
    /// Those that float, because a person dragged them out.
    loose: Flags,
    /// As wide as a person made it.
    width: Option<f32>,
    tags: bool,
    /// What had the keyboard when the panel was opened with it, and gets it back.
    opener: Option<egui::Id>,
    /// The keyboard was in the panel when it was last drawn.
    inside: bool,
}

impl Dock {
    pub(in crate::app) fn holder(&self) -> Option<Dockable> {
        self.holder
    }

    /// How wide it wants to be, while there is a panel in it.
    pub(super) fn want(&self, t: &Tokens) -> Option<f32> {
        self.holder.map(|_| self.width.unwrap_or(t.side_panel_width))
    }

    pub(super) fn keep(&mut self, before: &Self) {
        (self.loose, self.width) = (before.loose, before.width);
    }

    /// Who has the dock next: the newest of those open, else the one that has it, else any.
    fn next(&self, open: &Flags, asked: Option<Dockable>) -> Option<Dockable> {
        let can = |panel: &Dockable| open.has(*panel) && !self.loose.has(*panel);
        let new = || Dockable::ALL.into_iter().rev().find(|panel| can(panel) && !self.open.has(*panel));
        asked.filter(can).or_else(new).or_else(|| self.holder.filter(can)).or_else(|| Dockable::ALL.into_iter().find(can))
    }
}

/// Whether a window has room for the dock beside its canvas.
pub(super) fn beside(viewport: Rect, t: &Tokens) -> bool {
    viewport.width() >= t.minimap_hide_width
}

/// Where the dock is in what the bars and the rail leave of the window, and whether it stands beside
/// the canvas rather than over it.
pub(super) fn place(viewport: Rect, room: Room, content: Rect, wanted: f32, strip: f32, t: &Tokens) -> (Rect, bool) {
    let margin = room.margin(t);
    let right = (viewport.right() - margin).max(content.left());
    // Notices that found no room beside it, though never more than half of what there is.
    let strip = if strip.is_finite() { strip.min(content.height() / 2.0) } else { 0.0 };
    let bottom = (viewport.bottom() - strip.max(margin)).max(content.top());
    // The smallest windows have no rail beside it.
    let left = if room == Room::Tiny { (viewport.left() + margin).min(right) } else { content.left() };
    let all = Rect::from_min_max(Pos2::new(left, content.top()), Pos2::new(right, bottom));
    if !beside(viewport, t) {
        return (all, false);
    }
    let most = (all.width() - margin - t.dock_canvas_width).clamp(t.dock_min_width, t.dock_max_width.max(t.dock_min_width));
    let width = if wanted.is_finite() { wanted.clamp(t.dock_min_width, most) } else { t.side_panel_width.min(most) };
    (all.with_min_x((right - width).max(all.left())), true)
}

impl NodeCraftApp {
    /// Whether `panel` is open, where it can be.
    pub(in crate::app) fn dockable_open(&self, panel: Dockable) -> bool {
        match panel {
            Dockable::Queue => self.queue_open && self.runs.is_some(),
            Dockable::Comments => self.comments.open && !self.on_sheet(),
            Dockable::Techniques => self.library.open,
            Dockable::Elements => self.element_library.open,
            Dockable::Sheets => self.sheet.open,
            Dockable::Share => self.sharing.as_ref().is_some_and(|sharing| sharing.panel.open),
            Dockable::Budgets => self.budgets.open,
            Dockable::Spending => self.spending.open(),
            Dockable::Versions => self.versions.open,
            Dockable::Details => self.details.open,
            Dockable::Keys => self.keys.open,
            #[cfg(not(target_arch = "wasm32"))]
            Dockable::Comfy => self.comfy_server.open,
            Dockable::Providers => self.browser_providers.as_ref().is_some_and(|providers| providers.open),
            Dockable::Automation => self.automation.open && self.automation.installed(),
            Dockable::Plugins => self.plugin_panel.open,
            Dockable::Storage => self.project_storage.open,
            Dockable::Settings => self.settings.open,
            Dockable::Shortcuts => self.shortcuts_open,
        }
    }

    /// Closes `panel` as its close button does. What it kept to itself, a draft or a key being typed,
    /// it keeps or forgets by its own rule.
    pub(in crate::app) fn close_dockable(&mut self, panel: Dockable) {
        match panel {
            Dockable::Queue => self.queue_open = false,
            Dockable::Comments => self.comments.close(),
            Dockable::Techniques => self.library.open = false,
            Dockable::Elements => self.element_library.open = false,
            Dockable::Sheets => self.sheet.open = false,
            Dockable::Share => {
                if let Some(sharing) = &mut self.sharing {
                    sharing.panel.open = false;
                }
            }
            Dockable::Budgets => self.budgets.open = false,
            Dockable::Spending => self.spending.close(),
            Dockable::Versions => self.versions.open = false,
            Dockable::Details => self.details.open = false,
            Dockable::Keys => self.keys.open = false,
            #[cfg(not(target_arch = "wasm32"))]
            Dockable::Comfy => self.comfy_server.open = false,
            Dockable::Providers => {
                if let Some(providers) = &mut self.browser_providers {
                    providers.open = false;
                }
            }
            Dockable::Automation => self.automation.open = false,
            Dockable::Plugins => self.plugin_panel.open = false,
            Dockable::Storage => self.project_storage.open = false,
            Dockable::Settings => self.settings.open = false,
            Dockable::Shortcuts => self.shortcuts_open = false,
        }
    }

    /// Makes room for a panel that floats and is opened from one in the dock: where the dock has all of
    /// the window, the later one stays, as with the tag filter.
    pub(in crate::app) fn leave_filled_dock(&mut self) {
        if !beside(self.viewport, self.theme.tokens()) {
            let open = Flags::of(|panel| self.dockable_open(panel) && !self.shell.dock.loose.has(panel));
            Dockable::ALL.into_iter().filter(|panel| open.has(*panel)).for_each(|panel| self.close_dockable(panel));
        }
    }

    /// Gives the dock to the panel that was opened last. Call it before anything asks where the pieces
    /// of the window are, and again before the panels are drawn, for what was opened in between.
    pub(in crate::app) fn arrange_dock(&mut self, ctx: &egui::Context) {
        let t = self.theme.tokens();
        let beside = beside(self.viewport, t);
        let mut asked = None;
        match floating::take_dock_move(ctx) {
            Some(DockMove::Width(width)) if width.is_finite() => self.shell.dock.width = Some(width.clamp(t.dock_min_width, t.dock_max_width)),
            Some(DockMove::Undock(id)) => {
                self.shell.dock.holder.filter(|panel| panel.id() == id).into_iter().for_each(|panel| self.shell.dock.loose.set(panel, true))
            }
            Some(DockMove::Dock(id)) => {
                asked = Dockable::ALL.into_iter().find(|panel| panel.id() == id);
                asked.into_iter().for_each(|panel| self.shell.dock.loose.set(panel, false));
            }
            _ => {}
        }
        let open = Flags::of(|panel| self.dockable_open(panel));
        if !beside {
            // There is no room to float over: one opened here fills the window like any other.
            for panel in Dockable::ALL.into_iter().filter(|panel| open.has(*panel) && !self.shell.dock.open.has(*panel)) {
                self.shell.dock.loose.set(panel, false);
            }
        }
        let before = self.shell.dock.holder;
        let mut next = self.shell.dock.next(&open, asked);
        let loose = self.shell.dock.loose;
        for panel in Dockable::ALL.into_iter().filter(|panel| open.has(*panel) && Some(*panel) != next && !loose.has(*panel)) {
            self.close_dockable(panel);
        }
        // Where the dock fills the window the tag filter has no place beside it: the later one stays.
        let tags = self.tag_filter.open && !self.on_sheet();
        if !beside && tags && next.is_some() {
            if !self.shell.dock.tags {
                next.take().into_iter().for_each(|panel| self.close_dockable(panel));
            } else {
                self.tag_filter.open = false;
                self.tag_filter.cancel_navigation();
                self.tag_focus_pending = false;
            }
        }
        self.shell.dock.tags = self.tag_filter.open && !self.on_sheet();
        self.shell.dock.open = Flags::of(|panel| self.dockable_open(panel));
        if next == before {
            return;
        }
        self.shell.dock.holder = next;
        self.dock_focus(ctx, before, next);
        ctx.request_repaint();
    }

    /// The keyboard goes into a panel opened with it, and back to where it was once that closes. A panel
    /// opened with the pointer, or by a command from elsewhere, leaves it alone.
    fn dock_focus(&mut self, ctx: &egui::Context, before: Option<Dockable>, next: Option<Dockable>) {
        let focused = ctx.memory(|m| m.focused());
        let Some(panel) = next else {
            let dock = &mut self.shell.dock;
            let within = before.is_some_and(|panel| focused.is_none_or(|id| layer_of(ctx, id).is_none_or(|layer| layer == panel.layer())));
            // Taken out of the dock it is still open, and keeps it.
            let gone = before.is_some_and(|panel| !dock.open.has(panel));
            // Behind a question about a run nothing is drawn that could take it.
            if std::mem::take(&mut dock.inside) && within && gone && self.run_confirm.is_none() {
                let there = |id: &egui::Id| layer_of(ctx, *id).is_some();
                if let Some(id) = dock.opener.take().filter(there).or(self.shell.file) {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
            }
            return;
        };
        let writing = canvas::text_input_focused(ctx);
        // The palette closes as it opens the panel, and takes its focus with it.
        let palette = focused.is_none() && self.last_text_focus == Some(Palette::query_id());
        if palette || (focused.is_some() && !writing) {
            // In place of another panel, the way back is still the first one's.
            let inside = before.is_some() && std::mem::take(&mut self.shell.dock.inside);
            if !inside {
                self.shell.dock.opener = focused;
            }
            floating::focus_header(ctx, panel.id(), focused);
        } else {
            self.shell.dock.opener = None;
        }
    }

    /// Notes whether the keyboard is in the docked panel. Call it once that is drawn.
    pub(in crate::app) fn dock_drawn(&mut self, ctx: &egui::Context) {
        let layer = ctx.memory(|m| m.focused()).and_then(|id| layer_of(ctx, id));
        self.shell.dock.inside = self.shell.dock.holder.is_some_and(|panel| layer == Some(panel.layer()));
    }
}
