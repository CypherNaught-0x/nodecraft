//! Floating panels (#957): one rule for how every panel over the canvas moves, resizes, clamps
//! and stacks. `docs/ui-design.md` ("Overlays and stacking") states the rule and lists each
//! overlay against it.
//!
//! Every floating panel is an `egui::Window` built by [`panel`]: moved by its header, resized by
//! its right and bottom edges and corner, kept inside the panel area (re-clamped every frame, so a smaller window
//! pulls it back in), drawn in [`PANEL_ORDER`] under menus, popups and notices, and brought to
//! the front when it opens or is pressed. Where panels sit, how big they are and which is in front
//! is view state held in egui's memory; none of it is a document change.
//!
//! The rule for dialogs (#1116): a *question* the person answers before continuing is a
//! [`question`] (an `egui::Modal`: Enter takes the primary action, Escape cancels); a *tool* the
//! person works alongside is a [`panel`], or [`pinned`] for the fixed Shared parameters panel.
//! This module is the only place that builds an `egui::Window`.
//!
//! One panel at a time is *docked* ([`Dock`]): it fills a place at the right of the window instead of
//! floating, can be made wider at its left edge, and floats once its header is dragged away. Which one
//! it is, and where its place is, the shell decides (`app/shell/dock.rs`); this module draws it.
use egui::{Align2, Context, Id, Pos2, Rect, Vec2};

use crate::controls;
use crate::icons::Icon;
use crate::stock::StockUi as _;
use crate::theme::Tokens;
use crate::type_roles::Role;

/// The layer every floating panel draws in. Menus, popups, dialogs and notices use
/// `Order::Foreground` (or above), so they always sit over panels; the canvas is below.
pub const PANEL_ORDER: egui::Order = egui::Order::Middle;

/// Where a panel first opens, relative to the shell's [`Bounds::home`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Home {
    /// The dock, or, floating, its top-right corner at `home`: the panels the bars and menus open.
    RightTop,
    /// Its top-right corner at `home`, never in the dock: a wide tool used beside its card.
    Beside,
    /// Its top edge centred in the panel area at `home`'s height: viewers and reviews.
    CenterTop,
}

/// Where floating panels may sit this frame, published by the shell once per frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    /// Panels stay inside this: the window below the bars.
    pub area: Rect,
    /// The top-right corner of a panel opened at [`Home::RightTop`]: below the row and search,
    /// left of an open discussion panel, so it never covers the control that opened it.
    pub home: Pos2,
    /// How tall a panel opens at most: down to the minimap, which is drawn over panels and would
    /// take the clicks meant for what is under it. A person can still make a panel taller.
    pub opens: f32,
    /// How tall the area is without what only takes some of it for a while: open search, a bar for
    /// several cards, notices. How much room a panel's own parts take goes by this.
    pub window: f32,
    /// What stands in a corner of the area over everything else: the zoom pill with the map, or in the
    /// smallest windows the button that adds a node. Panels may cover it; what a card opens keeps clear.
    pub corner: Option<Rect>,
}

fn bounds_id() -> Id {
    Id::new("nodecraft.floating.bounds")
}

fn shown_id() -> Id {
    Id::new("nodecraft.floating.shown")
}

/// Publishes this frame's panel area. Call before drawing any panel.
pub fn set_bounds(ctx: &Context, bounds: Bounds) {
    ctx.data_mut(|data| data.insert_temp(bounds_id(), bounds));
}

/// Says whether the window's bottom is lent to notices for now ([`Bounds::area`] ends above them). egui
/// keeps a panel as low as it once had to be, so afterwards each gets its height back.
pub fn set_lent(ctx: &Context, lent: bool) {
    ctx.data_mut(|data| data.insert_temp(bounds_id().with("lent"), lent));
}

/// The place at the right of the window for one panel, and whose it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dock {
    pub id: Id,
    pub rect: Rect,
    /// It stands beside the canvas, so it can be made wider and dragged away. In a small window it
    /// fills what the bars leave.
    pub beside: bool,
}

/// What a person did with the dock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DockMove {
    /// Dragged this panel out of it by its header.
    Undock(Id),
    /// Put this floating panel into it.
    Dock(Id),
    /// Dragged its edge, to this width.
    Width(f32),
}

fn dock_id() -> Id {
    Id::new("nodecraft.floating.dock")
}

/// Publishes whose the dock is this frame, if anyone's.
pub fn set_dock(ctx: &Context, dock: Option<Dock>) {
    ctx.data_mut(|data| data.insert_temp(dock_id(), dock));
}

/// The dock, `None` in a host that has none.
fn dock(ctx: &Context) -> Option<Option<Dock>> {
    ctx.data(|data| data.get_temp::<Option<Dock>>(dock_id()))
}

fn docked(ctx: &Context, id: Id) -> Option<Dock> {
    let dock = dock(ctx).flatten().filter(|dock| dock.id == id)?;
    raised(ctx, id).is_none().then_some(dock)
}

fn raised_id() -> Id {
    Id::new("nodecraft.floating.raised")
}

/// From now on `panel` is drawn over the `form` that has the whole window, and alone can be used: the
/// form is a question to egui, which lies over every panel. `None`: no panel is.
pub fn raise(ctx: &Context, panel: Option<(Id, egui::LayerId)>) {
    ctx.data_mut(|data| data.insert_temp(raised_id(), panel));
}

/// The form that panel `id` is drawn over.
fn raised(ctx: &Context, id: Id) -> Option<egui::LayerId> {
    ctx.data(|data| data.get_temp::<Option<(Id, egui::LayerId)>>(raised_id())).flatten().filter(|(panel, _)| *panel == id).map(|(_, form)| form)
}

/// Keeps a raised panel over its form, which egui brings to the front when it is pressed, and the
/// keyboard in the panel.
fn stay_raised(ctx: &Context, id: Id, form: egui::LayerId) {
    let layer = drawn_in(ctx, id);
    let order: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
    let height = |layer: egui::LayerId| order.iter().position(|shown| *shown == layer);
    if height(layer) < height(form) {
        ctx.move_to_top(layer);
        ctx.request_repaint();
    }
    ctx.memory_mut(|m| m.set_modal_layer(layer));
}

/// Whether `ui` is in the docked panel, which is as tall as its place whatever it holds.
pub(crate) fn in_dock(ui: &egui::Ui) -> bool {
    docked(ui.ctx(), ui.layer_id().id).is_some()
}

/// Whether a docked panel has all the room below the bars.
pub fn filled(ctx: &Context) -> bool {
    dock(ctx).flatten().is_some_and(|dock| !dock.beside)
}

/// What was done with the dock since this was last asked.
pub fn take_dock_move(ctx: &Context) -> Option<DockMove> {
    ctx.data_mut(|data| data.remove_temp::<Option<DockMove>>(dock_id())).flatten()
}

fn dock_move(ctx: &Context, moved: DockMove) {
    ctx.data_mut(|data| data.insert_temp(dock_id(), Some(moved)));
    ctx.request_repaint();
}

/// Gives the keyboard to panel `id`'s close button when it is next drawn, unless something other than
/// `from` has taken it by then.
pub fn focus_header(ctx: &Context, id: Id, from: Option<Id>) {
    ctx.data_mut(|data| data.insert_temp(id.with("nodecraft.floating.focus"), from));
}

fn take_focus(id: Id, close: &egui::Response) {
    let ctx = &close.ctx;
    if let Some(from) = ctx.data_mut(|data| data.remove_temp::<Option<Id>>(id.with("nodecraft.floating.focus")))
        && ctx.memory(|m| m.focused()).is_none_or(|focused| Some(focused) == from)
    {
        close.request_focus();
    }
}

/// The left edge of the docked panel `ui` is in, which makes it wider or narrower.
pub(crate) fn dock_edge(ui: &egui::Ui, t: &Tokens) {
    let Some(dock) = docked(ui.ctx(), ui.layer_id().id).filter(|dock| dock.beside) else { return };
    let strip = dock.rect.with_max_x(dock.rect.left() + t.space_xs * 1.5);
    let response = ui.interact(strip, dock.id.with("nodecraft.floating.edge"), egui::Sense::drag());
    let response = response.on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
    if response.dragged()
        && let Some(pointer) = response.interact_pointer_pos().filter(|pos| pos.is_finite())
    {
        dock_move(ui.ctx(), DockMove::Width(dock.rect.right() - pointer.x));
    }
}

/// This frame's panel area; a host that never published one gets the whole window.
pub fn bounds(ctx: &Context, t: &Tokens) -> Bounds {
    ctx.data(|data| data.get_temp::<Bounds>(bounds_id())).unwrap_or_else(|| {
        let area = ctx.content_rect();
        Bounds {
            area,
            home: area.right_top() + Vec2::new(-t.navigation_margin, t.navigation_margin),
            opens: area.height(),
            window: area.height(),
            corner: None,
        }
    })
}

/// The layer a floating panel with this id draws in.
pub fn layer(id: Id) -> egui::LayerId {
    egui::LayerId::new(PANEL_ORDER, id)
}

/// The same as it is now: a panel over a form is above the others.
pub fn drawn_in(ctx: &Context, id: Id) -> egui::LayerId {
    if raised(ctx, id).is_some() { egui::LayerId::new(egui::Order::Foreground, id) } else { layer(id) }
}

/// The panels drawn recently, with the pass each was last drawn in.
type Shown = Vec<(Id, u64)>;

/// The panels drawn in this or the previous pass, with their rectangles (#959 tests).
#[cfg(test)]
pub fn shown(ctx: &Context) -> Vec<(Id, egui::Rect)> {
    drawn_since(ctx, ctx.cumulative_pass_nr().saturating_sub(1))
}

fn drawn_since(ctx: &Context, pass: u64) -> Vec<(Id, egui::Rect)> {
    let shown: Shown = ctx.data(|data| data.get_temp::<Shown>(shown_id())).unwrap_or_default();
    shown.into_iter().filter(|(_, at)| *at >= pass).filter_map(|(id, _)| egui::AreaState::load(ctx, id).map(|state| (id, state.rect()))).collect()
}

/// Whether a panel lies over or under `rect`. Ask after this pass drew its panels, or `before` it
/// did, which asks about the pass before.
pub fn reaches(ctx: &Context, rect: Rect, before: bool) -> bool {
    let pass = ctx.cumulative_pass_nr();
    drawn_since(ctx, if before { pass.saturating_sub(1) } else { pass }).iter().any(|(_, panel)| panel.intersect(rect).is_positive())
}

/// Where the panels are that were drawn in this pass or the one before.
pub fn open_panels(ctx: &Context) -> Vec<Rect> {
    drawn_since(ctx, ctx.cumulative_pass_nr().saturating_sub(1)).into_iter().map(|(_, rect)| rect).filter(|rect| rect.is_positive()).collect()
}

/// Whether nothing of panel `id` is in sight, as it was last drawn: another panel lies over all of it, or
/// one that is docked where the dock has all the room.
pub fn covered(ctx: &Context, id: Id) -> bool {
    let Some(rect) = egui::AreaState::load(ctx, id).map(|state| state.rect()) else { return false };
    let order: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
    let height = |id: Id| order.iter().position(|shown| *shown == layer(id));
    let hides = |(other, over): &(Id, Rect)| over.contains_rect(rect) || docked(ctx, *other).is_some_and(|dock| !dock.beside);
    drawn_since(ctx, ctx.cumulative_pass_nr().saturating_sub(1)).iter().any(|other| other.0 != id && height(other.0) > height(id) && hides(other))
}

/// Records a fixed surface drawn in the panel layer this pass (the Shared parameters panel), so
/// a panel opening over it steps below its header like it does for any open panel.
pub fn occupy(ctx: &Context, id: Id) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|data| {
        let shown = data.get_temp_mut_or_default::<Shown>(shown_id());
        shown.retain(|(shown, at)| *shown != id && at.saturating_add(1) >= pass);
        shown.push((id, pass));
    });
}

/// Says that this panel gives way to another one, which then opens where it likes and not below
/// the header of the one that is gone.
pub fn gives_way(ctx: &Context, id: Id) {
    ctx.data_mut(|data| data.get_temp_mut_or_default::<Shown>(shown_id()).retain(|(shown, _)| *shown != id));
}

fn header_id(id: Id) -> Id {
    id.with("nodecraft.floating.header")
}

fn footer_height_id(id: Id) -> Id {
    id.with("nodecraft.floating.footer_height")
}

/// From top to bottom where the controls of panel `id`'s footer are, when it has one below its body.
#[cfg(test)]
pub fn footer_row(ctx: &Context, id: Id) -> Option<egui::Rangef> {
    ctx.data(|data| data.get_temp::<(f32, f32)>(footer_height_id(id).with("row"))).map(|(top, bottom)| egui::Rangef::new(top, bottom))
}

fn header_height_id(id: Id) -> Id {
    id.with("nodecraft.floating.header_height")
}

/// The height a panel's body can take without the panel leaving the floating panel area: the
/// area's height less what sits above the body (the measured gap from the panel's top edge to its
/// content: stroke, title and top padding; the cascade token until measured) and below it (the
/// bottom padding and stroke). Never negative.
pub fn body_room(ctx: &Context, id: Id, t: &Tokens) -> f32 {
    let above = ctx.data(|data| data.get_temp::<f32>(header_height_id(id))).filter(|height| height.is_finite()).unwrap_or(t.panel_cascade);
    (place(ctx, id, t).height() - above - padding(ctx, t) - t.stroke_hairline).max(0.0)
}

/// The widest a panel's body can be without the panel leaving the floating panel area: the area's
/// width less the panel's padding and stroke on both sides. Never negative.
pub fn body_width(ctx: &Context, t: &Tokens) -> f32 {
    (bounds(ctx, t).area.width() - (padding(ctx, t) + t.stroke_hairline) * 2.0).max(0.0)
}

/// Where panel `id` may be: in its dock, or anywhere in the panel area.
fn place(ctx: &Context, id: Id, t: &Tokens) -> Rect {
    docked(ctx, id).map_or_else(|| bounds(ctx, t).area, |dock| dock.rect)
}

/// Whether a small window, or a much enlarged interface, leaves a panel so little height that its
/// content needs the room of the margins and of a tall header. The window alone decides: a panel looks
/// the same with a notice below it.
fn small(ctx: &Context, t: &Tokens) -> bool {
    bounds(ctx, t).window < t.card_width
}

/// Whether a panel has the height for content that fits itself to it, a list below its own controls.
/// Without it all of the body scrolls.
pub fn roomy(ctx: &Context, t: &Tokens) -> bool {
    bounds(ctx, t).area.height() >= t.card_width
}

/// Whether what panel `id` has in its footer stays in sight below its body: as long as that keeps the
/// height of one row.
pub fn has_footer(ctx: &Context, id: Id, t: &Tokens) -> bool {
    let footer = ctx.data(|data| data.get_temp::<f32>(footer_height_id(id))).unwrap_or(t.control_height + footer_margin(ctx, t) * 2.0);
    let rest = header_height(ctx, t) + t.stroke_hairline * 4.0 + body_gap(ctx, t) * 2.0 + footer;
    place(ctx, id, t).height() - rest >= t.control_height
}

/// How much of [`body_room`] the footer of panel `id` takes, whose content fits itself to the rest. None
/// in a window too short for one ([`roomy`]).
pub fn footer_room(ctx: &Context, id: Id, t: &Tokens) -> f32 {
    let footer = ctx.data(|data| data.get_temp::<f32>(footer_height_id(id))).unwrap_or(t.bar_height * 2.0);
    if roomy(ctx, t) { footer + body_gap(ctx, t) } else { 0.0 }
}

/// The room between a panel's edge and its content, left and right. What is drawn there has to be the
/// panel's own: a line across it, or the bar of a list.
pub fn margin(ctx: &Context, t: &Tokens) -> f32 {
    padding(ctx, t)
}

/// A line across the whole panel, below what is above it.
pub fn rule(ui: &mut egui::Ui, t: &Tokens) {
    divider(ui, ui.cursor().top(), t);
    ui.add_space(t.stroke_hairline);
}

/// The margin inside a panel, left, right and below. Its header reaches up to the top edge.
fn padding(ctx: &Context, t: &Tokens) -> f32 {
    if small(ctx, t) { t.space_s } else { t.card_padding }
}

/// How tall a panel's header is, without its divider.
fn header_height(ctx: &Context, t: &Tokens) -> f32 {
    if small(ctx, t) { t.control_height } else { t.bar_height }
}

/// Above and below the controls of a panel's footer.
fn footer_margin(ctx: &Context, t: &Tokens) -> f32 {
    if small(ctx, t) { t.space_xs / 2.0 } else { t.space_s }
}

/// Between a panel's body and the lines above and below it.
fn body_gap(ctx: &Context, t: &Tokens) -> f32 {
    padding(ctx, t).min(t.space_m)
}

/// The frame of a panel. Its footer, or what scrolls in it, reaches down to the bottom edge.
fn frame(ctx: &Context, t: &Tokens) -> egui::Frame {
    let mut margin = egui::Margin::from(padding(ctx, t));
    margin.top = 0;
    margin.bottom = 0;
    crate::theme::panel_frame(t).inner_margin(margin)
}

/// How tall a docked panel would be if it floated.
fn natural_id(id: Id) -> Id {
    id.with("nodecraft.floating.natural")
}

fn moved_id(id: Id) -> Id {
    id.with("nodecraft.floating.moved")
}

/// A floating panel: an `egui::Window` whose position, layer, movement, resizing and clamping
/// come from this module. Callers add only `.open(..)`, sizes and content.
#[must_use = "a panel is drawn by `show`"]
pub struct Panel<'open> {
    window: egui::Window<'open>,
    id: Id,
    title: String,
    hint: String,
    open: Option<&'open mut bool>,
    toggle: Option<Toggle<'open>>,
    vscroll: bool,
    opens: f32,
    dock: Option<Dock>,
    /// It floats, but could be docked.
    docks: bool,
    t: Tokens,
}

/// What a panel holds, or its footer.
type Add<'a> = Box<dyn FnOnce(&mut egui::Ui) + 'a>;

/// A button in a panel's header that shows or hides something in the panel.
struct Toggle<'open> {
    icon: Icon,
    name: &'open str,
    on: &'open mut bool,
}

impl<'open> Panel<'open> {
    /// Shows the header's close button and closes by clearing `open`; a panel whose `open` is
    /// false isn't drawn.
    pub fn open(mut self, open: &'open mut bool) -> Self {
        self.open = Some(open);
        self
    }

    /// A few quiet words beside the title: how many, or what about.
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    /// An icon left of the close button that turns `on` on and off, such as the details of a list.
    pub fn toggle(mut self, icon: Icon, name: &'open str, on: &'open mut bool) -> Self {
        self.toggle = Some(Toggle { icon, name, on });
        self
    }

    pub fn default_width(mut self, width: f32) -> Self {
        self.window = self.window.default_width(width);
        self
    }

    /// How tall it opens: less where the map would cover its end ([`Bounds::opens`]).
    pub fn default_height(mut self, height: f32) -> Self {
        self.window = self.window.default_height(height.min(self.opens));
        self
    }

    /// The tallest the panel may be, so it can open below the control that opened it.
    pub fn max_height(mut self, height: f32) -> Self {
        if height.is_finite() && height > 0.0 && self.dock.is_none() {
            self.window = self.window.max_height(height);
        }
        self
    }

    /// Whether the body, below the header, scrolls when it is taller than the room the panel has.
    /// It does unless told: turn it off only for content that fits itself to that room, which then
    /// ends at the line above the footer, or at the panel's edge without one. In a window too short for such
    /// content ([`roomy`]) it has no footer, and has to say itself what that would.
    pub fn vscroll(mut self, vscroll: bool) -> Self {
        self.vscroll = vscroll;
        self
    }

    pub fn show<R>(self, ctx: &Context, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> Option<egui::InnerResponse<Option<R>>> {
        self.draw(ctx, add_contents, None::<fn(&mut egui::Ui)>)
    }

    /// [`show`](Self::show) with a row that stays below the body while that scrolls, laid out from
    /// the right: what is added first stands far right, where a main button does. In a window too
    /// short for it, it is the last thing in the body instead.
    pub fn show_with_footer<R>(
        self,
        ctx: &Context,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
        add_footer: impl FnOnce(&mut egui::Ui),
    ) -> Option<egui::InnerResponse<Option<R>>> {
        self.draw(ctx, add_contents, Some(add_footer))
    }

    /// [`show`](Self::show), or [`show_with_footer`](Self::show_with_footer) while there is one.
    pub fn show_with<R>(
        self,
        ctx: &Context,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
        add_footer: Option<impl FnOnce(&mut egui::Ui)>,
    ) -> Option<egui::InnerResponse<Option<R>>> {
        self.draw(ctx, add_contents, add_footer)
    }

    fn draw<R>(
        self,
        ctx: &Context,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
        add_footer: Option<impl FnOnce(&mut egui::Ui)>,
    ) -> Option<egui::InnerResponse<Option<R>>> {
        let mut added = None;
        let footer = add_footer.map(|add| Box::new(add) as Add<'_>);
        let shown = self.lay(ctx, Box::new(|ui| added = Some(add_contents(ui))), footer)?;
        Some(egui::InnerResponse::new(added, shown))
    }

    /// All of a panel but what it holds: once for every panel, or the browser would load a copy for each.
    fn lay(self, ctx: &Context, add_contents: Add<'_>, add_footer: Option<Add<'_>>) -> Option<egui::Response> {
        let Panel { window, id, title, hint, open, mut toggle, vscroll, opens: _, dock, docks, t } = self;
        if open.as_deref() == Some(&false) {
            return None;
        }
        let area = bounds(ctx, &t).area;
        let fits = if vscroll { has_footer(ctx, id, &t) } else { roomy(ctx, &t) };
        let (below, inside) = if fits { (add_footer, None) } else { (None, add_footer.filter(|_| vscroll)) };
        let body_gap = body_gap(ctx, &t);
        let mut close = false;
        let mut natural = 0.0_f32;
        let (height, gave) = (id.with("nodecraft.floating.height"), id.with("nodecraft.floating.gave"));
        let lent = ctx.data(|data| data.get_temp::<bool>(bounds_id().with("lent"))).unwrap_or(false);
        let before = ctx.data(|data| data.get_temp::<f32>(height).filter(|_| data.get_temp::<bool>(gave) == Some(true)));
        ctx.data_mut(|data| data.insert_temp(gave, lent));
        let window = match before {
            Some(before) if !lent && dock.is_none() => window.min_height((before + t.stroke_hairline * 2.0).min(area.height())),
            _ => window,
        };
        let content = |ui: &mut egui::Ui| {
            if !lent && dock.is_none() {
                let full = ui.max_rect().height();
                ui.ctx().data_mut(|data| data.insert_temp(height, full));
            }
            close = panel_header(ui, id, [&title, &hint], toggle.as_mut(), open.is_some(), docks, &t);
            let add_all = |ui: &mut egui::Ui| {
                add_contents(ui);
                if let Some(add_footer) = inside {
                    ui.add_space(t.space_m);
                    let height = from_the_right(ui, &t, add_footer) + footer_margin(ui.ctx(), &t) * 2.0 + t.stroke_hairline;
                    // It may fit below the body again.
                    ui.ctx().data_mut(|data| data.insert_temp(footer_height_id(id), height));
                }
            };
            let Some(add_footer) = below else {
                if vscroll {
                    return to_the_end(ui, &t, add_all);
                }
                // Words that end at the content's edge don't touch the bar of a list in it.
                ui.spacing_mut().scroll.floating_allocated_width = t.space_m;
                return add_all(ui);
            };
            // Until it is measured, as tall as with two lines of words: egui keeps a panel as tall as
            // its content once was, so with too little it would stay lower than where it may open to.
            let footer = ui.ctx().data(|data| data.get_temp::<f32>(footer_height_id(id))).unwrap_or(t.bar_height * 2.0);
            let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
            let room = (ui.available_height() - footer - body_gap).max(t.control_height);
            let fill = |ui: &mut egui::Ui| {
                ui.spacing_mut().item_spacing.y = gap;
                add_all(ui)
            };
            if vscroll {
                scrolled(ui, room, &t, fill);
                ui.add_space(body_gap);
            } else {
                // Content that fits itself to the room ends at the line above the footer.
                let size = Vec2::new(ui.available_width(), room + body_gap);
                ui.allocate_ui(size, |ui| {
                    ui.spacing_mut().scroll.floating_allocated_width = t.space_m;
                    fill(ui);
                });
            }
            if dock.is_some() {
                natural = ui.min_rect().height() + footer;
                // At the end of the place it fills, not below the last row.
                ui.add_space((ui.available_height() - footer).max(0.0));
            }
            #[cfg(test)]
            let (margin, top) = (footer_margin(ui.ctx(), &t), ui.cursor().top() + t.stroke_hairline);
            let height = footer_below(ui, &t, add_footer);
            if dock.is_some() && (height - footer).abs() > 0.5 {
                ui.ctx().request_repaint();
            }
            #[cfg(test)]
            ui.ctx().data_mut(|data| data.insert_temp(footer_height_id(id).with("row"), (top + margin, ui.cursor().top() - margin)));
            if height.is_finite() {
                ui.ctx().data_mut(|data| data.insert_temp(footer_height_id(id), height));
            }
        };
        let shown = window.show(ctx, |ui| {
            if dock.is_none() {
                return content(ui);
            }
            // It has the size of its place whatever it holds.
            let room = ui.max_rect();
            let mut place = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(*ui.layout()));
            content(&mut place);
            dock_edge(&place, &t);
            ui.advance_cursor_after_rect(room);
        });
        if let Some(dock) = dock {
            let natural = if natural > 0.0 { natural } else { dock.rect.height() / 2.0 };
            ctx.data_mut(|data| data.insert_temp(natural_id(id), natural));
        }
        if close && let Some(open) = open {
            *open = false;
            ctx.request_repaint();
        }
        if let Some(form) = raised(ctx, id) {
            stay_raised(ctx, id, form);
        }
        shown.map(|shown| shown.response)
    }
}

/// A panel's body, scrolling when it is taller than `height`. It reaches to the panel's edge, so that
/// the bar has the margin beside the content for itself: the content is as wide with it as without,
/// and ends where the header and the footer do.
pub(crate) fn scrolled<R>(ui: &mut egui::Ui, height: f32, t: &Tokens, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    scrolling(ui, height, 0.0, t, add)
}

/// What is left of a panel without a footer, [`scrolled`]: it reaches to the panel's bottom edge, and the
/// room there is below the last of it, not a strip that cuts it off.
pub(crate) fn to_the_end<R>(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let below = padding(ui.ctx(), t);
    scrolling(ui, f32::INFINITY, below, t, add)
}

fn scrolling<R>(ui: &mut egui::Ui, height: f32, below: f32, t: &Tokens, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let margin = padding(ui.ctx(), t);
    let mut room = ui.available_rect_before_wrap();
    room.max.x += margin;
    let mut beside = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(*ui.layout()));
    let inside = ui.spacing().scroll;
    let scroll = &mut beside.spacing_mut().scroll;
    scroll.floating_allocated_width = 0.0;
    // egui would fade to the panel's edge, over its round corner.
    let fade = std::mem::replace(&mut scroll.fade.strength, 0.0);
    // Under the pointer it widens as far as the margin has room.
    scroll.bar_width = scroll.bar_width.min(margin - scroll.bar_inner_margin - scroll.bar_outer_margin).max(scroll.floating_width);
    // A row of it at least, where egui would keep 64 points and leave the window with them.
    let list = egui::ScrollArea::vertical().max_height(height).min_scrolled_height(t.icon_button_height);
    let mut list = list.content_margin(egui::Margin { right: margin as i8, bottom: below as i8, ..egui::Margin::ZERO });
    if below > 0.0 {
        // The bar stays clear of the panel's round corner.
        list = list.scroll_bar_rect(room.with_max_y((room.bottom() - f32::from(t.panel_radius)).max(room.top())));
    }
    let shown = list.show(&mut beside, |ui| {
        // A list with a bar of its own keeps its words off it.
        ui.spacing_mut().scroll = egui::style::ScrollStyle { floating_allocated_width: t.space_m, ..inside };
        add(ui)
    });
    let taken = beside.min_rect();
    let words = shown.inner_rect.intersect(taken).with_max_x(room.right() - margin);
    fade_out(ui, words, shown.state.offset.y, shown.content_size.y - shown.inner_rect.height(), fade);
    ui.allocate_rect(Rect::from_min_max(taken.min, Pos2::new((taken.right() - margin).max(taken.left()), taken.bottom())), egui::Sense::hover());
    shown.inner
}

/// Fades what scrolled `past` the top of `rect` and what goes on `beyond` its height, as egui does.
fn fade_out(ui: &egui::Ui, rect: Rect, past: f32, beyond: f32, strength: f32) {
    let (size, ground) = (ui.spacing().scroll.fade.size, ui.stack().bg_color());
    let ends = [
        (past, rect.with_max_y(rect.top() + size), egui::Direction::TopDown),
        (beyond - past, rect.with_min_y(rect.bottom() - size), egui::Direction::BottomUp),
    ];
    for (hidden, rect, direction) in ends {
        let shown = (hidden / size).clamp(0.0, 1.0) * strength;
        if shown > 0.0 && rect.is_positive() {
            ui.painter().add(egui::Shape::gradient_rect(rect, direction, [ground.gamma_multiply(shown), egui::Color32::TRANSPARENT]));
        }
    }
}

/// A panel's footer: a line, and below it a row of controls, the first far right. Returns how tall it is.
fn footer_below(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) -> f32 {
    let (edge, margin) = (ui.cursor().top(), footer_margin(ui.ctx(), t));
    divider(ui, edge, t);
    ui.add_space(t.stroke_hairline + margin);
    from_the_right(ui, t, add);
    ui.add_space(margin);
    ui.cursor().top() - edge
}

/// A panel that is part of the window, as Comments is: the same edges, header and footer as a
/// [`panel`] in `rect`, which is as large as it gets. `close` names its close button. Its footer is
/// there while `footer` is; in a window too short for one, that ends what scrolls. Returns whether it
/// was closed.
pub(crate) fn fixed(
    ui: &mut egui::Ui,
    rect: Rect,
    [title, close]: [&str; 2],
    t: &Tokens,
    add: impl FnOnce(&mut egui::Ui),
    footer: Option<impl FnOnce(&mut egui::Ui)>,
) -> bool {
    let margin = padding(ui.ctx(), t);
    let gap = body_gap(ui.ctx(), t);
    let shown = frame(ui.ctx(), t).show(ui, |ui| {
        ui.set_width((rect.width() - (margin + t.stroke_hairline) * 2.0).max(1.0));
        ui.set_max_height((rect.height() - t.stroke_hairline * 2.0).max(1.0));
        let top = ui.cursor().top();
        let row = header_row(ui, [title, ""], 1, t);
        ui.interact(row, ui.id().with(title), egui::Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title));
        let side = t.card_row_height;
        let right = row.right() + (side - t.icon_size) / 2.0;
        let place = Rect::from_center_size(Pos2::new(right - side / 2.0, row.center().y), Vec2::splat(side));
        let closed =
            controls::icon_button(&mut ui.new_child(egui::UiBuilder::new().max_rect(place)), t, Icon::Close, close, None, controls::Size::Panel, false);
        take_focus(ui.layer_id().id, &closed);
        let room = ui.max_rect().height() - (ui.cursor().top() - top);
        let below = t.stroke_hairline + footer_margin(ui.ctx(), t) * 2.0 + t.control_height;
        match footer {
            Some(footer) if room - below - gap >= t.control_height => {
                scrolled(ui, room - below - gap, t, add);
                ui.spacing_mut().item_spacing.y = 0.0;
                let left = room - below - (ui.cursor().top() - top - (ui.max_rect().height() - room));
                ui.add_space(left.max(gap));
                footer_below(ui, t, footer);
            }
            footer => to_the_end(ui, t, |ui| {
                add(ui);
                if let Some(footer) = footer {
                    ui.add_space(t.space_m);
                    from_the_right(ui, t, footer);
                }
            }),
        }
        ui.expand_to_include_y(top + ui.max_rect().height());
        closed.clicked()
    });
    shown.inner
}

/// A row of controls, the first far right. Returns how tall it is.
fn from_the_right(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) -> f32 {
    let size = Vec2::new(ui.available_width(), t.control_height);
    ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(t.space_s);
        add(ui);
    })
    .response
    .rect
    .height()
}

/// A line across the whole panel, its margins included.
fn divider(ui: &egui::Ui, y: f32, t: &Tokens) {
    let margin = padding(ui.ctx(), t);
    let span = ui.max_rect().expand2(Vec2::new(margin, 0.0));
    ui.painter().hline(span.x_range(), y, egui::Stroke::new(t.stroke_hairline, t.hairline));
}

/// Every panel's header (#1123): the title in its type role on the left with a quiet `hint` beside
/// it, the close button (AccessKit "Close window") on the right, and a divider below. The title is
/// painted, not a label: the window's own AccessKit node already carries it. Returns whether the
/// close button was pressed.
fn panel_header(ui: &mut egui::Ui, id: Id, words: [&str; 2], toggle: Option<&mut Toggle<'_>>, closable: bool, docks: bool, t: &Tokens) -> bool {
    let buttons = usize::from(closable) + usize::from(docks) + usize::from(toggle.is_some());
    let row = header_row(ui, words, buttons, t);
    let side = t.card_row_height;
    // The last one's sign lines up with the content's edge; the button around it reaches into the margin.
    let mut right = row.right() + (side - t.icon_size) / 2.0;
    let mut button = |name: &str, icon: Icon, label: &str, on: bool| {
        let rect = Rect::from_min_max(Pos2::new(right - side, row.center().y - side / 2.0), Pos2::new(right, row.center().y + side / 2.0));
        right = rect.left();
        let mut place = ui.new_child(egui::UiBuilder::new().id(id.with(name)).max_rect(rect));
        controls::icon_button(&mut place, t, icon, label, None, controls::Size::Panel, on)
    };
    let closed = closable && {
        let close = button("nodecraft.floating.close", Icon::Close, "Close window", false);
        take_focus(id, &close);
        close.clicked()
    };
    let dock = docks && button("nodecraft.floating.dock", Icon::Dock, "Dock panel", false).clicked();
    if let Some(toggle) = toggle {
        let response = button("nodecraft.floating.toggle", toggle.icon, toggle.name, *toggle.on);
        // An icon button says when it is on; this one also that it could be.
        response.ctx.accesskit_node_builder(response.id, |node| node.set_toggled((*toggle.on).into()));
        if response.clicked() {
            *toggle.on = !*toggle.on;
        }
    }
    let right = if buttons == 0 { row.right() } else { right };
    if dock {
        dock_move(ui.ctx(), DockMove::Dock(id));
    }
    header_drag(ui, id, ui.cursor().top(), right, t);
    closed
}

/// The words of a header, its title and a hint, and the line below it, with the room the body keeps
/// from that line. Returns the row they are in, which keeps room for so many `buttons`.
fn header_row(ui: &mut egui::Ui, words: [&str; 2], buttons: usize, t: &Tokens) -> Rect {
    let [title, hint] = words;
    let width = ui.available_width().max(t.card_row_height);
    let (_, row) = ui.allocate_space(Vec2::new(width, header_height(ui.ctx(), t)));
    let room = width - t.card_row_height * buttons as f32;
    let words = |text: egui::RichText, room: f32| {
        egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Truncate), room.max(0.0), egui::TextStyle::Body)
    };
    let name = words(Role::Title.text(title, t.text), room);
    let left = row.left() + name.size().x + t.space_s;
    ui.painter().galley(Pos2::new(row.left(), row.center().y - name.size().y / 2.0), name, t.text);
    // Cut to a letter or two it would say nothing.
    let room = row.left() + room - left;
    if !hint.is_empty() && room >= t.control_row_height {
        let rect = Rect::from_min_max(Pos2::new(left, row.top()), Pos2::new(left + room, row.bottom()));
        let mut beside = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        beside.add(egui::Label::new(Role::Hint.text(hint, t.text_muted)).truncate());
    }
    divider(ui, row.bottom(), t);
    // What the layout already keeps below the row counts.
    ui.add_space((body_gap(ui.ctx(), t) - ui.spacing().item_spacing.y).max(0.0));
    row
}

/// The header's move handle: the title strip above the content (from the panel's top edge down
/// to `bottom`), left of the close button (`right`). Only this senses a drag, so pressing or
/// dragging inside the body never moves the panel.
fn header_drag(ui: &mut egui::Ui, id: Id, bottom: f32, right: f32, t: &Tokens) {
    let Some(area) = ui.ctx().memory(|m| m.area_rect(id)) else { return };
    let height = bottom - area.top();
    if !(height.is_finite() && height > 0.0 && area.is_finite() && right.is_finite()) {
        return;
    }
    // Measured for the cascade: everything above the content is title and close button. From where the
    // panel is now, not from `area`, which is where it was: one that moves would change its own size.
    let above = bottom - ui.max_rect().top() + t.stroke_hairline;
    if above.is_finite() && above > 0.0 {
        ui.ctx().data_mut(|data| data.insert_temp(header_height_id(id), above));
    }
    let rect = Rect::from_min_max(area.min, Pos2::new(right.max(area.left()).min(area.right()), bottom));
    let response = ui.interact(rect, header_id(id), egui::Sense::drag()).on_hover_cursor(egui::CursorIcon::Grab);
    let ctx = ui.ctx().clone();
    let held = ctx.data(|data| data.get_temp::<Drag>(moved_id(id)));
    let pointer = ctx.input(|i| i.pointer.interact_pos()).filter(|pos| pos.is_finite());
    let drag = match (held, pointer) {
        // The release pass still moves it to where the pointer let go.
        (Some(drag), Some(pointer)) if response.dragged() || response.drag_stopped() => Some(Drag { to: drag.start + (pointer - drag.grab), ..drag }),
        (None, Some(pointer)) if response.dragged() => {
            // Pivot at the drag's start plus the drag so far: a pass egui repeats lands in the same place.
            let start = egui::AreaState::load(&ctx, id).and_then(|state| state.pivot_pos).filter(|pos| pos.is_finite());
            let grab = pointer - response.total_drag_delta().filter(|delta| delta.is_finite()).unwrap_or_default();
            start.map(|start| Drag { start, grab, to: start + (pointer - grab) })
        }
        _ => None,
    };
    let Some(drag) = drag else {
        ctx.data_mut(|data| data.remove::<Drag>(moved_id(id)));
        return;
    };
    ctx.data_mut(|data| data.insert_temp(moved_id(id), drag));
    if docked(&ctx, id).is_some_and(|dock| dock.beside) && (drag.to - drag.start).length() > ui.spacing().interact_size.y / 4.0 {
        dock_move(&ctx, DockMove::Undock(id));
    }
    if held.map(|held| held.to) != Some(drag.to) {
        // The move is applied before the next pass lays the window out.
        ctx.request_repaint();
    }
    if response.dragged() {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    }
}

/// A header drag in progress: the pivot and pointer where it started, and where the pivot is now.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    start: Pos2,
    grab: Pos2,
    to: Pos2,
}

/// A *question* (#1116): something the person answers before continuing, such as a confirmation
/// or a rename. It is an `egui::Modal` centred over a dimmed window, in the shared panel frame
/// and no wider than the window less its margins. Its caller reads [`answer_keys`] before
/// showing it, so Enter takes the primary action and Escape cancels, and neither reaches the
/// canvas. A *tool* the person works alongside is a [`panel`]; nothing in the shell builds a raw
/// `egui::Window` outside this module (`no_raw_windows_outside_floating` checks).
///
/// `title` names it for screen readers: its area is an AccessKit `Dialog` labelled `title`, with
/// the question's controls inside it (callers still show `title` as a heading).
pub fn question(ctx: &Context, id: Id, title: &str, t: &Tokens) -> egui::Modal {
    // The area's own node (`<id>.with("move")` in egui 0.36), made before its content so the
    // content is placed inside it rather than at the root of the tree.
    // Its bounds are where it was last drawn: it stays centred, so they only lag on its first pass.
    let last = egui::AreaState::load(ctx, id).map(|state| state.rect()).filter(|rect| rect.is_finite());
    ctx.accesskit_node_builder(id.with("move"), |node| {
        node.set_role(egui::accesskit::Role::Dialog);
        node.set_label(title);
        node.set_modal();
        if let Some(rect) = last {
            node.set_bounds(egui::accesskit::Rect { x0: rect.min.x.into(), y0: rect.min.y.into(), x1: rect.max.x.into(), y1: rect.max.y.into() });
        }
    });
    // Asked at start-up it is drawn before the bar and the map are for the first time, and egui
    // puts what is new on top. What the question itself opens, a menu or a list, stays above it. Raised
    // only while it isn't on top: a menu opened again in the same frame would stay below otherwise.
    let layer = egui::LayerId::new(egui::Order::Foreground, id);
    let on_top = ctx.memory(|memory| memory.areas().top_layer_id(layer.order)) == Some(layer);
    if !on_top && !egui::Popup::is_any_open(ctx) {
        ctx.move_to_top(layer);
    }
    let screen = ctx.content_rect();
    let room = Vec2::new(screen.width() - t.navigation_margin * 2.0, screen.height() - t.navigation_margin * 2.0).max(Vec2::splat(t.navigation_margin));
    let area = egui::Modal::default_area(id).constrain_to(screen).default_width(t.dialog_width.min(room.x));
    egui::Modal::new(id).area(area).frame(crate::theme::panel_frame(t).inner_margin(t.dialog_padding)).backdrop_color(t.scrim)
}

/// Asks a [`question`]: `title` as its heading, then `add`, which ends with [`answers`]. It is
/// always `dialog_width` wide, less in a narrow window, and scrolls when the window is too short.
pub fn ask<R>(ctx: &Context, id: Id, title: &str, t: &Tokens, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::ModalResponse<R> {
    use egui::scroll_area::ScrollBarVisibility::{AlwaysHidden, VisibleWhenNeeded};
    let height_id = id.with("nodecraft.question.height");
    let room = question_height(ctx, t);
    // Its first pass measures it. A bar shown for that pass would push the answers aside.
    let tall = ctx.data(|data| data.get_temp::<f32>(height_id)).is_some_and(|height| height > room + 0.5);
    question(ctx, id, title, t).show(ctx, |ui| {
        ui.set_width(question_width(ctx, t));
        let shown = egui::ScrollArea::vertical()
            .max_height(room)
            .min_scrolled_height(room)
            .scroll_bar_visibility(if tall { VisibleWhenNeeded } else { AlwaysHidden })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = t.space_s;
                ui.title(title);
                add(ui)
            });
        ctx.data_mut(|data| data.insert_temp(height_id, shown.content_size.y));
        shown.inner
    })
}

/// What a question is about, on the darker ground of a field: the price and what it is for.
pub fn facts<R>(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let added = egui::Frame::NONE.fill(t.prompt_fill).corner_radius(t.control_radius).inner_margin(t.space_m).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = t.space_xs;
        add(ui)
    });
    added.inner
}

/// The answers to a question, at the right below everything else. The first one `add` draws is the
/// main one: far right, and first for the Tab key. The others follow to its left, and in a narrow
/// window on lines below.
pub fn answers<R>(ui: &mut egui::Ui, t: &Tokens, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(t.space_m);
    let size = Vec2::new(ui.available_width(), t.control_height);
    let layout = egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(t.space_s);
        add(ui)
    })
    .inner
}

/// An answer that loses something, at the far left of [`answers`], where it can't be hit in place of
/// another one; also a way back to the step before, which is no answer. Draw it last. In a narrow
/// window it stands below the others instead.
pub fn apart(ui: &mut egui::Ui, t: &Tokens, answer: controls::Button<'_>) -> egui::Response {
    let room = ui.available_rect_before_wrap();
    if room.width() < answer.width(ui, t) {
        return answer.show(ui, t);
    }
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    answer.show(&mut ui.new_child(egui::UiBuilder::new().max_rect(room).layout(layout)), t)
}

/// A quiet button at the right end of a panel's footer: its words end where the content above does, and
/// the room around them reaches into the margin.
pub fn flush(ui: &mut egui::Ui, t: &Tokens, button: controls::Button<'_>) -> egui::Response {
    let [_, around, _] = t.button_padding_x;
    let around = around.min(padding(ui.ctx(), t));
    let width = button.width(ui, t) - around;
    let mut room = ui.available_rect_before_wrap();
    room.max.x += around;
    let response = button.show(&mut ui.new_child(egui::UiBuilder::new().max_rect(room).layout(*ui.layout())), t);
    ui.allocate_space(Vec2::new(width, response.rect.height()));
    response
}

/// How wide a [`question`]'s content is: `dialog_width` less its margins, or less in a narrow window.
pub fn question_width(ctx: &Context, t: &Tokens) -> f32 {
    let room = t.dialog_width.min(ctx.content_rect().width() - t.navigation_margin * 2.0);
    (room - (t.dialog_padding + t.stroke_hairline) * 2.0).max(t.navigation_margin)
}

/// The tallest a [`question`]'s content may be, so its buttons stay on the screen.
pub fn question_height(ctx: &Context, t: &Tokens) -> f32 {
    let room = ctx.content_rect().height() - t.navigation_margin * 2.0 - t.dialog_padding * 2.0;
    room.max(t.navigation_margin)
}

/// A question's keys this frame, consumed so nothing else acts on them: a fresh press of Enter
/// (the primary action) and of Escape (cancel), each without modifiers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub enter: bool,
    pub escape: bool,
}

/// Which keys a question answers, for [`answer_keys`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keys {
    /// Enter takes the primary action and Escape cancels.
    EnterAndEscape,
    /// Escape cancels; Enter is left alone (a question whose only action loses work).
    EscapeOnly,
}

/// Whether Enter may answer a question yet, and the pass it was last asked in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EnterArmed {
    pass: u64,
    armed: bool,
}

/// Takes this frame's Enter and Escape for the open question `id`; see [`question`]. Call it
/// before showing the question, every pass it is shown.
///
/// Only a fresh press counts: a key repeat never answers, and Enter answers only once it has been
/// up since the question opened, so the Enter held to choose something in the step before
/// can't also answer this. While one of the question's own controls other than `field` (its text
/// field, if it has one) has the keyboard focus, Enter is left to that control: a focused Cancel
/// cancels. Repeats of a key the question takes are consumed too, so none reaches the canvas;
/// with [`Keys::EscapeOnly`], Enter is consumed without answering.
pub fn answer_keys(ctx: &Context, id: Id, field: Option<Id>, keys: Keys) -> Answer {
    let pass = ctx.cumulative_pass_nr();
    let state_id = id.with("nodecraft.question.enter");
    let held = ctx.input(|i| i.key_down(egui::Key::Enter));
    let last = ctx.data(|data| data.get_temp::<EnterArmed>(state_id)).filter(|last| last.pass.saturating_add(1) >= pass);
    // Asked in the previous pass and armed then: a press now answers.
    let ready = last.is_some_and(|last| last.armed);
    if last.is_none() {
        // Just opened: the next pass arms Enter, so a press soon after isn't lost while idle.
        ctx.request_repaint();
    }
    ctx.data_mut(|data| data.insert_temp(state_id, EnterArmed { pass, armed: last.is_some() && (ready || !held) }));
    let layer = egui::LayerId::new(egui::Order::Foreground, id);
    let own_control = ctx
        .memory(|m| m.focused())
        .filter(|focused| Some(*focused) != field)
        .and_then(|focused| ctx.read_response(focused))
        .is_some_and(|response| response.layer_id == layer);
    // A question that answers only Escape still takes Enter (doing nothing), so no panel drawn
    // after it gets a keyboard click behind the modal.
    let take_enter = !own_control;
    ctx.input_mut(|i| {
        let mut answer = Answer::default();
        i.events.retain(|event| match event {
            egui::Event::Key { key: egui::Key::Escape, pressed: true, repeat, modifiers, .. } if modifiers.is_none() => {
                answer.escape |= !repeat;
                false
            }
            egui::Event::Key { key: egui::Key::Enter, pressed: true, repeat, modifiers, .. } if take_enter && modifiers.is_none() => {
                answer.enter |= !repeat && ready && keys == Keys::EnterAndEscape;
                false
            }
            _ => true,
        });
        answer
    })
}

/// A tool that stays where it is, drawn by [`pinned`].
#[must_use = "a panel is drawn by `show`"]
pub struct Pinned {
    window: egui::Window<'static>,
    title: String,
    hint: String,
    t: Tokens,
}

impl Pinned {
    /// Muted words after the title.
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn show<R>(self, ctx: &Context, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> Option<egui::InnerResponse<Option<R>>> {
        let Pinned { window, title, hint, t } = self;
        let short = !roomy(ctx, &t);
        window.show(ctx, |ui| {
            header_row(ui, [&title, &hint], 0, &t);
            // Where there is hardly room for a row, what stands above the list scrolls with it.
            if short { to_the_end(ui, &t, add_contents) } else { add_contents(ui) }
        })
    }
}

/// A fixed tool as wide as the other panels, its top right corner at `corner` (the Shared parameters
/// and Row settings panels): it neither moves nor resizes, draws in [`PANEL_ORDER`], is no wider than
/// the window less its margins, and panels opening over it step below its header ([`occupy`]). It is
/// dismissed by changing the selection, not by a close button. What it shows reaches to its bottom
/// edge: end it with [`to_the_end`].
pub fn pinned(ctx: &Context, title: impl Into<String>, id: Id, corner: Pos2, t: &Tokens) -> Pinned {
    occupy(ctx, id);
    let bounds = bounds(ctx, t);
    let screen = ctx.content_rect();
    let title = title.into();
    let width = t.side_panel_width.min(body_width(ctx, t));
    // As tall as its content, down to the minimap: egui would stop at 420 points and clip. It keeps
    // its tallest content so far as its size, so the limit is given as one too.
    let height = (bounds.area.top() + bounds.opens - corner.y).max(t.control_height);
    let window = egui::Window::new(title.clone())
        .id(id)
        // The header is the panel's own, as in `panel`.
        .title_bar(false)
        .order(PANEL_ORDER)
        .constrain_to(screen)
        .min_width(width)
        .max_width(width)
        .default_width(width)
        .default_height(height)
        .max_height(height)
        .anchor(Align2::RIGHT_TOP, corner - screen.right_top())
        .resizable(false)
        .collapsible(false)
        .movable(false)
        .frame(frame(ctx, t));
    Pinned { window, title, hint: String::new(), t: *t }
}

/// A floating panel's window. Every panel behaves the same: see the module documentation.
pub fn panel<'open>(ctx: &Context, title: impl Into<egui::WidgetText>, id: Id, home: Home, t: &Tokens) -> Panel<'open> {
    let bounds = bounds(ctx, t);
    let pass = ctx.cumulative_pass_nr();
    let mut shown: Shown = ctx.data(|data| data.get_temp::<Shown>(shown_id())).unwrap_or_default();
    // A panel drawn in this or the previous pass is open; anything older has closed.
    shown.retain(|(_, at)| at.saturating_add(1) >= pass);
    let opening = !shown.iter().any(|(shown, _)| *shown == id);
    let over = raised(ctx, id).is_some();
    let others: Vec<Rect> = shown
        .iter()
        // Those under the form are out of sight.
        .filter(|(other, _)| *other != id && !over)
        .filter_map(|(other, _)| egui::AreaState::load(ctx, *other).map(|state| state.rect()))
        .filter(|rect| rect.is_finite() && rect.is_positive())
        .collect();
    // Step past the tallest measured header among the open panels; the token is the floor.
    let step = shown
        .iter()
        .filter(|(other, _)| *other != id)
        .filter_map(|(other, _)| ctx.data(|data| data.get_temp::<f32>(header_height_id(*other))))
        .filter(|height| height.is_finite())
        .fold(t.panel_cascade, f32::max);
    shown.retain(|(shown, _)| *shown != id);
    shown.push((id, pass));
    ctx.data_mut(|data| data.insert_temp(shown_id(), shown));
    let title: egui::WidgetText = title.into();
    let title = title.text().to_owned();
    if let Some(dock) = docked(ctx, id) {
        ctx.data_mut(|data| data.remove::<Placing>(placing_id(id)));
        let window = egui::Window::new(title.clone())
            .id(id)
            .title_bar(false)
            .order(PANEL_ORDER)
            .collapsible(false)
            .movable(false)
            .pivot(Align2::LEFT_TOP)
            .fixed_rect(dock.rect)
            // This cuts what it draws as well: the shadow round it is whole.
            .constrain_to(dock.rect.union(ctx.content_rect()))
            .frame(frame(ctx, t));
        return Panel {
            window,
            id,
            title,
            hint: String::new(),
            open: None,
            toggle: None,
            vscroll: true,
            opens: bounds.opens,
            dock: Some(dock),
            docks: false,
            t: *t,
        };
    }
    let docks = home == Home::RightTop && dock(ctx).is_some() && !over;
    // A header drag in progress, applied before the window lays out (and is clamped).
    let moved = ctx.data(|data| data.get_temp::<Drag>(moved_id(id))).map(|drag| drag.to).filter(|to| to.is_finite());

    // egui's own window move is off: it would also claim drags that start in the body. The pivot
    // is the top-left corner, so a non-movable window resizes from its right and bottom edges.
    // The header is the panel's own (`panel_header`): egui's title bar centres its title.
    let window = egui::Window::new(title.clone())
        .id(id)
        .title_bar(false)
        .order(drawn_in(ctx, id).order)
        .collapsible(false)
        .movable(false)
        .resizable(true)
        // As tall as its content, down to the minimap: egui would stop at 420 points and scroll.
        .default_height(bounds.opens)
        .constrain_to(bounds.area)
        .pivot(Align2::LEFT_TOP)
        .frame(frame(ctx, t));
    // Out of the dock it is as tall as what it holds, not as its place was, so it can be moved about.
    let window = match ctx.data_mut(|data| data.remove_temp::<f32>(natural_id(id))) {
        Some(natural) if natural.is_finite() => window.max_height(natural.max(t.card_width).min(bounds.area.height() * 0.75)),
        _ => window,
    };
    let remembered = egui::AreaState::load(ctx, id);
    let size = remembered.and_then(|state| state.size).filter(|size| size.is_finite() && size.x > 0.0 && size.y > 0.0);
    let placing = ctx.data(|data| data.get_temp::<Placing>(placing_id(id)));
    let start = match (opening, placing, size) {
        // Its first pass has no size yet: egui measures it unseen, and the next pass places it.
        (true, _, None) => {
            let from = remembered.and_then(|state| state.pivot_pos).filter(|pos| pos.is_finite());
            ctx.data_mut(|data| data.insert_temp(placing_id(id), Placing { from, size: Vec2::ZERO }));
            let estimate = Vec2::new(t.search_width, t.panel_cascade);
            return Panel {
                window: window.default_pos(from.unwrap_or_else(|| home_corner(home, &bounds, estimate))),
                id,
                title,
                hint: String::new(),
                open: None,
                toggle: None,
                vscroll: true,
                opens: bounds.opens,
                dock: None,
                docks,
                t: *t,
            };
        }
        (true, _, Some(_)) => remembered.map(|state| state.rect().min),
        (false, Some(Placing { from, .. }), Some(size)) => Some(from.unwrap_or_else(|| home_corner(home, &bounds, size))),
        (false, _, _) => None,
    };
    let pos = match (start, size) {
        (Some(start), Some(size)) => {
            // Its scroll bar can widen it in the pass after: placed again until it keeps its size.
            match placing {
                Some(Placing { from, size: last }) if size != last => {
                    ctx.data_mut(|data| data.insert_temp(placing_id(id), Placing { from, size }));
                    ctx.request_repaint();
                }
                _ => ctx.data_mut(|data| data.remove::<Placing>(placing_id(id))),
            }
            // Step down past any open panel's header it would cover, so every open panel keeps
            // its title and close button in view.
            Some(cascade(start, Align2::LEFT_TOP, size, &others, bounds.area, step))
        }
        _ => moved,
    };
    let window = match pos {
        Some(pos) => window.current_pos(pos),
        None => window,
    };
    Panel { window, id, title, hint: String::new(), open: None, toggle: None, vscroll: true, opens: bounds.opens, dock: None, docks, t: *t }
}

/// A panel's top-left corner at its home, for a panel of `size`.
fn home_corner(home: Home, bounds: &Bounds, size: Vec2) -> Pos2 {
    match home {
        Home::RightTop | Home::Beside => Pos2::new(bounds.home.x - size.x, bounds.home.y),
        Home::CenterTop => Pos2::new(bounds.area.center().x - size.x / 2.0, bounds.home.y),
    }
}

/// A panel that opened without a size, until it has settled at one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placing {
    /// Where it was left, or `None` to open at home.
    from: Option<Pos2>,
    /// The size it was last placed with.
    size: Vec2,
}

fn placing_id(id: Id) -> Id {
    id.with("nodecraft.floating.placing")
}

/// Where a panel of `size` pivoted at `start` opens so it covers no header in `others`.
/// Each step moves it below the header it covers; bounded by the number of panels.
pub fn cascade(start: Pos2, pivot: Align2, size: Vec2, others: &[Rect], area: Rect, step: f32) -> Pos2 {
    if !(step.is_finite() && step > 0.0) {
        return start;
    }
    let mut pos = start;
    for _ in 0..=others.len() {
        let rect = pivot.anchor_size(pos, size);
        let covered = others.iter().filter(|other| rect.intersect(header(**other, step)).is_positive()).map(|other| other.top() + step).reduce(f32::max);
        let Some(below) = covered else { return pos };
        let next = Pos2::new(pos.x, pos.y + (below - rect.top()).max(step));
        // Out of room below: stop rather than push it off the area; clamping keeps it inside.
        if pivot.anchor_size(next, size).top() + step > area.bottom() {
            return pos;
        }
        pos = next;
    }
    pos
}

/// The strip holding a panel's title and close button.
fn header(rect: Rect, step: f32) -> Rect {
    Rect::from_min_max(rect.min, Pos2::new(rect.max.x, (rect.min.y + step).min(rect.max.y)))
}

#[cfg(test)]
#[path = "floating_tests.rs"]
mod floating_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// The 1-based lines of `text` that build or name an `egui::Window`, outside its
    /// `#[cfg(test)]` modules (skipped by brace depth, so code after them is still read):
    /// `Window::new` called or passed (`.map(egui::Window::new)`), any `egui::Window` path, and
    /// `Window` brought in by a `use egui…` (an alias included).
    /// `text` with its comments and string and char literals removed, newlines kept, so braces
    /// and names inside them are never counted.
    fn code_only(text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        let at = |i: usize| chars.get(i).copied();
        while let Some(c) = at(i) {
            let ident_before = i > 0 && at(i - 1).is_some_and(|p| p.is_alphanumeric() || p == '_');
            if c == '/' && at(i + 1) == Some('/') {
                while at(i).is_some_and(|c| c != '\n') {
                    i += 1;
                }
            } else if c == '/' && at(i + 1) == Some('*') {
                let mut depth = 0;
                while let Some(c) = at(i) {
                    if c == '/' && at(i + 1) == Some('*') {
                        depth += 1;
                        i += 2;
                    } else if c == '*' && at(i + 1) == Some('/') {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        if c == '\n' {
                            out.push('\n');
                        }
                        i += 1;
                    }
                }
            } else if c == 'r' && !ident_before && matches!(at(i + 1), Some('"' | '#')) {
                let mut hashes = 0;
                let mut j = i + 1;
                while at(j) == Some('#') {
                    hashes += 1;
                    j += 1;
                }
                if at(j) != Some('"') {
                    out.push(c);
                    i += 1;
                    continue;
                }
                i = j + 1;
                while let Some(c) = at(i) {
                    if c == '"' && (1..=hashes).all(|k| at(i + k) == Some('#')) {
                        i += 1 + hashes;
                        break;
                    }
                    if c == '\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
            } else if c == '"' {
                i += 1;
                while let Some(c) = at(i) {
                    if c == '\\' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    if c == '"' {
                        break;
                    }
                    if c == '\n' {
                        out.push('\n');
                    }
                }
            } else if c == '\'' && at(i + 1) == Some('\\') {
                // An escaped char literal such as '\n' or '\u{7b}'.
                i += 2;
                while at(i).is_some_and(|c| c != '\'' && c != '\n') {
                    i += 1;
                }
                i += 1;
            } else if c == '\'' && at(i + 2) == Some('\'') {
                i += 3;
            } else {
                out.push(c);
                i += 1;
            }
        }
        out
    }

    /// The 1-based lines of `text` that build or name an `egui::Window`, outside its
    /// `#[cfg(test)]` modules (skipped by brace depth, so code after them is still read):
    /// `Window::new` called or passed (`.map(egui::Window::new)`), any `egui::Window` path, and
    /// `Window` brought in by a `use` of egui (`use eframe::egui::…` and aliases included).
    /// Comments and literals are ignored.
    fn raw_window_lines(text: &str) -> Vec<usize> {
        let mut found = Vec::new();
        let mut test_attr = false;
        let mut skip_depth: Option<i64> = None;
        let mut in_use = false;
        for (n, line) in code_only(text).lines().enumerate() {
            let code = line.trim();
            if let Some(depth) = &mut skip_depth {
                *depth += code.matches('{').count() as i64 - code.matches('}').count() as i64;
                if *depth <= 0 {
                    skip_depth = None;
                }
                continue;
            }
            if code == "#[cfg(test)]" {
                test_attr = true;
                continue;
            }
            if test_attr && code.contains("mod ") && code.ends_with('{') {
                test_attr = false;
                skip_depth = Some(1);
                continue;
            }
            if !code.is_empty() {
                test_attr = false;
            }
            let statement = code.trim_start_matches("pub(crate) ").trim_start_matches("pub(super) ").trim_start_matches("pub ");
            if statement.starts_with("use ") && statement.contains("egui") {
                in_use = true;
            }
            let word = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == "Window");
            if code.contains("Window::new") || code.contains("egui::Window") || (in_use && word) {
                found.push(n + 1);
            }
            if in_use && code.contains(';') {
                in_use = false;
            }
        }
        found
    }

    #[test]
    fn the_raw_window_scan_finds_every_spelling_and_skips_only_test_modules() {
        let text = "use egui::{Area, Window as Win};\nfn a() { let _ = names.map(egui::Window::new); }\nfn b() -> web_sys::Window { todo }\n#[cfg(test)]\nmod tests {\n    fn t() { egui::Window::new(\"x\"); }\n}\nfn c() { Win::new(\"y\"); egui::Window::new(\"z\"); }\nuse egui::{\n    Pos2,\n    Window,\n};\n";
        assert_eq!(raw_window_lines(text), vec![1, 2, 8, 11]);
        // Braces and names in literals and comments don't count; a module after a test module
        // with a brace in a string is still read; `use eframe::egui` starts an import too.
        let text = "#[cfg(test)]\nmod tests {\n    const OPEN: char = '{';\n    const S: &str = \"}}}\";\n    // }\n}\nfn d() { egui::Window::new(\"w\"); }\nuse eframe::egui::{\n    Window,\n};\nconst T: &str = \"egui::Window::new\"; // egui::Window::new\nconst R: &str = r#\"Window::new\"#;\nfn e<'a>(x: &'a str) {}\n";
        assert_eq!(raw_window_lines(text), vec![7, 9]);
    }

    /// #1116: a question is a `question` (a modal) and a tool a `panel` (or `pinned`); nothing
    /// outside this module builds a raw `egui::Window`, which would skip the panel area's
    /// clamping, cascade and stacking. Test code may still build fixtures.
    #[test]
    fn no_raw_windows_outside_floating() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![root];
        let mut found = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                if !name.ends_with(".rs")
                    || name == "floating.rs"
                    || name == "tests.rs"
                    || name.ends_with("_tests.rs")
                    || path.components().any(|c| c.as_os_str() == "tests")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                found.extend(raw_window_lines(&text).into_iter().map(|n| format!("{}:{n}", path.display())));
            }
        }
        assert!(found.is_empty(), "use floating::question or floating::panel, not egui::Window: {found:#?}");
    }

    #[test]
    fn a_question_fits_a_small_window() {
        let ctx = Context::default();
        let t = crate::theme::DARK;
        let mut sizes = Vec::new();
        for size in [Vec2::new(640.0, 400.0), Vec2::new(300.0, 200.0), Vec2::new(1600.0, 900.0)] {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| sizes.push((question_width(ui.ctx(), &t), question_height(ui.ctx(), &t))));
            output.textures_delta.clear();
            let (width, height) = sizes.last().copied().unwrap();
            assert!(width < t.dialog_width && width < size.x, "{size:?}: {width}");
            assert!(height <= size.y && height > 0.0, "{size:?}: {height}");
        }
        let margins = 2.0 * (t.dialog_padding + t.stroke_hairline);
        assert_eq!(sizes.last().map(|s| s.0 + margins), Some(t.dialog_width), "in a large window the box is as wide as a dialog is");
    }

    /// Only a panel over all of another hides it; the dock does where it has all the room.
    #[test]
    fn a_panel_is_covered_by_one_that_leaves_nothing_of_it_in_sight() {
        let ctx = Context::default();
        let (one, two) = (Id::new("one"), Id::new("two"));
        let draw = |over: Rect, dock: Option<Dock>, front: Id| {
            let mut covered = [false; 2];
            // Shown, measured, put in order, and then asked about as the shell does: before they are drawn.
            for _ in 0..4 {
                let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 800.0));
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let mut output = ctx.run_ui(input, |ui| {
                    let ctx = ui.ctx();
                    set_dock(ctx, dock);
                    covered = [one, two].map(|id| super::covered(ctx, id));
                    for (id, rect) in [(one, Rect::from_min_size(Pos2::new(300.0, 300.0), Vec2::splat(100.0))), (two, over)] {
                        occupy(ctx, id);
                        egui::Area::new(id).order(PANEL_ORDER).fixed_pos(rect.min).constrain(false).show(ctx, |ui| ui.allocate_space(rect.size()));
                    }
                    ctx.move_to_top(layer(front));
                });
                output.textures_delta.clear();
            }
            covered
        };
        let around = Rect::from_min_size(Pos2::new(200.0, 200.0), Vec2::splat(400.0));
        let partly = around.translate(Vec2::new(120.0, 0.0));
        assert_eq!(draw(around, None, two), [true, false]);
        assert_eq!(draw(around, None, one), [false, false], "it lies over the larger one");
        assert_eq!(draw(partly, None, two), [false, false], "some of it is in sight");
        let dock = |beside| Some(Dock { id: two, rect: partly, beside });
        assert_eq!(draw(partly, dock(true), two), [false, false]);
        assert_eq!(draw(partly, dock(false), two), [true, false], "the dock fills the window");
        assert_eq!(draw(partly, dock(false), one), [false, false], "it was opened over the dock");
    }

    #[test]
    fn a_panel_opening_over_another_steps_below_its_header() {
        let area = Rect::from_min_max(Pos2::new(0.0, 50.0), Pos2::new(1000.0, 800.0));
        let open = Rect::from_min_size(Pos2::new(600.0, 60.0), Vec2::new(380.0, 300.0));
        let pos = cascade(Pos2::new(980.0, 60.0), Align2::RIGHT_TOP, Vec2::new(300.0, 200.0), &[open], area, 40.0);
        assert_eq!(pos, Pos2::new(980.0, 100.0));
    }

    #[test]
    fn panels_that_do_not_touch_keep_their_place() {
        let area = Rect::from_min_max(Pos2::ZERO, Pos2::new(1000.0, 800.0));
        let open = Rect::from_min_size(Pos2::new(0.0, 60.0), Vec2::new(200.0, 300.0));
        let start = Pos2::new(980.0, 60.0);
        assert_eq!(cascade(start, Align2::RIGHT_TOP, Vec2::new(300.0, 200.0), &[open], area, 40.0), start);
    }

    #[test]
    fn three_panels_cascade_in_order_and_hostile_steps_are_ignored() {
        let area = Rect::from_min_max(Pos2::ZERO, Pos2::new(1000.0, 800.0));
        let a = Rect::from_min_size(Pos2::new(600.0, 60.0), Vec2::new(380.0, 300.0));
        let b = Rect::from_min_size(Pos2::new(600.0, 100.0), Vec2::new(380.0, 300.0));
        let start = Pos2::new(980.0, 60.0);
        assert_eq!(cascade(start, Align2::RIGHT_TOP, Vec2::new(380.0, 300.0), &[a, b], area, 40.0), Pos2::new(980.0, 140.0));
        for step in [f32::NAN, f32::INFINITY, 0.0, -4.0] {
            assert_eq!(cascade(start, Align2::RIGHT_TOP, Vec2::new(380.0, 300.0), &[a, b], area, step), start);
        }
    }

    #[test]
    fn a_full_area_stops_the_cascade_instead_of_pushing_it_out() {
        let area = Rect::from_min_max(Pos2::ZERO, Pos2::new(1000.0, 120.0));
        let a = Rect::from_min_size(Pos2::new(600.0, 60.0), Vec2::new(380.0, 50.0));
        let start = Pos2::new(980.0, 60.0);
        assert_eq!(cascade(start, Align2::RIGHT_TOP, Vec2::new(380.0, 100.0), &[a], area, 40.0), start);
    }
}
