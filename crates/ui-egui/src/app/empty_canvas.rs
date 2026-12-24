//! First run and the empty canvas (#1119): say how to add a node and how to set up a provider.
//!
//! All of it is view state, drawn by the shell only, so programmatic sessions (CLI, MCP, the
//! control channel) never see it, and nothing here touches the document.
//! - An empty canvas shows a quiet panel in its middle: double-click to add a node (with a button
//!   that opens the quick-add palette there), drop media, or open a Technique.
//! - While the canvas holds only the sample Text card with nothing wired, a one-time callout beside
//!   it says to drag from its + to connect a model; dismissing it, or wiring anything, ends it.
//! - With no API key and no ComfyUI server, a generation card's submit tooltip and the run quote
//!   name the missing setup ([`NodeCraftApp::providers_ready`]).
use super::*;
use crate::controls::{self, Size};
use crate::icons::Icon;
use crate::type_roles::Role;

/// Where the "nobody has set up a provider" flag is published for the cards each frame.
pub(crate) fn providers_ready_id() -> egui::Id {
    egui::Id::new("nodecraft.providers_ready")
}

/// Whether a person dismissed the sample card's callout in this window.
fn callout_dismissed_id() -> egui::Id {
    egui::Id::new("nodecraft.sample_callout_dismissed")
}

/// What a generation card says when no provider is set up yet (#1119).
pub(crate) const NO_PROVIDER: &str = "No provider is set up yet: add an API key, or a ComfyUI server, before generating";

/// How large area `id` was when it was last drawn.
fn size_of(ctx: &egui::Context, id: egui::Id) -> Vec2 {
    egui::AreaState::load(ctx, id).map(|state| state.rect().size()).filter(|size| size.is_finite()).unwrap_or_default()
}

/// The corner of `rect` once it is moved into `free`. An area told to stay in there would end there
/// itself, and cut off its own shadow.
fn kept_in(free: Rect, rect: Rect) -> Pos2 {
    rect.min.min(free.max - rect.size()).max(free.min)
}

impl NodeCraftApp {
    /// Is any way to generate set up: a stored API key account, a ComfyUI server, a LiteLLM proxy
    /// or a provider's own base URL (a local server needs no key)?
    pub(super) fn providers_ready(&self) -> bool {
        if !self.key_accounts.accounts().is_empty() {
            return true;
        }
        let settings = self.provider_settings();
        !settings.comfy_servers().is_empty() || settings.litellm_url.as_deref().is_some_and(|url| !url.trim().is_empty()) || !settings.base_urls.is_empty()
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
        let probe = json!({"canvas": self.canvas, "id": NodeId::from_bytes([0; 16]), "kind": "source.text", "pos": {"x": 0.0, "y": 0.0}});
        !matches!(self.session.enabled("node.create", &probe), Err(error) if error.kind == ErrorKind::Forbidden)
    }

    /// One frame of the first-run guidance: the empty-canvas hint or the sample card's callout,
    /// and the providers flag the cards read.
    pub(super) fn empty_canvas(&mut self, ui: &egui::Ui, viewport: Rect, blocked: bool, t: &Tokens) {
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
            self.empty_hint(ui.ctx(), viewport, blocked, t);
            return;
        }
        let sample = canvas.edges().is_empty() && canvas.nodes().len() == 1;
        let node = canvas.nodes().values().next().filter(|node| sample && node.kind == "source.text").map(|node| node.id);
        let dismissed = ui.ctx().data(|data| data.get_temp::<bool>(callout_dismissed_id())).unwrap_or(false);
        if let Some(node) = node
            && !dismissed
            && let Some(card) = self.painted.get(&node)
        {
            self.sample_callout(ui.ctx(), viewport, *card, t);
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
    fn clear_of_the_frame(&self, viewport: Rect, t: &Tokens) -> Rect {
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

    /// The quiet panel in the middle of an empty canvas. With little room it is its two buttons.
    fn empty_hint(&mut self, ctx: &egui::Context, viewport: Rect, blocked: bool, t: &Tokens) {
        let buttons =
            [("Add a node", "Open the quick-add palette in the middle of the canvas"), ("Open a Technique…", "Place a saved Technique or a starter template")];
        let lines = ["Double-click anywhere to add a node", "Drop images, video or a folder here"];
        match self.quiet_panel(ctx, viewport, blocked, "This canvas is empty", &lines, &buttons, t) {
            Some(0) => self.open_palette_in_middle(viewport),
            Some(_) if !self.library.open => self.toggle_techniques(),
            _ => {}
        }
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
        let (line, buttons): (&str, &[(&str, &str)]) = if may {
            ("Add one to put cards on", &[("New canvas", "Another canvas for cards in this project")])
        } else {
            ("Someone who can edit this project has to add one", &[])
        };
        if self.quiet_panel(ctx, viewport, blocked, "This project has no canvas", &[line], buttons, t).is_some() {
            self.create_canvas(false);
        }
    }

    /// A few words in the middle of the window over up to two buttons, each with what it does; the one
    /// that was pressed. With little room `lines` go.
    #[allow(clippy::too_many_arguments)]
    fn quiet_panel(
        &self,
        ctx: &egui::Context,
        viewport: Rect,
        blocked: bool,
        title: &str,
        lines: &[&str],
        buttons: &[(&str, &str)],
        t: &Tokens,
    ) -> Option<usize> {
        let free = self.clear_of_the_frame(viewport, t);
        let small = free.height() < t.card_width / 2.0;
        let (padding, size) = if small { (t.space_s, Size::Card) } else { (t.space_l, Size::Panel) };
        let frame = if small { crate::theme::bar_frame(t) } else { crate::theme::panel_frame(t) };
        let mut pressed = None;
        let id = egui::Id::new("nodecraft.empty_canvas");
        let middle = if small { free.center() } else { viewport.center() };
        egui::Area::new(id)
            .order(egui::Order::Background)
            .fixed_pos(kept_in(free, Rect::from_center_size(middle, size_of(ctx, id))))
            .constrain(false)
            .interactable(!blocked)
            .show(ctx, |ui| {
                frame.inner_margin(padding).show(ui, |ui| {
                    let most = (free.width() - (padding + t.stroke_hairline) * 2.0).max(1.0);
                    let gaps = t.space_s * buttons.len().saturating_sub(1) as f32;
                    let buttons: Vec<_> = buttons.iter().map(|(words, hint)| (controls::button(*words).size(size), *hint)).collect();
                    let widths: Vec<f32> = buttons.iter().map(|(button, _)| button.width(ui, t)).collect();
                    let side_by_side = widths.iter().sum::<f32>() + gaps;
                    let across = side_by_side <= most;
                    let wide = if across { side_by_side } else { widths.iter().copied().fold(0.0, f32::max) };
                    ui.set_max_width(most.min(t.file_menu_width.max(wide)));
                    ui.vertical_centered(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(t.space_xs);
                        ui.add(egui::Label::new(Role::Name.text(title, t.text)).wrap());
                        if !small {
                            for line in lines {
                                ui.add(egui::Label::new(Role::Hint.text(*line, t.text_muted)).wrap());
                            }
                            if !buttons.is_empty() {
                                ui.add_space(t.space_s);
                            }
                        }
                    });
                    let all = |ui: &mut egui::Ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(if across { t.space_s } else { t.space_xs });
                        for (index, (button, hint)) in buttons.into_iter().enumerate() {
                            if button.show(ui, t).on_hover_text(hint).clicked() {
                                pressed = Some(index);
                            }
                        }
                    };
                    if across {
                        ui.horizontal(|ui| {
                            ui.add_space(((ui.available_width() - wide) / 2.0).max(0.0));
                            all(ui);
                        });
                    } else {
                        ui.vertical_centered(all);
                    }
                });
            });
        pressed
    }

    /// The one-time callout beside the sample card's +, while there is room for it there.
    fn sample_callout(&mut self, ctx: &egui::Context, viewport: Rect, card: Rect, t: &Tokens) {
        // The + stands on the row of the card's first output.
        let plus = self.view.to_screen(viewport.min, crate::noodle::anchor(card, crate::noodle::Side::Output, 0, 1));
        let card = self.view.rect_to_screen(viewport.min, card);
        if !card.is_finite() || !viewport.intersects(card) {
            return;
        }
        let id = egui::Id::new("nodecraft.sample_callout");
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
