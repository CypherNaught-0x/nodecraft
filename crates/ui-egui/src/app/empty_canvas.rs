//! First run and the empty canvas (#1119): how to begin, and how to set up a provider.
//!
//! All of it is view state, drawn by the shell only, so programmatic sessions (CLI, MCP, the
//! control channel) never see it, and nothing here touches the document.
//! - An empty canvas asks what to make ([`super::first_start`]).
//! - While the canvas holds only a Text card with nothing wired, a one-time callout beside it says to
//!   drag from its + to connect a model; dismissing it, or wiring anything, ends it.
//! - With no API key and no ComfyUI server, a generation card's submit tooltip and the run quote
//!   name the missing setup ([`NodeCraftApp::providers_ready`]).
use super::*;
use crate::controls::{self, Size};
use crate::icons::Icon;
use crate::palette::sentence;

/// Where the "nobody has set up a provider" flag is published for the cards each frame.
pub(crate) fn providers_ready_id() -> egui::Id {
    egui::Id::new("nodecraft.providers_ready")
}

/// Whether a person dismissed the callout beside a lone Text card in this window.
fn callout_dismissed_id() -> egui::Id {
    egui::Id::new("nodecraft.connect_callout_dismissed")
}

/// What a generation card says when no provider is set up yet (#1119).
pub(crate) const NO_PROVIDER: &str = "No provider is set up yet: add an API key, or a ComfyUI server, before generating";

/// How large area `id` was when it was last drawn.
pub(super) fn size_of(ctx: &egui::Context, id: egui::Id) -> Vec2 {
    egui::AreaState::load(ctx, id).map(|state| state.rect().size()).filter(|size| size.is_finite()).unwrap_or_default()
}

/// The corner of `rect` once it is moved into `free`. An area told to stay in there would end there
/// itself, and cut off its own shadow.
pub(super) fn kept_in(free: Rect, rect: Rect) -> Pos2 {
    rect.min.min(free.max - rect.size()).max(free.min)
}

impl NodeCraftApp {
    /// Is any way to generate set up: a stored API key account, a ComfyUI server, a LiteLLM proxy
    /// (also one of a named key) or a provider's own base URL (a local server needs no key)?
    pub(super) fn providers_ready(&self) -> bool {
        if !self.key_accounts.accounts().is_empty() {
            return true;
        }
        let settings = self.provider_settings();
        !settings.comfy_servers().is_empty() || nodecraft_engine::model_catalogs::is_set_up(&settings) || !settings.base_urls.is_empty()
    }

    /// [`Self::providers_ready`], looked up at most once a second: settings are cloned to answer it.
    fn providers_ready_cached(&self, ctx: &egui::Context) -> bool {
        let now = ctx.input(|input| input.time);
        let cache = egui::Id::new("nodecraft.providers_ready_at");
        if let Some((at, ready)) = ctx.data(|data| data.get_temp::<(f64, bool)>(cache))
            && (0.0..1.0).contains(&(now - at))
        {
            return ready;
        }
        let ready = self.providers_ready();
        ctx.data_mut(|data| data.insert_temp(cache, (now, ready)));
        ready
    }

    /// Can this window add nodes? A shared-room viewer who isn't editing gets no prompts to.
    pub(super) fn can_add_nodes(&self) -> bool {
        self.adding_forbidden().is_none()
    }

    fn adding_forbidden(&self) -> Option<String> {
        let probe = json!({"canvas": self.canvas, "id": NodeId::from_bytes([0; 16]), "kind": "source.text", "pos": {"x": 0.0, "y": 0.0}});
        self.session.enabled("node.create", &probe).err().filter(|error| error.kind == ErrorKind::Forbidden).map(|error| sentence(&error.message))
    }

    /// Why files can't be put on the open canvas, before any of them is read: what the share link allows,
    /// or that there is no canvas.
    pub(super) fn files_refused(&self) -> Option<String> {
        if !self.session.document().canvases().contains_key(&self.canvas) {
            return Some("This project has no canvas to put them on. Add one first.".into());
        }
        self.adding_forbidden()
    }

    /// One frame of the first-run guidance: what an empty canvas asks, or the callout beside a
    /// lone Text card, and the providers flag the cards read.
    pub(super) fn empty_canvas(&mut self, ui: &egui::Ui, viewport: Rect, blocked: bool, t: &Tokens) {
        self.poll_chosen_files(ui.ctx(), viewport, t);
        if !self.session.document().canvases().contains_key(&self.canvas) {
            return self.no_canvas_hint(ui.ctx(), viewport, blocked, t);
        }
        // Programmatic and test windows without guidance pay nothing; the cards then assume ready.
        if !self.guidance {
            return;
        }
        let ready = self.providers_ready_cached(ui.ctx());
        ui.ctx().data_mut(|data| data.insert_temp(providers_ready_id(), ready));
        if !self.can_add_nodes() {
            return;
        }
        let Some(canvas) = self.session.document().canvases().get(&self.canvas) else { return };
        if canvas.nodes().is_empty() {
            self.first_start(ui.ctx(), viewport, blocked, t);
            return;
        }
        let lone = canvas.edges().is_empty() && canvas.nodes().len() == 1;
        let node = canvas.nodes().values().next().filter(|node| lone && node.kind == "source.text").map(|node| node.id);
        let dismissed = ui.ctx().data(|data| data.get_temp::<bool>(callout_dismissed_id())).unwrap_or(false);
        if let Some(node) = node
            && !dismissed
            && let Some(card) = self.painted.get(&node)
        {
            self.connect_callout(ui.ctx(), viewport, *card, t);
        }
    }

    /// Opens the quick-add palette in the middle of the canvas. What is chosen goes to the free
    /// spot nearest there, since this place wasn't pointed at.
    pub(super) fn open_palette_in_middle(&mut self, viewport: Rect) {
        let at = viewport.center();
        // The new card goes to the middle; the list opens over it, high enough to be long.
        let t = self.theme.tokens();
        let corner = Pos2::new(at.x - t.palette_width / 2.0, viewport.top() + viewport.height() * 0.2);
        let mut palette = Palette::new(self.view.to_world(viewport.min, at), corner);
        palette.anywhere = true;
        self.palette = Some(palette);
        self.turn_into = None;
    }

    /// The canvas between the bars, the rail and the map; in the smallest windows what is left beside
    /// the button that adds a node, where that is more than above it.
    pub(super) fn clear_of_the_frame(&self, viewport: Rect, t: &Tokens) -> Rect {
        let mut free = self.usable_canvas(t);
        let frame = self.shell_frame();
        if frame.room == shell::Room::Tiny
            && let Some(add) = frame.rail
        {
            let beside = Rect::from_min_max(Pos2::new(add.right() + t.space_s, free.top()), viewport.max - Vec2::splat(t.space_s));
            if beside.is_positive() && beside.area() > free.area() {
                free = beside;
            }
        }
        if free.width() >= t.field_min_width && free.height() >= t.bar_height { free } else { viewport }
    }

    /// What stands in place of a canvas when the project has none left: several people sharing it can
    /// each remove another one.
    fn no_canvas_hint(&mut self, ctx: &egui::Context, viewport: Rect, blocked: bool, t: &Tokens) {
        let document = self.session.document();
        // Joining, the project itself is still on its way.
        let arriving = self.shared_from_here() == Some(false) && nodecraft_engine::collab::joining(document.id()).is_ok_and(|blank| *document == blank);
        if arriving || super::sheet_view::home_canvas(document).is_some() {
            return;
        }
        let may = self.session.enabled("canvas.create", &self.palette_command_params("canvas.create")).is_ok();
        let (hint, action) = if may { ("Add one to put cards on", Some("New canvas")) } else { ("Someone who can edit this project has to add one", None) };
        let free = self.clear_of_the_frame(viewport, t);
        let id = egui::Id::new("nodecraft.empty_canvas");
        let place = kept_in(free, Rect::from_center_size(viewport.center(), size_of(ctx, id)));
        let mut add = false;
        egui::Area::new(id).order(egui::Order::Background).fixed_pos(place).constrain(false).interactable(!blocked).show(ctx, |ui| {
            crate::theme::panel_frame(t).inner_margin(0.0).show(ui, |ui| {
                ui.set_max_size(Vec2::new(free.width().min(t.file_menu_width), free.height()));
                add = controls::empty(ui, t, Icon::Canvas, "This project has no canvas", hint, action);
            });
        });
        if add {
            self.create_canvas(false);
        }
    }

    /// The one-time callout beside a lone Text card's +, while there is room for it there.
    fn connect_callout(&mut self, ctx: &egui::Context, viewport: Rect, card: Rect, t: &Tokens) {
        // The + stands on the row of the card's first output.
        let plus = self.view.to_screen(viewport.min, crate::noodle::anchor(card, crate::noodle::Side::Output, 0, 1));
        let card = self.view.rect_to_screen(viewport.min, card);
        if !card.is_finite() || !viewport.intersects(card) {
            return;
        }
        let id = egui::Id::new("nodecraft.connect_callout");
        let (free, size) = (self.clear_of_the_frame(viewport, t), size_of(ctx, id));
        let beside = plus + Vec2::new(t.handle_radius * 2.0 + t.control_gap * 2.0, 0.0);
        if beside.x < free.left() || beside.x + size.x > free.right() || !free.y_range().contains(beside.y) {
            return;
        }
        let mut dismiss = false;
        egui::Area::new(id).order(egui::Order::Background).fixed_pos(kept_in(free, egui::Align2::LEFT_CENTER.anchor_size(beside, size))).constrain(false).show(
            ctx,
            |ui| {
                crate::theme::bar_frame(t).inner_margin(t.control_gap * 2.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Drag from + to connect to a model").color(t.text));
                        dismiss = controls::icon_button(ui, t, Icon::Close, "Dismiss the tip", None, Size::Card, false).clicked();
                    });
                });
            },
        );
        if dismiss {
            ctx.data_mut(|data| data.insert_temp(callout_dismissed_id(), true));
        }
    }
}
