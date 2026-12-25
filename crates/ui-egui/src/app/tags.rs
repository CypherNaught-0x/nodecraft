//! Tagging menus and scoped view-only filter host.
use super::*;
use crate::controls::{self, Look, MenuRow, Size};
use crate::icons::Icon;
use crate::tags::PALETTE;
#[cfg(test)]
use crate::tags::label;
use crate::type_roles::Role as Type;
use nodecraft_engine::tag_filter_cmds::TagFilterContext;
use nodecraft_types::TagId;
use serde_json::Value as Json;
#[derive(Clone, Copy)]
pub(super) enum TagAction {
    Existing(TagId),
    Palette(usize),
    Clear,
}
pub(super) fn is_command(id: &str) -> bool {
    matches!(id, "canvas.tag_filter_open" | "canvas.tag_filter_close" | "canvas.tag_filter_set" | "canvas.tag_filter_next" | "canvas.tag_filter_previous")
}
pub(super) fn tag_menu(ui: &mut egui::Ui, canvas: &Canvas, selection: &Selection, t: &theme::Tokens, order: &[TagId]) -> Option<TagAction> {
    ui.submenu(Icon::Tag, "Tag selected cards", t.file_menu_width, |ui| {
        let mut action = None;
        let why_not = selection.is_empty().then_some("Select a card first");
        if ui.menu_row(Icon::Close, "Clear tag", why_not).clicked() {
            action = Some(TagAction::Clear);
        }
        ui.menu_head("Standard colors");
        for (index, (_, name)) in PALETTE.iter().enumerate() {
            let row = MenuRow { dot: t.tag_colors.get(index).copied(), name, why_not, ..Default::default() };
            if row.show(ui, t).clicked() {
                action = Some(TagAction::Palette(index));
            }
        }
        if !order.is_empty() {
            ui.menu_head("Existing tags");
        }
        let mut counts: BTreeMap<TagId, usize> = BTreeMap::new();
        for id in selection.nodes() {
            if let Some(tag) = canvas.nodes().get(id).and_then(|n| n.tag) {
                *counts.entry(tag).or_default() += 1;
            }
        }
        // Sorted presentation retains IDs and at most 128 characters of each displayed title.
        egui::ScrollArea::vertical().id_salt("assign_tags").max_height(t.tag_panel_height).show_rows(ui, t.control_height, order.len(), |ui, range| {
            for at in range {
                let Some(tag) = order.get(at).and_then(|id| canvas.tags().get(id)) else { continue };
                let state = match counts.get(&tag.id) {
                    Some(count) if *count == selection.len() => "On all",
                    Some(_) => "On some",
                    None => "",
                };
                let words = tag_definitions::Words::of(canvas, order, at, tag, state);
                if (MenuRow { why_not, ..words.row(t, tag) }).show(ui, t).clicked() {
                    action = Some(TagAction::Existing(tag.id));
                }
            }
        });
        if action.is_some() {
            ui.close();
        }
        action
    })
    .flatten()
}
/// Tells a screen reader what the number at the end of a row counts.
fn say_cards(row: &egui::Response, cards: Option<usize>, keys: &str) {
    let Some(cards) = cards else { return };
    row.ctx.accesskit_node_builder(row.id, |node| node.set_description(format!("{cards} {}{keys}", if cards == 1 { "card" } else { "cards" })));
}
/// What the panel holds; in a `short` one all of it scrolls, not only the tags.
fn whole(ui: &mut egui::Ui, rect: Rect, short: bool, t: &Tokens, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE.inner_margin(t.space_s).show(ui, |ui| {
        if !short {
            return add(ui);
        }
        let room = (rect.height() - t.space_s * 2.0).max(1.0);
        egui::ScrollArea::vertical().id_salt("tag_filter").min_scrolled_height(room).max_height(room).show(ui, add).inner
    });
}

impl NodeCraftApp {
    fn sync_tag_session(&mut self) {
        let identity = self.session.view_identity();
        if self.tag_session_identity.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &identity)) {
            self.tag_filter = crate::tags::TagFilter::default();
            self.search = crate::search::Search::default();
            self.tag_focus_ids.clear();
            self.tag_focused = false;
            self.tag_focus_pending = false;
            self.tag_session_identity = Some(identity);
        }
    }
    pub(super) fn apply_tag_action(&mut self, action: TagAction) -> Result<(), Error> {
        if self.selection.is_empty() {
            return Err(Error::new(ErrorKind::Conflict, "select cards before tagging"));
        }
        let mut create = None;
        let tag = match action {
            TagAction::Clear => None,
            TagAction::Existing(id) => Some(id),
            TagAction::Palette(index) => {
                let (color, title) = PALETTE.get(index).copied().ok_or_else(|| Error::new(ErrorKind::InvalidInput, "unknown tag palette entry"))?;
                let canvas = self.session.document().canvases().get(&self.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas unavailable"))?;
                let existing = canvas.tags().values().find(|t| t.color.as_deref() == Some(color)).map(|t| t.id);
                Some(if let Some(id) = existing {
                    id
                } else {
                    let id = TagId::from_bytes(crate::ids::random_id(|bytes| {
                        self.session.document().canvases().values().any(|c| c.tags().contains_key(&TagId::from_bytes(*bytes)))
                    })?);
                    create = Some(json!({"id":id,"title":title,"color":color}));
                    id
                })
            }
        };
        let nodes: Vec<_> = self.selection.nodes().iter().copied().collect();
        let mut params = json!({"canvas":self.canvas,"nodes":nodes,"tag":tag});
        if let Some(create) = create {
            params["create"] = create;
        }
        self.session.dispatch("node.tag_set", &params)?;
        Ok(())
    }
    pub(super) fn tag_owns_focus(&self, ctx: &egui::Context) -> bool {
        self.tag_filter.open && ctx.memory(|m| m.focused()).map_or(self.tag_focused, |id| self.tag_focus_ids.contains(&id))
    }
    pub(super) fn tag_rect(&self) -> Rect {
        let t = self.theme.tokens();
        let frame = self.shell_frame();
        let left = self.panel_left();
        let width = t.tag_panel_width.min((frame.actions.right().min(frame.content.right()) - left).max(1.0));
        let top = if self.search.open { self.search_rect().bottom() + t.navigation_gap } else { frame.content.top() };
        let height = t
            .tag_panel_height
            .min((self.viewport.max.y - top - frame.room.margin(t).max(self.notices.strip().min((self.viewport.max.y - top) / 2.0))).max(1.0));
        Rect::from_min_size(Pos2::new(left, top), Vec2::new(width, height))
    }
    pub(super) fn tag_context(&mut self, ctx: &egui::Context) -> TagFilterContext {
        self.sync_tag_session();
        self.tag_filter.sync(self.session.document(), self.canvas, self.session.revision());
        TagFilterContext {
            canvas: self.canvas,
            viewport_available: canvas::valid_rect(self.viewport) && self.viewport.width() > 0.0 && self.viewport.height() > 0.0,
            blocked: self.tag_definition.is_some()
                || egui::Popup::is_any_open(ctx)
                || ((canvas::text_input_focused(ctx) || self.text_focused) && !self.tag_owns_focus(ctx))
                || self.drag.is_some()
                || self.marquee.is_some()
                || self.comments.drag.is_some()
                || self.comments.gesture_cancelled
                || ctx.dragged_id().is_some()
                || self.navigation.pointer_owned
                || self.navigation.drag.is_some()
                || self.palette.is_some()
                || self.turn_into.is_some()
                || self.reordering.is_some()
                || self.wiring.is_some()
                || ctx.input(|i| !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty()),
            open: self.tag_filter.open,
            active: self.tag_filter.active(),
            scanning: self.tag_filter.scanning,
            matches: self.tag_filter.results.len(),
        }
    }
    pub fn tag_filter_enabled(&mut self, ctx: &egui::Context, id: &str, params: &Json) -> Result<(), Error> {
        if !is_command(id) {
            return Err(Error::new(ErrorKind::InvalidInput, "not a tag filter command"));
        }
        let context = self.tag_context(ctx);
        let prior = self.session.swap_resource(Some(context));
        let result = self.session.enabled(id, params);
        self.session.swap_resource(prior);
        result
    }
    pub fn dispatch_tag_filter(&mut self, ctx: &egui::Context, id: &str, params: &Json) -> Result<Json, Error> {
        if !is_command(id) {
            return Err(Error::new(ErrorKind::InvalidInput, "not a tag filter command"));
        }
        let context = self.tag_context(ctx);
        *self.tag_mailbox.try_borrow_mut().map_err(|_| Error::new(ErrorKind::Conflict, "tag host busy"))? = None;
        let prior = self.session.swap_resource(Some(context));
        let result = self.session.dispatch(id, params);
        self.session.swap_resource(prior);
        let intent = self.tag_mailbox.try_borrow_mut().map_err(|_| Error::new(ErrorKind::Conflict, "tag host busy"))?.take();
        result?;
        let intent = intent.ok_or_else(|| Error::new(ErrorKind::Conflict, "tag host did not acknowledge request"))?;
        match intent.get("action").and_then(Json::as_str) {
            Some("open") => {
                self.tag_filter.open = true;
                self.tag_focus_pending = true;
                // A later explicit panel open owns focus even before either Area paints.
                self.search_focus_pending = false;
            }
            Some("close") => {
                let owned = self.tag_owns_focus(ctx);
                self.tag_filter.open = false;
                self.tag_filter.cancel_navigation();
                self.tag_focus_pending = false;
                let id = ctx.memory(|m| m.focused());
                if owned && let Some(id) = id {
                    ctx.memory_mut(|m| m.surrender_focus(id));
                }
            }
            Some("set") => {
                let tags: BTreeSet<TagId> =
                    serde_json::from_value(intent.get("tags").cloned().ok_or_else(|| Error::new(ErrorKind::InvalidInput, "missing filter tags"))?)
                        .map_err(|_| Error::new(ErrorKind::InvalidInput, "invalid filter tags"))?;
                self.tag_filter.set(tags, intent.get("untagged").and_then(Json::as_bool).unwrap_or(false));
            }
            Some("next") => {
                self.search.cancel_navigation();
                self.tag_filter.advance(false);
            }
            Some("previous") => {
                self.search.cancel_navigation();
                self.tag_filter.advance(true);
            }
            _ => return Err(Error::new(ErrorKind::InvalidInput, "unknown tag filter intent")),
        }
        self.apply_tag_frame(ctx);
        ctx.request_repaint();
        Ok(json!({"open":self.tag_filter.open,"scanning":self.tag_filter.scanning,"matches":self.tag_filter.results.len(),"current":self.tag_filter.current}))
    }
    fn apply_tag_frame(&mut self, ctx: &egui::Context) {
        if self.tag_filter.open && ctx.input(|i| i.pointer.primary_down() && i.pointer.interact_pos().is_some_and(|p| self.tag_rect().contains(p))) {
            return;
        }
        if self.tag_context(ctx).blocked {
            return;
        }
        if let Some(id) = self.tag_filter.frame_request.take() {
            self.frame_canvas_node(ctx, id, "Tagged card");
        }
    }
    pub(super) fn tag_overlay(&mut self, ui: &mut egui::Ui) -> bool {
        let ctx = ui.ctx().clone();
        self.sync_tag_session();
        self.tag_filter.tick(self.session.document(), self.canvas, self.session.revision());
        if self.tag_filter.scanning || self.tag_filter.indexing || self.tag_filter.listing() {
            ctx.request_repaint();
        }
        if !self.tag_filter.open {
            // Closed, the filter is in the project menu (#1123) and, while it applies, a chip beside the project bar.
            // The panel's area stays alive, empty and inert, so opening it keeps its place in the
            // stacking order instead of jumping above a popup opened before it.
            egui::Area::new(ui.id().with("tag_filter_overlay"))
                .order(egui::Order::Foreground)
                .fixed_pos(self.tag_rect().min)
                .movable(false)
                .interactable(false)
                .constrain(false)
                .show(&ctx, |_| {});
            self.tag_focus_ids.clear();
            self.apply_tag_frame(&ctx);
            return false;
        }
        let rect = self.tag_rect();
        let t = self.theme.tokens();
        let short = rect.height() < t.tag_panel_height * 0.65;
        let allowed = !self.tag_context(&ctx).blocked;
        if !allowed {
            self.tag_focus_pending = false;
        }
        let steps = allowed && self.tag_filter.active() && (self.tag_filter.scanning || !self.tag_filter.results.is_empty());
        let mut action = None;
        let mut filter = None;
        let mut definition = None;
        let mut focus_ids = Vec::new();
        let mut control_rects = Vec::new();
        if self.tag_filter.open && self.tag_owns_focus(&ctx) && allowed {
            action = ui
                .input_mut(|i| {
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                        Some("canvas.tag_filter_close")
                    } else if i.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter) {
                        Some("canvas.tag_filter_previous")
                    } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                        Some("canvas.tag_filter_next")
                    } else {
                        None
                    }
                })
                // The key is the panel's even where there is no match to go to.
                .filter(|id| steps || *id == "canvas.tag_filter_close");
        }
        let area = egui::Area::new(ui.id().with("tag_filter_overlay")).order(egui::Order::Foreground).fixed_pos(rect.min).movable(false).constrain(false).show(
            &ctx,
            |ui| {
                ui.set_min_size(rect.size());
                ui.set_max_size(rect.size());
                crate::theme::paint_panel(ui.painter(), rect, t);
                ui.set_clip_rect(rect);
                whole(ui, rect, short, t, |ui| {
                    crate::stock::live_ui(ui, allowed, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(t.space_xs);
                        let mut keep = |r: &egui::Response| {
                            focus_ids.push(r.id);
                            control_rects.push(r.rect);
                        };
                        ui.horizontal(|ui| {
                            ui.set_min_height(t.icon_button_height);
                            ui.add_space(t.space_s);
                            let title = egui::WidgetText::from(Type::Title.text("Tag filter", t.text));
                            let title = title.into_galley(ui, None, f32::INFINITY, egui::TextStyle::Body);
                            let (at, header) = ui.allocate_exact_size(title.size(), Sense::click());
                            ui.painter().galley(at.min, title, t.text);
                            let say = "Tag filter · highlight matches";
                            header.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), say));
                            // Where the keys go once it is opened, which isn't worth a sign: nothing was chosen.
                            let given = header.id.with("given");
                            let quiet = ui.data(|data| data.get_temp::<bool>(given)).unwrap_or(false);
                            if quiet && !header.has_focus() && !self.tag_focus_pending {
                                ui.data_mut(|data| data.remove::<bool>(given));
                            }
                            if !quiet {
                                controls::ring(ui, &header, header.rect.expand2(Vec2::new(t.space_xs, 0.0)), f32::from(t.check_radius), t);
                            }
                            keep(&header);
                            if allowed && (self.tag_focus_pending || header.clicked()) {
                                header.request_focus();
                                ui.data_mut(|data| data.insert_temp(given, true));
                                self.tag_focus_pending = false;
                            }
                            ui.add_space((ui.available_width() - t.icon_button_height).max(0.0));
                            let close = ui.add_enabled_ui(allowed, |ui| controls::icon_button(ui, t, Icon::Close, "Close tags", None, Size::Card, false)).inner;
                            keep(&close);
                            if close.clicked() {
                                action = Some("canvas.tag_filter_close");
                            }
                        });
                        if !self.tag_filter.presentation.is_empty() {
                            let draft = &mut self.tag_filter.query_draft;
                            let find = controls::search_field(ui, t, draft, "Find a tag", crate::tags::QUERY_CHARS, ui.available_width());
                            ui.ctx().accesskit_node_builder(find.id, |node| node.set_label("Find a tag"));
                            keep(&find);
                            if find.changed() {
                                self.tag_filter.update_query();
                                ui.ctx().request_repaint();
                            }
                        }
                        ui.spacing_mut().item_spacing.y = 0.0;
                        // Below the list stand the cards without a tag, and what can be done with the matches.
                        let below = t.control_height + t.card_row_height + t.space_xs * 3.0 + t.stroke_hairline * 2.0;
                        let room = (rect.bottom() - t.space_s - ui.cursor().min.y - below).max(if short { t.control_height * 3.0 } else { t.control_height });
                        let Some(canvas) = self.session.document().canvases().get(&self.canvas) else { return };
                        let order = self.tag_filter.visible_tags();
                        let place = Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), room));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| {
                            ui.set_min_size(place.size());
                            if order.is_empty() {
                                if !self.tag_filter.lists_nothing() {
                                    return;
                                }
                                if self.tag_filter.presentation.is_empty() {
                                    controls::empty(ui, t, Icon::Tag, "No tags here yet", "Right-click a card and choose Tag selected cards.", None);
                                } else {
                                    controls::empty(ui, t, Icon::Search, "No tag is called that", "Try fewer letters.", None);
                                }
                                return;
                            }
                            let list = egui::ScrollArea::vertical().id_salt("filter_tags").min_scrolled_height(room).max_height(room).auto_shrink([false; 2]);
                            list.show_rows(ui, t.control_height, order.len(), |ui, range| {
                                for at in range {
                                    let Some(tag) = order.get(at).and_then(|id| canvas.tags().get(id)) else { continue };
                                    let selected = self.tag_filter.tags.contains(&tag.id);
                                    let cards = self.tag_filter.count(Some(tag.id));
                                    let shown = cards.map(|cards| cards.to_string()).unwrap_or_default();
                                    let words = tag_definitions::Words::of(canvas, order, at, tag, &shown);
                                    let r = MenuRow { ticked: Some(selected), ..words.row(t, tag) }.show(ui, t);
                                    say_cards(&r, cards, ". Shift+F10: rename or delete");
                                    let r = r.on_hover_text("Right-click or Shift+F10: rename or delete");
                                    let keyboard_menu = allowed && r.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::F10));
                                    if keyboard_menu {
                                        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&r));
                                    }
                                    crate::stock::menu_popup(egui::Popup::context_menu(&r).anchor(&r)).show(|ui| {
                                        let rename = ui.menu_row(Icon::Text, "Rename tag…", None);
                                        if keyboard_menu {
                                            rename.request_focus();
                                        }
                                        if rename.clicked() {
                                            definition = Some((tag.clone(), false));
                                            ui.close();
                                        }
                                        if ui.menu_row(Icon::Trash, "Delete tag…", None).clicked() {
                                            definition = Some((tag.clone(), true));
                                            ui.close();
                                        }
                                    });
                                    keep(&r);
                                    if r.clicked() {
                                        let mut tags = self.tag_filter.tags.clone();
                                        if !tags.remove(&tag.id) {
                                            tags.insert(tag.id);
                                        }
                                        filter = Some((tags, self.tag_filter.untagged));
                                    }
                                }
                            });
                        });
                        crate::floating::rule(ui, t);
                        ui.add_space(t.space_xs);
                        let cards = self.tag_filter.count(None);
                        let shown = cards.map(|cards| cards.to_string());
                        let untagged = self.tag_filter.untagged;
                        let r = MenuRow { name: "Untagged", ticked: Some(untagged), detail: shown.as_deref(), ..Default::default() }.show(ui, t);
                        say_cards(&r, cards, "");
                        keep(&r);
                        if r.clicked() {
                            filter = Some((self.tag_filter.tags.clone(), !untagged));
                        }
                        ui.add_space(t.space_xs);
                        crate::floating::rule(ui, t);
                        ui.add_space(t.space_xs);
                        ui.spacing_mut().interact_size.y = t.card_row_height;
                        ui.horizontal(|ui| {
                            ui.add_space(t.space_s);
                            let active = self.tag_filter.active();
                            let clear = controls::button("Clear").name("Clear tag filter").look(Look::Quiet).size(Size::Card);
                            let clear = clear.enabled((!active).then_some("Nothing is highlighted"));
                            let beside = clear.width(ui, t) + (t.icon_button_height + t.space_xs) * 2.0 + t.space_xs;
                            let found = self.tag_filter.results.len();
                            let status = match (self.tag_filter.scanning, active, self.tag_filter.current_index()) {
                                (true, ..) => format!("Scanning… {found}"),
                                (false, true, Some(at)) => format!("{} of {found}", at.saturating_add(1)),
                                (false, true, None) if found == 1 => "1 match".to_owned(),
                                (false, true, None) => format!("{found} matches"),
                                (false, false, _) => "Tick to highlight".to_owned(),
                            };
                            let words = Vec2::new((ui.available_width() - beside).max(0.0), t.card_row_height);
                            let status = ui.allocate_ui_with_layout(words, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_min_width(words.x);
                                ui.add(egui::Label::new(Type::Hint.text(status, t.text_muted)).truncate())
                            });
                            let said = status.inner.id;
                            ui.ctx().accesskit_node_builder(said, |node| {
                                node.set_live(egui::accesskit::Live::Polite);
                                node.set_live_atomic();
                            });
                            for (icon, label, id) in
                                [(Icon::Up, "Previous match", "canvas.tag_filter_previous"), (Icon::Down, "Next match", "canvas.tag_filter_next")]
                            {
                                let r = ui.add_enabled_ui(steps, |ui| controls::icon_button(ui, t, icon, label, None, Size::Card, false)).inner;
                                keep(&r);
                                if r.clicked() {
                                    action = Some(id);
                                }
                            }
                            let r = clear.show(ui, t);
                            keep(&r);
                            if r.clicked() {
                                filter = Some((BTreeSet::new(), false));
                            }
                        });
                    });
                });
            },
        );
        if !allowed
            && self.text_focused
            && !egui::Popup::is_any_open(&ctx)
            && let Some(owner) = self.last_text_focus
            && ctx.memory(|m| m.focused()).is_none_or(|id| id == owner)
            && ui.input(|i| i.pointer.any_pressed() || i.pointer.any_released())
            && let Some(pointer) = ui.input(|i| i.pointer.interact_pos())
            && (control_rects.iter().any(|r| r.contains(pointer)) || self.tag_filter.open && rect.contains(pointer))
            && ctx.layer_id_at(pointer) == Some(area.response.layer_id)
        {
            ctx.memory_mut(|m| m.request_focus(owner));
            ctx.options_mut(|o| o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never);
        }
        if let Some((tag, deleting)) = definition {
            self.tag_definition = Some(tag_definitions::Editor::new(self.canvas, tag, deleting, self.session.view_identity()));
        }
        self.tag_focus_ids = focus_ids;
        if let Some((tags, untagged)) = filter
            && let Err(e) = self.dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":tags,"untagged":untagged}))
        {
            self.notice = self.notices.error(e.message);
        }
        if let Some(action) = action
            && let Err(e) = self.dispatch_tag_filter(&ctx, action, &json!({}))
        {
            self.notice = self.notices.error(e.message);
        }
        self.apply_tag_frame(&ctx);
        ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| rect.contains(p) && ctx.layer_id_at(p) == Some(area.response.layer_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    fn harness() -> Harness<'static, NodeCraftApp> {
        Harness::builder()
            .with_step_dt(1.0 / 60.0)
            .with_size(Vec2::new(1100.0, 800.0))
            .with_max_steps(160)
            .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), NodeCraftApp::headless().unwrap())
    }
    #[test]
    fn open_filter_keeps_comments_and_format_controls_exposed() {
        let mut app = sample();
        app.selection.only(NodeId::from_bytes([3; 16]));
        app.selection.add(NodeId::from_bytes([4; 16]));
        let mut h = Harness::builder().with_size(Vec2::new(1200.0, 800.0)).with_max_steps(160).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.run();
        for name in ["Comments", "Format selection"] {
            let rect = if name == "Comments" { h.state().comments_toolbar_rect() } else { h.get_by_role_and_label(Role::Button, name).rect() };
            assert!(!h.state().tag_rect().intersects(rect), "{name}: {rect:?}");
        }
        assert!(h.state_mut().comments_enabled(&ctx, "canvas.comments_toggle", &json!({})).is_ok());
        crate::app::topbar_tests::open_entry(&mut h, "Comments");
        h.run();
        assert!(h.state().comments.open && h.state().tag_filter.open);
    }
    #[test]
    fn focused_tag_header_hands_command_f_to_search() {
        let mut h = harness();
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.run();
        h.get_by_role_and_label(Role::Button, "Tag filter · highlight matches").click();
        h.run();
        assert!(h.state().tag_owns_focus(&ctx));
        h.event(egui::Event::Key { key: egui::Key::F, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND });
        h.run();
        assert!(h.state().search.open, "{:?}", h.state().notice);
        assert_eq!(ctx.memory(|m| m.focused()), Some(h.state().search_input_id()));
    }
    /// Two tags on the sample's cards 3 and 4, with the panel open; the card and tag ids.
    fn tagged(size: Vec2, theme: ThemeKind) -> (Harness<'static, NodeCraftApp>, [NodeId; 2], [TagId; 2]) {
        let mut app = sample();
        app.theme = theme;
        let mut h = Harness::builder().with_size(size).with_max_steps(160).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        theme::apply(&h.ctx, theme);
        let (canvas, cards) = (h.state().canvas, [3, 4].map(|n| NodeId::from_bytes([n; 16])));
        let tags = [8, 9].map(|n| TagId::from_bytes([n; 16]));
        for (id, title, color) in [(tags[0], "Blue skies", "blue"), (tags[1], "Orange dust", "orange")] {
            h.state_mut().session.dispatch("tag.put", &json!({"canvas": canvas, "tag": {"id": id, "title": title, "color": color}})).unwrap();
        }
        h.state_mut().session.dispatch("node.tag_set", &json!({"canvas": canvas, "nodes": [cards[0]], "tag": tags[0]})).unwrap();
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.run();
        (h, cards, tags)
    }
    fn click(h: &mut Harness<'static, NodeCraftApp>, role: Role, name: &str) {
        let at = h.get_by_role_and_label(role, name).rect().center();
        press_at(h, at, egui::PointerButton::Primary);
    }
    fn type_in_find(h: &mut Harness<'static, NodeCraftApp>, text: &str) {
        let field = h.get_by_role_and_label(Role::TextInput, "Find a tag").rect().center();
        press_at(h, field, egui::PointerButton::Primary);
        h.event(egui::Event::Text(text.into()));
        h.run();
    }
    #[test]
    fn the_panel_counts_cards_finds_tags_and_says_which_match_it_is_at() {
        for (theme, width) in [(ThemeKind::Dark, 1100.0), (ThemeKind::Light, 480.0)] {
            let (mut h, cards, [blue, orange]) = tagged(Vec2::new(width, 760.0), theme);
            let revision = h.state().session.revision();
            let (blue_row, orange_row) = (format!("{blue}\nBlue skies"), format!("{orange}\nOrange dust"));
            for (name, says) in
                [(&*blue_row, "1 card. Shift+F10: rename or delete"), (&*orange_row, "0 cards. Shift+F10: rename or delete"), ("Untagged", "1 card")]
            {
                let row = h.get_by_role_and_label(Role::CheckBox, name);
                assert_eq!(row.accesskit_node().description().as_deref(), Some(says), "{name}");
                assert!(h.state().tag_rect().contains_rect(row.rect()), "{name}");
            }
            type_in_find(&mut h, "BLUE");
            assert!(h.query_by_label(&orange_row).is_none());
            click(&mut h, Role::CheckBox, &blue_row);
            assert_eq!(h.state().tag_filter.results, vec![cards[0]]);
            click(&mut h, Role::CheckBox, "Untagged");
            assert_eq!(h.state().tag_filter.results, cards);
            for (button, at, says) in [("Previous match", 1, "2 of 2"), ("Next match", 0, "1 of 2"), ("Next match", 1, "2 of 2"), ("Next match", 0, "1 of 2")] {
                click(&mut h, Role::Button, button);
                assert_eq!(h.state().tag_filter.current, Some(cards[at]));
                let status = h.get_by_label(says);
                assert_eq!(status.accesskit_node().live(), egui::accesskit::Live::Polite);
            }
            for button in ["Previous match", "Next match", "Close tags", "Clear tag filter"] {
                let rect = h.get_by_role_and_label(Role::Button, button).rect();
                assert!(h.state().tag_rect().contains_rect(rect), "{button}: {rect:?}");
            }
            click(&mut h, Role::Button, "Clear tag filter");
            assert!(!h.state().tag_filter.active());
            assert_eq!(h.state().session.revision(), revision, "all of that is view state");
        }
    }
    #[test]
    fn an_edit_while_finding_keeps_the_rows_their_counts_and_the_focus() {
        let (mut h, _, [blue, _]) = tagged(Vec2::new(1100.0, 760.0), ThemeKind::Dark);
        type_in_find(&mut h, "blue");
        let canvas = h.state().canvas;
        let row = format!("{blue}\nBlue skies");
        h.get_by_role_and_label(Role::CheckBox, &row).focus();
        h.run();
        for n in 0..3 {
            let title = format!("Edit {n}");
            h.state_mut().session.dispatch("tag.put", &json!({"canvas": canvas, "tag": {"id": TagId::from_bytes([20 + n; 16]), "title": title}})).unwrap();
            for frame in 0..6 {
                h.step();
                let shown = h.get_by_role_and_label(Role::CheckBox, &row);
                assert!(shown.accesskit_node().is_focused(), "edit {n}, frame {frame}");
                assert_eq!(shown.accesskit_node().description().as_deref(), Some("1 card. Shift+F10: rename or delete"), "edit {n}, frame {frame}");
            }
        }
    }
    #[test]
    fn finding_nothing_says_so_through_edits_and_enter_without_matches_is_quiet() {
        let (mut h, _, _) = tagged(Vec2::new(1100.0, 760.0), ThemeKind::Dark);
        type_in_find(&mut h, "zebra");
        // More cards than are counted in one frame.
        let canvas = h.state().canvas;
        let mut project = h.state().session.document().clone();
        let first = project.canvases().get(&canvas).unwrap().nodes().values().next().unwrap().clone();
        let more = (1000u128..2500).map(|n| {
            let mut node = first.clone();
            node.id = NodeId::from_bytes(n.to_be_bytes());
            Change::AddNode { canvas, node }
        });
        nodecraft_graph::Changeset::new(more.collect()).apply(&mut project).unwrap();
        let filter = &mut h.state_mut().tag_filter;
        for revision in 100..130 {
            filter.tick(&project, canvas, revision);
            assert!(filter.listing() && filter.lists_nothing(), "revision {revision}");
        }
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(h.state().notice.is_none(), "{:?}", h.state().notice);
        assert!(h.get_by_role_and_label(Role::TextInput, "Find a tag").is_focused());
    }
    #[test]
    fn the_find_field_steps_through_matches_and_escape_closes_the_panel() {
        let (mut h, cards, _) = tagged(Vec2::new(1100.0, 760.0), ThemeKind::Dark);
        click(&mut h, Role::CheckBox, "Untagged");
        type_in_find(&mut h, "nothing is called this");
        assert!(h.query_by_label("No tag is called that").is_some());
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().tag_filter.current, Some(cards[1]));
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!h.state().tag_filter.open && h.state().tag_filter.active());
    }
    #[test]
    fn palette_ids_are_secure_and_entropy_failure_leaves_document_intact() {
        let mut h = harness();
        let id = *h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().keys().next().unwrap();
        h.state_mut().selection.only(id);
        let before = h.state().session.document().clone();
        let revision = h.state().session.revision();
        crate::ids::FAIL_ENTROPY.with(|v| v.set(true));
        let result = h.state_mut().apply_tag_action(TagAction::Palette(0));
        crate::ids::FAIL_ENTROPY.with(|v| v.set(false));
        assert!(result.is_err());
        assert_eq!(h.state().session.document(), &before);
        assert_eq!(h.state().session.revision(), revision);
        assert!(h.state().selection.contains(id));
        h.state_mut().apply_tag_action(TagAction::Palette(0)).unwrap();
        let tag = h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().get(&id).unwrap().tag.unwrap();
        assert_eq!(tag.as_bytes().get(6).unwrap() >> 4, 4);
        assert_eq!(tag.as_bytes().get(8).unwrap() >> 6, 2);
    }
    #[test]
    #[ignore = "manual public-safe PR evidence"]
    fn render_tag_review_evidence() {
        let folder = std::path::PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
        std::fs::create_dir_all(&folder).unwrap();
        let mut h = Harness::builder()
            .wgpu()
            .with_size(Vec2::new(1200.0, 800.0))
            .with_max_steps(160)
            .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), sample());
        theme::apply(&h.ctx, ThemeKind::Dark);
        h.run();
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
        h.run();
        h.render().unwrap().save(folder.join("before.png")).unwrap();
        let ids: Vec<_> = h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().keys().copied().take(2).collect();
        for id in ids {
            h.state_mut().selection.add(id);
        }
        h.state_mut().apply_tag_action(TagAction::Palette(2)).unwrap();
        h.run();
        let tag = *h.state().session.document().canvases().get(&h.state().canvas).unwrap().tags().keys().next().unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[tag],"untagged":false})).unwrap();
        h.run();
        h.render().unwrap().save(folder.join("dark.png")).unwrap();
        h.state_mut().theme = ThemeKind::Light;
        theme::apply(&ctx, ThemeKind::Light);
        h.run();
        h.render().unwrap().save(folder.join("light.png")).unwrap();
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        h.run();
        assert!(h.state().session.document().canvases().get(&h.state().canvas).unwrap().tags().is_empty());
        h.render().unwrap().save(folder.join("undo.png")).unwrap();
    }
    #[test]
    fn bulk_palette_assignment_is_one_undo_and_view_commands_preserve_history() {
        let mut h = harness();
        let ctx = h.ctx.clone();
        let original = h.state().session.document().clone();
        let id = *original.canvases().get(&h.state().canvas).unwrap().nodes().keys().next().unwrap();
        h.state_mut().selection.only(id);
        h.state_mut().apply_tag_action(TagAction::Palette(5)).unwrap();
        let revision = h.state().session.revision();
        let tagged = h.state().session.document().clone();
        let tag = tagged.canvases().get(&h.state().canvas).unwrap().nodes().get(&id).unwrap().tag.unwrap();
        h.run();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[tag],"untagged":false})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_next", &json!({})).unwrap();
        h.run();
        assert_eq!(h.state().tag_filter.current, Some(id));
        assert!(h.state().selection.contains(id));
        assert_eq!(h.state().session.revision(), revision);
        assert_eq!(h.state().session.document(), &tagged);
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!h.state().tag_filter.open);
        assert!(h.state().tag_filter.active());
        assert!(h.state().selection.contains(id));
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        assert_eq!(h.state().session.document(), &original);
    }
    #[test]
    fn actual_filter_button_opens_and_unrelated_editor_prevents_focus_theft() {
        let mut h = harness();
        crate::app::topbar_tests::open_entry(&mut h, "Tag filter");
        h.run();
        assert!(h.state().tag_filter.open);
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!h.state().tag_filter.open);
        h.get_by_role_and_label(Role::TextInput, "Text").click();
        h.run();
        h.event(egui::Event::Text("dirty draft".into()));
        h.run();
        let original = h.state().session.document().clone();
        let ctx = h.ctx.clone();
        assert!(h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).is_err());
        assert!(canvas::text_input_focused(&ctx));
        assert_eq!(h.state().session.document(), &original);
    }
    #[test]
    fn headless_commands_unsupported_and_host_resources_restore() {
        let mut h = harness();
        assert!(h.state_mut().session.dispatch("canvas.tag_filter_open", &json!({})).is_err());
        let ctx = h.ctx.clone();
        let prior =
            TagFilterContext { canvas: h.state().canvas, viewport_available: false, blocked: true, open: false, active: false, scanning: false, matches: 0 };
        h.state_mut().session.swap_resource(Some(prior));
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        let restored = h.state_mut().session.swap_resource::<TagFilterContext>(None).unwrap();
        assert!(restored.blocked);
        assert!(!restored.viewport_available);
    }
    fn press_at(h: &mut Harness<'static, NodeCraftApp>, pos: Pos2, button: egui::PointerButton) {
        h.hover_at(pos);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE });
            // A tooltip that is due keeps `run` going until the press is too long for a click.
            h.step();
        }
        h.run();
    }
    fn sample() -> NodeCraftApp {
        let base = NodeCraftApp::headless().unwrap();
        let c = base.canvas;
        let mut p = base.session.document().clone();
        let first = p.canvases().get(&c).unwrap().nodes().values().next().unwrap().clone();
        let mut changes = Vec::new();
        for (n, x) in [(3, -220.0), (4, 220.0)] {
            let mut node = first.clone();
            node.id = NodeId::from_bytes([n; 16]);
            node.pos.x = x;
            node.title = format!("Card {n}");
            node.params.insert("text".into(), Value::Text(format!("Public sample {n}")));
            changes.push(if n == 3 { Change::SetNode { canvas: c, node } } else { Change::AddNode { canvas: c, node } });
        }
        nodecraft_graph::Changeset::new(changes).apply(&mut p).unwrap();
        NodeCraftApp::from_session(Session::new(p).unwrap(), c).unwrap()
    }
    #[test]
    fn real_context_menu_tags_multiple_selected_cards_and_right_click_preserves_selection() {
        let mut h =
            Harness::builder().with_size(Vec2::new(1200.0, 800.0)).with_max_steps(160).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), sample());
        let ids = BTreeSet::from([NodeId::from_bytes([3; 16]), NodeId::from_bytes([4; 16])]);
        h.state_mut().selection.replace(ids.clone());
        h.run();
        let original = h.state().session.document().clone();
        let point = crate::app::tests::card_grip(h.state(), NodeId::from_bytes([3; 16]));
        press_at(&mut h, point, egui::PointerButton::Secondary);
        assert_eq!(h.state().selection.nodes(), &ids);
        h.get_by_label("Tag selected cards").click();
        h.run();
        h.get_by_label("Blue").click();
        h.run();
        assert_eq!(h.state().session.revision(), 1);
        let c = h.state().session.document().canvases().get(&h.state().canvas).unwrap();
        let tag = c.nodes().get(&NodeId::from_bytes([3; 16])).unwrap().tag;
        assert!(tag.is_some());
        assert_eq!(c.nodes().get(&NodeId::from_bytes([4; 16])).unwrap().tag, tag);
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        assert_eq!(h.state().session.document(), &original);
    }
    #[test]
    fn actual_disabled_button_preserves_dirty_parameter_and_title_and_restores_focus_policy() {
        for title in [false, true] {
            let mut h = harness();
            // The chip of an active filter is the button in the frame.
            let ctx = h.ctx.clone();
            h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags": [], "untagged": true})).unwrap();
            h.run();
            if title {
                let rect = *h.state().painted.values().next().unwrap();
                let point = crate::app::tests::title_in(h.state().view.rect_to_screen(h.state().viewport.min, rect));
                h.hover_at(point);
                h.step();
                for _ in 0..2 {
                    for pressed in [true, false] {
                        h.event(egui::Event::PointerButton { pos: point, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                        h.step();
                    }
                }
                h.run();
            } else {
                h.get_by_role_and_label(Role::TextInput, "Text").click();
                h.run();
            }
            h.event(egui::Event::Text("uncommitted private draft".into()));
            h.run();
            let owner = h.ctx.memory(|m| m.focused()).unwrap();
            let policy = h.ctx.options(|o| o.input_options.surrender_focus_on);
            let original = h.state().session.document().clone();
            let point = h.get_by_role_and_label(Role::Button, &format!("Tag filter ({} matches)", h.state().tag_filter.results.len())).rect().center();
            press_at(&mut h, point, egui::PointerButton::Primary);
            assert_eq!(h.ctx.memory(|m| m.focused()), Some(owner));
            assert!(!h.state().tag_filter.open);
            assert_eq!(h.state().session.document(), &original);
            assert_eq!(h.ctx.options(|o| o.input_options.surrender_focus_on), policy);
            // A real context-menu opening also leaves the draft uncommitted and tagging disabled.
            let rect = *h.state().painted.values().next().unwrap();
            let point = crate::app::tests::grip(h.state().view.rect_to_screen(h.state().viewport.min, rect), h.state().view.zoom);
            press_at(&mut h, point, egui::PointerButton::Secondary);
            assert_eq!(h.state().session.document(), &original);
            assert!(!h.state().session.can_undo());
        }
    }
    #[test]
    fn same_id_revision_empty_session_replacement_resets_cached_tags_and_pending_navigation() {
        use nodecraft_graph::Tag;
        let mut h = harness();
        let c = h.state().canvas;
        let mut p = h.state().session.document().clone();
        let ids: Vec<_> = p.canvases().get(&c).unwrap().nodes().keys().copied().collect();
        for id in ids {
            Change::RemoveNode { canvas: c, id }.apply(&mut p).unwrap();
        }
        let t = TagId::from_bytes([8; 16]);
        Change::PutTag { canvas: c, tag: Tag { id: t, title: "Old".into(), color: None } }.apply(&mut p).unwrap();
        h.state_mut().session = Session::new(p.clone()).unwrap();
        h.run();
        assert_eq!(h.state().tag_filter.presentation, vec![t]);
        h.state_mut().tag_filter.set(BTreeSet::from([t]), false);
        h.state_mut().tag_filter.advance(false);
        Change::RemoveTag { canvas: c, id: t }.apply(&mut p).unwrap();
        let new = TagId::from_bytes([9; 16]);
        Change::PutTag { canvas: c, tag: Tag { id: new, title: "New".into(), color: None } }.apply(&mut p).unwrap();
        h.state_mut().session = Session::new(p).unwrap();
        h.run();
        assert_eq!(h.state().tag_filter.presentation, vec![new]);
        assert!(!h.state().tag_filter.active());
        assert_eq!(h.state().tag_filter.frame_request, None);
    }
    #[test]
    fn long_duplicate_labels_use_virtualized_rows_and_stable_exact_ids() {
        let mut h = harness();
        let c = h.state().canvas;
        let mut p = h.state().session.document().clone();
        let changes = (1u128..=100)
            .map(|n| Change::PutTag {
                canvas: c,
                tag: nodecraft_graph::Tag { id: TagId::from_bytes(n.to_be_bytes()), title: ("Long\nTitle ".repeat(300)), color: Some("future-color".into()) },
            })
            .collect();
        nodecraft_graph::Changeset::new(changes).apply(&mut p).unwrap();
        h.state_mut().replace_session(Session::new(p).unwrap(), c).unwrap();
        h.run();
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.run();
        let prefix = label(&"Long\nTitle ".repeat(300));
        let first = h.get_by_label(&format!("{}\n{prefix}", TagId::from_bytes(1u128.to_be_bytes()))).rect();
        let second = h.get_by_label(&format!("{}\n{prefix}", TagId::from_bytes(2u128.to_be_bytes()))).rect();
        let row_height = h.state().theme.tokens().control_height;
        assert!((first.height() - row_height).abs() < 0.1);
        assert!(second.top() - first.top() >= row_height);
        let last_id = TagId::from_bytes(100u128.to_be_bytes());
        let last_label = format!("{last_id}\n{prefix}");
        assert!(h.query_by_label(&last_label).is_none());
        let revision = h.state().session.revision();
        h.hover_at(first.center());
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            delta: Vec2::new(0.0, -10_000.0),
            modifiers: egui::Modifiers::NONE,
        });
        h.run();
        let last = h.get_by_label(&last_label).rect();
        assert!((last.height() - row_height).abs() < 0.1);
        assert!(h.state().tag_rect().contains(last.center()));
        h.get_by_label(&last_label).click();
        h.run();
        assert_eq!(h.state().tag_filter.tags, BTreeSet::from([last_id]));
        assert_eq!(h.state().session.revision(), revision);
    }
    #[test]
    fn expanded_disabled_header_controls_and_background_preserve_dirty_editor() {
        for target in 0..3 {
            let mut h = harness();
            let ctx = h.ctx.clone();
            h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
            h.run();
            h.get_by_role_and_label(Role::TextInput, "Text").click();
            h.run();
            h.event(egui::Event::Text("uncommitted expanded draft".into()));
            h.run();
            let original = h.state().session.document().clone();
            let owner = ctx.memory(|m| m.focused()).unwrap();
            let policy = ctx.options(|o| o.input_options.surrender_focus_on);
            let point = match target {
                0 => h.get_by_role_and_label(Role::Button, "Tag filter · highlight matches").rect().center(),
                1 => h.get_by_role_and_label(Role::Button, "Clear tag filter").rect().center(),
                _ => h.state().tag_rect().left_bottom() + Vec2::new(10.0, -10.0),
            };
            press_at(&mut h, point, egui::PointerButton::Primary);
            assert_eq!(ctx.memory(|m| m.focused()), Some(owner));
            assert_eq!(h.state().session.document(), &original);
            assert_eq!(ctx.options(|o| o.input_options.surrender_focus_on), policy);
            assert!(h.state().drag.is_none());
            assert!(h.state().marquee.is_none());
        }
    }
    #[test]
    fn supported_session_replacement_reinstalls_all_live_services_and_discards_old_mailboxes() {
        let mut h = harness();
        let ctx = h.ctx.clone();
        h.state_mut().selection.add(NodeId::from_bytes([3; 16]));
        *h.state().tag_mailbox.borrow_mut() = Some(json!({"action":"next"}));
        h.state_mut().theme = ThemeKind::Light;
        let replacement = sample();
        let c = replacement.canvas;
        h.state_mut().replace_session(Session::new(replacement.session.document().clone()).unwrap(), c).unwrap();
        h.run();
        assert_eq!(h.state().theme, ThemeKind::Light);
        assert!(h.state().selection.is_empty());
        assert!(h.state().tag_mailbox.borrow().is_none());
        assert!(h.state().editors.is_empty() || !h.state().text_focused);
        h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[],"untagged":true})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_next", &json!({})).unwrap();
        h.run();
        assert!(h.state().tag_filter.current.is_some());
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_close", &json!({})).unwrap();
        h.run();
        h.state_mut().dispatch_search(&ctx, "canvas.search_open", &json!({})).unwrap();
        h.state_mut().dispatch_search(&ctx, "canvas.search_query", &json!({"query":"Public sample"})).unwrap();
        h.run();
        assert_eq!(h.state().search.results.len(), 2);
        h.state_mut().dispatch_search(&ctx, "canvas.search_close", &json!({})).unwrap();
        h.run();
        h.state_mut().dispatch_navigation(&ctx, "canvas.fit_all", &json!({})).unwrap();
        assert_eq!(h.state().session.revision(), 0);
    }
    #[test]
    fn latest_explicit_search_or_tag_jump_cancels_competing_pending_navigation() {
        let mut h =
            Harness::builder().with_size(Vec2::new(1200.0, 800.0)).with_max_steps(160).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), sample());
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_search(&ctx, "canvas.search_open", &json!({})).unwrap();
        h.state_mut().dispatch_search(&ctx, "canvas.search_query", &json!({"query":"sample 4"})).unwrap();
        assert!(h.state().search.scanning);
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[],"untagged":true})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_next", &json!({})).unwrap();
        h.run();
        assert!(h.state().tag_owns_focus(&ctx), "the later panel open retains focus");
        let first = NodeId::from_bytes([3; 16]);
        assert!(
            h.state().selection.contains(first),
            "selected {:?}, tag current {:?}, frame {:?}, search current {:?}, notice {:?}",
            h.state().selection.nodes(),
            h.state().tag_filter.current,
            h.state().tag_filter.frame_request,
            h.state().search.current,
            h.state().notice
        );
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_close", &json!({})).unwrap();
        h.run();
        assert!(
            h.state().selection.contains(first),
            "selected {:?}, tag current {:?}, frame {:?}, search current {:?}, notice {:?}",
            h.state().selection.nodes(),
            h.state().tag_filter.current,
            h.state().tag_filter.frame_request,
            h.state().search.current,
            h.state().notice
        );
        h.state_mut().tag_filter.set(BTreeSet::new(), false);
        h.state_mut().tag_filter.set(BTreeSet::new(), true);
        h.state_mut().tag_filter.advance(false);
        h.state_mut().dispatch_search(&ctx, "canvas.search_next", &json!({})).unwrap();
        h.run();
        assert!(h.state().selection.contains(NodeId::from_bytes([4; 16])));
        assert_eq!(h.state().tag_filter.frame_request, None);
        assert_eq!(h.state().session.revision(), 0);
    }
    #[test]
    fn same_frame_clear_cancels_a_just_completed_old_filter_jump() {
        let mut h =
            Harness::builder().with_size(Vec2::new(1200.0, 800.0)).with_max_steps(160).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), sample());
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.run();
        let selected = NodeId::from_bytes([4; 16]);
        h.state_mut().selection.only(selected);
        // Something is highlighted already: with nothing to clear the button is off.
        assert!(h.get_by_role_and_label(Role::Button, "Clear tag filter").accesskit_node().is_disabled());
        let (tag, on) = (TagId::from_bytes([77; 16]), h.state().canvas);
        h.state_mut().session.dispatch("tag.put", &json!({"canvas": on, "tag": {"id": tag, "title": "Unused"}})).unwrap();
        let revision = h.state().session.revision();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[tag],"untagged":false})).unwrap();
        h.run();
        let point = h.get_by_role_and_label(Role::Button, "Clear tag filter").rect().center();
        h.hover_at(point);
        h.run();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[],"untagged":true})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_next", &json!({})).unwrap();
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: point, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        }
        h.run();
        assert!(!h.state().tag_filter.active());
        assert!(
            h.state().selection.contains(selected),
            "selection {:?}; filter current {:?}; frame {:?}",
            h.state().selection.nodes(),
            h.state().tag_filter.current,
            h.state().tag_filter.frame_request
        );
        assert_eq!(h.state().session.revision(), revision);
    }
    #[test]
    fn narrow_populated_discussions_and_tags_never_cover_framed_cards() {
        let mut h =
            Harness::builder().with_size(Vec2::new(520.0, 900.0)).with_max_steps(160).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), sample());
        let canvas = h.state().canvas;
        h.state_mut().session.dispatch("comment.create",&json!({"canvas":canvas,"id":nodecraft_types::CommentId::from_bytes([80;16]),"text":"A populated discussion panel with a visible thread","pos":{"x":0,"y":0}})).unwrap();
        h.state_mut().comments.open = true;
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[],"untagged":true})).unwrap();
        h.run();
        let before = h.state().session.document().clone();
        let revision = h.state().session.revision();
        for command in ["canvas.tag_filter_next", "canvas.tag_filter_previous"] {
            h.state_mut().dispatch_tag_filter(&ctx, command, &json!({})).unwrap();
            h.run();
            let app = h.state();
            let id = app.tag_filter.current.unwrap();
            let body = app.navigation.geometry.rects[&id];
            let decorated = crate::navigation::decorated(body, app.theme.tokens());
            let screen = app.view.rect_to_screen(app.viewport.min, decorated);
            assert!(app.viewport.contains_rect(screen), "{screen:?}");
            assert!(!screen.intersects(app.tag_rect()), "card{screen:?}, tags{:?}", app.tag_rect());
            assert!(!screen.intersects(app.discussion_rect()), "card{screen:?}, comments{:?}", app.discussion_rect());
            assert_eq!(app.session.document(), &before);
            assert_eq!(app.session.revision(), revision);
        }
    }
    #[test]
    fn narrow_viewport_tag_jump_uses_actual_card_geometry_and_theme_markers_are_distinct() {
        let mut h =
            Harness::builder().with_size(Vec2::new(520.0, 760.0)).with_max_steps(160).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), sample());
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[],"untagged":true})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_next", &json!({})).unwrap();
        h.run();
        let id = h.state().tag_filter.current.unwrap();
        let body = h.state().navigation.geometry.rects[&id];
        let screen = h.state().view.rect_to_screen(h.state().viewport.min, crate::navigation::decorated(body, h.state().theme.tokens()));
        assert!(!screen.intersects(h.state().tag_rect()));
        assert!(screen.left() >= h.state().viewport.left());
        assert!(screen.right() <= h.state().viewport.right());
        for (color, _) in PALETTE {
            assert_ne!(theme::DARK.tag_color(Some(color)), theme::LIGHT.tag_color(Some(color)));
        }
        assert_eq!(theme::DARK.tag_color(Some("unknown")), theme::DARK.text_muted);
    }
}
