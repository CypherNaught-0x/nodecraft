//! What a card's right-click menu offers, and what a click in it does once the frame no longer
//! borrows the canvas. The groups come in this order: save its result, what only this kind of card
//! can do, what every card can do, select, and lay the selection out.
use super::{
    NodeCraftApp, SelectQuery, batch_review, bypass, element_library_view, elements, fields, image_tools, mask_editor, media_fixes, publish_technique, reader,
    styles, tags, technique_menu,
};
use crate::{icons::Icon, selection, stock::StockUi as _, theme::Tokens};
use nodecraft_engine::Session;
use nodecraft_graph::{Canvas, Node};
use nodecraft_types::{NodeId, TagId};

/// What was clicked. Those that move the view or the input check once more that the menu still has
/// them: they carry its popup.
pub(super) enum Action {
    Save(NodeId, crate::history::HistoryIntent),
    Layout(&'static str, egui::Id),
    Tidy(egui::Id),
    Comment(NodeId, egui::Id),
    /// Run the selection and what follows it.
    FromHere,
    /// Bypass these, or switch that off.
    Bypass(Vec<NodeId>, bool),
    Tag(tags::TagAction),
    Field(fields::FieldAction),
    Select(SelectQuery),
    ImageTool(image_tools::Request),
    Media(media_fixes::Fix),
    Split(NodeId, u32, u32),
    #[cfg(not(target_arch = "wasm32"))]
    ComfyServer(NodeId, Option<String>),
    #[cfg(not(target_arch = "wasm32"))]
    ProviderKey(NodeId, Option<String>),
    ComfyFields(NodeId),
    Read(NodeId),
    /// The editor of its kind, or the shader it holds put to use.
    Edit(NodeId),
    Present(Option<NodeId>),
    Timeline(NodeId),
    Mask(NodeId),
    Element,
    ElementLibrary(element_library_view::CardAction),
    Style(styles::StyleAction),
    Technique(technique_menu::TechniqueAction),
    /// Publish the selection: as a new Technique, or as the next version of this one.
    Publish(Option<nodecraft_types::TechniqueId>),
    Review(NodeId),
    /// The pictures of the two selected cards.
    Compare,
}

/// What has to be free for some of the rows.
#[derive(Clone, Copy)]
pub(super) struct Allowed {
    pub save: bool,
    pub layout: bool,
    pub tidy: bool,
    pub comment: bool,
    pub tag: bool,
}

/// The size a grid is split into, and the lines the card draws over its image meanwhile.
pub(super) struct Split<'a> {
    pub size: &'a mut (u32, u32),
    pub seen: &'a mut Option<(NodeId, u32, u32)>,
    pub shown: Option<(NodeId, u32, u32)>,
}

pub(super) struct CardMenu<'a> {
    pub session: &'a Session,
    pub canvas: &'a Canvas,
    pub node: &'a Node,
    /// What its kind is called.
    pub label: &'a str,
    pub selection: &'a selection::Selection,
    pub targets: &'a crate::result_save::Targets,
    pub include_recipe: bool,
    pub tags: &'a [TagId],
    pub library: &'a element_library_view::ElementLibraryView,
    #[cfg(not(target_arch = "wasm32"))]
    pub servers: &'a super::comfy_server::ServerChoices,
    #[cfg(not(target_arch = "wasm32"))]
    pub keys: &'a super::named_key_menu::KeyChoices,
    pub split: Split<'a>,
    pub owner: egui::Id,
    pub allowed: Allowed,
}

/// Draws `add`'s rows and a line under them, when there are any.
fn group(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let before = ui.min_rect().bottom();
    add(ui);
    if ui.min_rect().bottom() > before {
        ui.menu_line();
    }
}

impl CardMenu<'_> {
    pub(super) fn show(mut self, ui: &mut egui::Ui, t: &Tokens) -> Option<Action> {
        let mut action = None;
        ui.add_enabled_ui(self.allowed.save, |ui| {
            action = crate::result_save::menu(ui, self.targets, self.include_recipe, t).map(|intent| Action::Save(self.node.id, intent));
        });
        action = self.details(ui).or(action);
        // As in the bar for them: only where there are two pictures.
        if super::viewer::two_of(self.canvas, self.selection).is_ok() && ui.menu_row(Icon::Image, "Compare the two pictures", None).clicked() {
            action = Some(Action::Compare);
        }
        ui.menu_line();
        group(ui, |ui| action = self.own(ui, t).or(action.take()));
        action = self.shared(ui, t).or(action);
        ui.menu_line();
        action = self.select(ui).or(action);
        ui.menu_line();
        ui.menu_head("Format selection");
        ui.add_enabled_ui(self.allowed.layout, |ui| {
            for (icon, name, mode) in [(Icon::Table, "Grid", "grid"), (Icon::Technique, "Dependency order", "layered")] {
                let row = ui.menu_row(icon, name, None).on_disabled_hover_text("Select at least two cards first");
                if row.clicked() {
                    action = Some(Action::Layout(mode, self.owner));
                }
            }
        });
        ui.menu_line();
        ui.menu_head("Canvas");
        ui.add_enabled_ui(self.allowed.tidy, |ui| {
            if ui.menu_row(Icon::Tidy, super::layout::TIDY, None).on_hover_text(super::layout::ABOUT_TIDY).clicked() {
                action = Some(Action::Tidy(self.owner));
            }
        });
        // A choice of a whole card is over with the click, whatever the row was.
        if action.is_some() {
            ui.close();
        }
        action
    }

    /// What the result was made with that was clicked on, or that the card uses.
    fn details(&self, ui: &mut egui::Ui) -> Option<Action> {
        use crate::history::{DETAILS, DETAILS_ABOUT, HistoryIntent};
        let used = self.node.active.filter(|active| self.node.history.iter().any(|result| result.id == *active))?;
        let clicked = ui.menu_row(Icon::Info, DETAILS, None).on_hover_text(DETAILS_ABOUT).clicked();
        let intent = match self.targets.as_deref() {
            Ok([only]) => HistoryIntent::Details { generation: only.generation, port: only.port.clone(), item: only.item },
            _ => HistoryIntent::Details { generation: used, port: None, item: None },
        };
        clicked.then_some(Action::Save(self.node.id, intent))
    }

    /// What only this kind of card can do.
    fn own(&mut self, ui: &mut egui::Ui, t: &Tokens) -> Option<Action> {
        let (canvas, node, id) = (self.canvas, self.node, self.node.id);
        let catalog = self.session.generation_catalog().ok();
        let mut action = None;
        let mut row = |ui: &mut egui::Ui, icon, name: &str, hint: &str, why_not: Option<&str>, then: Action| {
            let row = ui.menu_row(icon, name, why_not);
            let row = if hint.is_empty() { row } else { row.on_hover_text(hint) };
            if row.clicked() {
                action = Some(then);
            }
        };
        match node.kind.as_str() {
            nodecraft_nodes::comfy_workflow::ID => row(ui, Icon::Sliders, "Edit workflow fields…", "", None, Action::ComfyFields(id)),
            nodecraft_nodes::document::SOURCE => row(ui, Icon::Document, "Read PDF…", "", None, Action::Read(id)),
            nodecraft_nodes::layers::ID => row(ui, Icon::Copy, "Edit layers…", "", None, Action::Edit(id)),
            nodecraft_nodes::shader::ID => {
                row(ui, Icon::Wand, "Edit shader…", "Edit its WGSL and sliders, or ask a model to write it", None, Action::Edit(id));
            }
            nodecraft_nodes::deck::ID => {
                row(ui, Icon::Document, "Edit slides…", "", None, Action::Edit(id));
                row(ui, Icon::Play, "Present", "Show the slides full-window; Esc leaves", None, Action::Present(Some(id)));
            }
            nodecraft_nodes::timeline::ID => row(ui, Icon::Video, "Edit timeline…", "", None, Action::Timeline(id)),
            nodecraft_nodes::mask::ID => row(ui, Icon::Style, "Paint mask…", "", None, Action::Mask(id)),
            _ => {}
        }
        if reader::reads_pages(node) {
            let why_not = reader::source_of(canvas, id).is_none().then_some("Connect a PDF first");
            row(ui, Icon::Document, "Choose pages…", "", why_not, Action::Read(id));
        }
        if nodecraft_engine::shader_assist_cmds::written_for(node).is_some() {
            let hint = "Store this answer as the shader of the card it was written for; one undo step";
            row(ui, Icon::Wand, "Use as shader", hint, node.active.is_none().then_some("Run the card first"), Action::Edit(id));
        }
        if batch_review::reviewable(node) {
            row(ui, Icon::Table, "Review items…", "Step through each batch item's result, or see every combination", None, Action::Review(id));
        }
        if let Some(fix) = media_fixes::menu(ui, node) {
            action = Some(Action::Media(fix));
        }
        if node.kind != nodecraft_nodes::mask::ID
            && let Some(from) = image_tools::output(node)
            && let Ok(entries) = nodecraft_engine::image_tool_cmds::menu(canvas, catalog, &from)
        {
            ui.submenu(Icon::Wand, "Image tools", t.file_menu_width, |ui| {
                action = self.image_tools(ui, &entries, &from, t).or(action.take());
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(server) = super::comfy_server::card_menu(ui, node, catalog, self.servers, t) {
            action = Some(Action::ComfyServer(id, server));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(key) = super::named_key_menu::card_menu(ui, node, catalog, self.keys, t) {
            action = Some(Action::ProviderKey(id, key));
        }
        if node.kind == nodecraft_nodes::element::ID
            && let Some(chosen) = element_library_view::menu(ui, self.library, node)
        {
            action = Some(Action::ElementLibrary(chosen));
        }
        if let Some(chosen) = styles::menu(ui, canvas, catalog, self.session.assets(), node, t) {
            action = Some(Action::Style(chosen));
        }
        if let Some(chosen) = technique_menu::menu(ui, self.session.document(), node) {
            action = Some(Action::Technique(chosen));
        }
        action
    }

    fn image_tools(
        &mut self,
        ui: &mut egui::Ui,
        entries: &[nodecraft_engine::image_tool_cmds::Entry],
        from: &nodecraft_graph::Endpoint,
        t: &Tokens,
    ) -> Option<Action> {
        let has_image = nodecraft_engine::split::image_of(self.node).is_some();
        let mut action = None;
        for entry in entries {
            if entry.tool != nodecraft_engine::image_tool_cmds::Tool::SplitGrid {
                if let Some(request) = image_tools::row(ui, entry, self.node, from, has_image, t) {
                    action = Some(Action::ImageTool(request));
                }
                continue;
            }
            if !has_image || entry.reason.is_some() {
                ui.menu_row(Icon::Table, entry.tool.label(), Some(entry.reason.as_deref().unwrap_or("Run or load the image first")));
                continue;
            }
            ui.submenu(Icon::Table, entry.tool.label(), t.file_menu_width, |ui| {
                if self.split_size(ui, t) {
                    let (rows, columns) = *self.split.size;
                    action = Some(Action::Split(self.node.id, rows, columns));
                }
            });
        }
        action
    }

    /// The rows and columns to split into; whether to do it.
    fn split_size(&mut self, ui: &mut egui::Ui, t: &Tokens) -> bool {
        let (rows, columns) = &mut *self.split.size;
        let side = 1..=nodecraft_engine::split::MAX_SIDE;
        egui::Frame::NONE.inner_margin(t.space_s).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = t.space_s;
            ui.add_field(egui::DragValue::new(rows).range(side.clone()).prefix("Rows: "));
            ui.add_field(egui::DragValue::new(columns).range(side).prefix("Columns: "));
        });
        // The card draws these lines over its image while the menu is open.
        *self.split.seen = Some((self.node.id, *rows, *columns));
        if self.split.shown != *self.split.seen {
            ui.ctx().request_repaint();
        }
        let tiles = rows.saturating_mul(*columns);
        let most = nodecraft_engine::split::MAX_TILES;
        let why_not = (tiles > most).then(|| format!("At most {most} tiles"));
        ui.menu_row(Icon::Check, &format!("Split into {tiles} images"), why_not.as_deref()).clicked()
    }

    /// What every card can do.
    fn shared(&self, ui: &mut egui::Ui, t: &Tokens) -> Option<Action> {
        let mut action = None;
        if self.canvas.kind() == nodecraft_graph::CanvasKind::Canvas {
            let row = ui.menu_row(Icon::Run, &bypass::row(bypass::FROM_HERE, self.selection.nodes().len()), None);
            if row.on_hover_text(bypass::ABOUT_FROM_HERE).clicked() {
                action = Some(Action::FromHere);
            }
        }
        if let Some((nodes, on)) = bypass::switch(self.canvas, self.session.kinds(), self.selection.nodes()) {
            let (name, about) = if on { (bypass::BYPASS, bypass::ABOUT_BYPASS) } else { (bypass::UNBYPASS, bypass::ABOUT_UNBYPASS) };
            if ui.menu_row(Icon::Bypass, &bypass::row(name, nodes.len()), None).on_hover_text(about).clicked() {
                action = Some(Action::Bypass(nodes, on));
            }
        }
        ui.add_enabled_ui(self.allowed.comment, |ui| {
            if ui.menu_row(Icon::Comments, "Comment on this card", None).clicked() {
                action = Some(Action::Comment(self.node.id, self.owner));
            }
        });
        ui.add_enabled_ui(self.allowed.tag, |ui| {
            if let Some(chosen) = tags::tag_menu(ui, self.canvas, self.selection, t, self.tags) {
                action = Some(Action::Tag(chosen));
            }
            if let Some(chosen) = fields::card_menu(ui, self.canvas, self.selection, t) {
                action = Some(Action::Field(chosen));
            }
        });
        if !elements::sources(self.canvas, self.selection.nodes()).is_empty() {
            let row = ui.menu_row(Icon::Elements, "Make Element from selection", None);
            if row.on_hover_text("A reusable subject prompts can mention by #name").clicked() {
                action = Some(Action::Element);
            }
        }
        if let Some(technique) = publish_technique::menu(ui, self.session.document(), self.canvas.id()) {
            action = Some(Action::Publish(technique));
        }
        if self.node.kind != nodecraft_nodes::deck::ID {
            let row = ui.menu_row(Icon::Play, "Present selection", None);
            if row.on_hover_text("Make a deck with a slide per selected card, and show it").clicked() {
                action = Some(Action::Present(None));
            }
        }
        action
    }

    fn select(&self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        for (name, query) in [("Select upstream", SelectQuery::Upstream), ("Select downstream", SelectQuery::Downstream)] {
            let icon = if matches!(query, SelectQuery::Upstream) { Icon::Left } else { Icon::Right };
            if ui.menu_row(icon, name, None).clicked() {
                action = Some(Action::Select(query));
            }
        }
        if ui.menu_row(Icon::Queue, &format!("Select all {} cards", self.label), None).clicked() {
            action = Some(Action::Select(SelectQuery::Kind(self.node.kind.clone())));
        }
        action
    }
}

impl NodeCraftApp {
    /// Does what a card's menu asked for. [`Action::Save`] is the history's, which the caller has.
    pub(super) fn card_menu_action(&mut self, ctx: &egui::Context, action: Action) {
        let t = self.theme.tokens();
        match action {
            Action::Save(..) => {}
            Action::Layout(mode, owner) => self.apply_layout_menu(ctx, mode, owner),
            Action::Tidy(owner) => {
                self.tidy_up(ctx, Some(owner));
            }
            Action::Comment(node, owner) => self.compose_on_node(ctx, node, Some(owner)),
            Action::FromHere => {
                self.run_from_here();
            }
            Action::Bypass(nodes, on) => {
                self.set_bypass(nodes, on);
            }
            Action::Tag(action) => {
                if let Err(error) = self.apply_tag_action(action) {
                    self.notice = self.notices.error(error.message);
                }
                ctx.request_repaint();
            }
            Action::Field(action) => {
                self.field_card_action(action);
                ctx.request_repaint();
            }
            Action::Select(query) => {
                let Some(canvas) = self.session.document().canvases().get(&self.canvas) else { return };
                let chosen = match query {
                    SelectQuery::Upstream => selection::upstream(canvas, self.selection.nodes()),
                    SelectQuery::Downstream => selection::downstream(canvas, self.selection.nodes()),
                    SelectQuery::Kind(kind) => selection::of_kind(canvas, &kind),
                };
                self.selection.replace(chosen);
            }
            Action::ImageTool(request) => self.image_tool(request),
            Action::Media(fix) => self.media_fix(fix),
            Action::Split(node, rows, columns) => self.split_grid(node, rows, columns, t),
            #[cfg(not(target_arch = "wasm32"))]
            Action::ComfyServer(node, server) => {
                if let Err(error) = self.use_comfy_server(node, server) {
                    self.notice = self.notices.error(error.message);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Action::ProviderKey(node, key) => {
                if let Err(error) = self.use_provider_key(node, key) {
                    self.notice = self.notices.error(error.message);
                }
            }
            Action::ComfyFields(node) => self.open_comfy_mapping(node),
            Action::Read(node) => self.open_reader(node),
            Action::Edit(node) => {
                let found = self.session.document().canvases().get(&self.canvas).and_then(|c| c.nodes().get(&node));
                let kind = found.map(|n| n.kind.clone());
                let shader_for = found.and_then(nodecraft_engine::shader_assist_cmds::written_for);
                match (kind.as_deref(), shader_for) {
                    (Some(nodecraft_nodes::deck::ID), _) => self.open_deck_editor(node),
                    (Some(nodecraft_nodes::shader::ID), _) => self.open_shader_editor(node),
                    (_, Some(target)) => self.use_shader_answer(node, target),
                    _ => self.open_layer_editor(node),
                }
            }
            Action::Present(Some(node)) => self.open_presenter(node),
            Action::Present(None) => self.present_selection(),
            Action::Timeline(node) => self.open_timeline_editor(node),
            Action::Mask(node) => self.mask_editor = Some(mask_editor::MaskEditor::new(self.canvas, node)),
            Action::Element => self.make_element(),
            Action::ElementLibrary(action) => self.element_library_action(action),
            Action::Style(action) => self.style_action(action),
            Action::Technique(action) => self.technique_action(action),
            Action::Publish(technique) => self.publish_selection(technique),
            Action::Compare => self.compare_selected(),
            Action::Review(node) => self.batch_review = Some(batch_review::BatchReview::new(node)),
        }
    }
}
