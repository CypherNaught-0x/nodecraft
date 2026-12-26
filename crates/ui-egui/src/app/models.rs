//! One model-choice controller for card and bulk intents. The engine owns migration/commit.
use super::*;
use crate::controls::{self, Look};
use crate::model_picker::{Carried, ModelPicker, Outcome, ServerEntry, ServerGroup, ServerSection, ServerWorkflow};
use crate::type_roles::Role;
use nodecraft_engine::{
    comfy_models,
    generation_catalog::{GenerationCatalog, GenerationCatalogStamp, GenerationWiring},
    model_swap::Preview,
};
use serde::Deserialize;

enum Step {
    Picking(Box<ModelPicker>),
    Review(Preview),
}
pub(super) struct ModelChoice {
    snapshot: GenerationCatalog,
    stamp: GenerationCatalogStamp,
    session: Arc<()>,
    canvas: CanvasId,
    nodes: Vec<NodeId>,
    revision: u64,
    step: Step,
    stale: bool,
    error: Option<String>,
    /// The ComfyUI server entry under review, applied with `comfy.models.use` (#970).
    server_model: Option<(String, String)>,
    /// Whether the picker lists only what fits, and whether it shows details, kept through a review
    /// and a rebuild.
    selectable_only: bool,
    ready_only: bool,
    details: bool,
    /// Which read of the default ComfyUI server the picker's server section shows.
    server_read: ServerRead,
}
/// The last check's id and the installed node list's size: a refresh or a new default changes it.
type ServerRead = (Option<u64>, Option<usize>);
/// What `comfy.models.list` answers, as the picker reads it.
#[derive(Deserialize)]
struct Listed {
    read: bool,
    server: Option<String>,
    groups: Vec<comfy_models::Group>,
    workflows: Vec<comfy_models::Workflow>,
    current: Vec<Current>,
}
#[derive(Deserialize)]
struct Current {
    checkpoint: String,
    present: Option<bool>,
}

#[cfg(test)]
impl ModelChoice {
    /// The cards the picker was opened for, sorted.
    pub(super) fn nodes(&self) -> &[NodeId] {
        &self.nodes
    }
}
fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}
fn allocation() -> Error {
    Error::new(ErrorKind::Internal, "model picker storage could not be reserved")
}

impl NodeCraftApp {
    /// The common card/bulk opening intent. Selection does not authorize a run or an edit.
    pub fn open_model_picker(&mut self, canvas: CanvasId, mut exact_ids: Vec<NodeId>, expected_revision: u64) -> Result<(), Error> {
        if canvas != self.canvas || expected_revision != self.session.revision() {
            return Err(Error::new(ErrorKind::Conflict, "model selection changed; select the cards again"));
        }
        if exact_ids.is_empty() || exact_ids.len() > nodecraft_graph::MAX_CHANGES {
            return Err(invalid("select one or more cards with a model"));
        }
        exact_ids.sort_unstable();
        if exact_ids.windows(2).any(|p| p.first() == p.get(1)) {
            return Err(invalid("the model selection names a card twice"));
        }
        if self.palette.is_some()
            || self.turn_into.is_some()
            || self.keys.open
            || self.drag.is_some()
            || self.marquee.is_some()
            || self.wiring.is_some()
            || self.reordering.is_some()
            || self.navigation.pointer_owned
            || self.navigation.drag.is_some()
            || self.comments.drag.is_some()
            || self.comments.gesture_cancelled
            || self.drop_pointer_owned()
        {
            return Err(Error::new(ErrorKind::Conflict, "finish the current canvas interaction before choosing a model"));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.files.blocks_model_picker() || self.session.file_status().operation.is_some() || self.recovery.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "finish the current file operation before choosing a model"));
        }
        let snapshot = self.session.generation_catalog()?.clone();
        // Only Generate image cards run a server checkpoint or take an image workflow's place.
        let listed = exact_ids
            .first()
            .and_then(|id| self.session.document().canvases().get(&canvas)?.nodes().get(id))
            .is_some_and(|node| node.kind == nodecraft_nodes::generation::KIND)
            .then(|| self.list_server(canvas, &exact_ids));
        let live = self.session.document().canvases().get(&canvas).ok_or_else(|| invalid("model canvas is unavailable"))?;
        // Captures own port/count slots only, borrowing payload-free Port metadata. Admit the
        // entire temporary capture before allocating it; it is gone before the first paint.
        let mut capture_bytes = exact_ids.len().checked_mul(std::mem::size_of::<GenerationWiring<'_>>()).ok_or_else(allocation)?;
        let mut kind = None;
        for id in &exact_ids {
            let node = live.nodes().get(id).ok_or_else(|| invalid("the selected card is unavailable"))?;
            if !nodecraft_nodes::generation::is_generation(&node.kind) {
                return Err(Error::new(ErrorKind::Unsupported, "this selection has a card whose model can't be changed"));
            }
            if *kind.get_or_insert(node.kind.as_str()) != node.kind {
                return Err(Error::new(ErrorKind::Unsupported, "choose a model for image and text cards separately"));
            }
            snapshot.validate_instance_binding(self.session.kinds().get(&node.kind)?, node)?;
            capture_bytes = capture_bytes
                .checked_add(node.inputs.len().checked_mul(std::mem::size_of::<(&nodecraft_graph::Port, usize)>()).ok_or_else(allocation)?)
                .ok_or_else(allocation)?;
            if capture_bytes > MAX_SCHEMA_CACHE_BYTES {
                return Err(Error::new(ErrorKind::Budget, "model input metadata exceeds the view limit; select fewer cards"));
            }
        }
        let mut captures = Vec::new();
        captures.try_reserve_exact(exact_ids.len()).map_err(|_| allocation())?;
        for id in &exact_ids {
            captures.push(snapshot.capture_wiring(live, self.session.kinds(), *id)?);
        }
        let kind = kind.ok_or_else(|| invalid("the selected card is unavailable"))?;
        let today = self.session.today();
        let made = self.session.kinds().get(kind)?.descriptor().outputs.first().map(|port| port.port_type.modality);
        let mut picker = ModelPicker::for_targets(snapshot.run_catalog().catalog(), |model| {
            // Said first: what one that makes something else takes doesn't matter.
            if let Some(wanted) = made.filter(|made| model.modes.iter().all(|mode| mode.output != *made)) {
                return Err(nodecraft_catalog::Mismatch::Output { wanted }.message());
            }
            if model.retired(today) {
                return Err(snapshot.run_catalog().catalog().retirement_notice(model, today).unwrap_or_default());
            }
            for wiring in &captures {
                snapshot.validate_destination_wiring(kind, wiring, &model.id, true).map_err(|e| e.message)?;
            }
            Ok(())
        })?;
        if let Some((listed, can_refresh)) = listed {
            picker = picker.with_server(server_section(listed, can_refresh, kind, &snapshot, &captures), snapshot.run_catalog().catalog());
        }
        drop(captures);
        let used = |id: &NodeId| match live.nodes().get(id)?.params.get(nodecraft_nodes::generation::MODEL)? {
            Value::Text(model) => Some(model.clone()),
            _ => None,
        };
        picker = picker.with_current(exact_ids.iter().filter_map(used).collect(), exact_ids.len());
        let cards: Vec<_> = exact_ids.iter().filter_map(|id| live.nodes().get(id)).collect();
        picker = picker.with_list_prices(nodecraft_engine::model_catalogs::for_cards(&self.session, &cards));
        let settings = self.provider_settings();
        let needs = |provider: &str| nodecraft_engine::provider_guide::needs(provider, &self.key_accounts, &settings);
        let setups = crate::model_picker::Setups::of(snapshot.run_catalog().catalog(), needs);
        picker = picker.with_setups(setups, self.ready_models_only, snapshot.run_catalog().catalog());
        self.selection.replace(exact_ids.iter().copied().collect());
        self.model_choice = Some(ModelChoice {
            stamp: snapshot.stamp(),
            snapshot,
            session: self.session.view_identity(),
            canvas,
            nodes: exact_ids,
            revision: expected_revision,
            stale: false,
            error: None,
            server_model: None,
            selectable_only: picker.selectable_only(),
            ready_only: picker.ready_only(),
            details: picker.details(),
            step: Step::Picking(Box::new(picker)),
            server_read: self.server_read(),
        });
        self.model_frame_owned = true;
        Ok(())
    }

    /// Open the model change for one card at the review of `model`, as if it was chosen in the
    /// picker: nothing changes until the person applies it.
    pub(super) fn review_model(&mut self, id: NodeId, model: &str) -> Result<(), Error> {
        self.open_model_picker(self.canvas, vec![id], self.session.revision())?;
        let Some(mut choice) = self.model_choice.take() else { return Ok(()) };
        self.preview_model(&mut choice, model);
        self.model_choice = Some(choice);
        Ok(())
    }

    /// Preview changing the choice's cards to `model`; what can't be previewed is said in it.
    fn preview_model(&mut self, choice: &mut ModelChoice, model: &str) {
        match self.session.dispatch("node.model_preview", &json!({"canvas":choice.canvas,"nodes":choice.nodes,"model":model})) {
            Ok(value) => match serde_json::from_value::<Preview>(value) {
                Ok(preview) => {
                    choice.step = Step::Review(preview);
                    choice.error = None;
                }
                Err(_) => choice.error = Some("The complete model preview could not be read. Nothing was changed.".into()),
            },
            Err(error) => choice.error = Some(error.message),
        }
    }

    fn server_read(&self) -> ServerRead {
        let (last, nodes) = nodecraft_engine::comfy_workflow_cmds::last(&self.session);
        (last.map(|report| report.id), nodes)
    }

    /// What the ComfyUI server lists and the imported workflows (#970), read from the engine as
    /// data, and whether this host can read the server again.
    /// A list that can't be read is reported in the section's heading row, not hidden.
    fn list_server(&mut self, canvas: CanvasId, ids: &[NodeId]) -> (Result<Listed, String>, bool) {
        let listed = self
            .session
            .dispatch("comfy.models.list", &json!({"canvas": canvas, "nodes": ids}))
            .map_err(|error| error.message)
            .and_then(|value| serde_json::from_value(value).map_err(|_| "The ComfyUI server's model list could not be read.".to_owned()));
        (listed, self.session.enabled("comfy.nodes.refresh", &json!({})).is_ok())
    }

    /// A copy of the imported workflow card `id` beside the first target (#970).
    fn place_workflow(&mut self, choice: &ModelChoice, from: (CanvasId, NodeId), t: &crate::theme::Tokens) -> Result<(), Error> {
        let canvas = self.session.document().canvases().get(&choice.canvas).ok_or_else(|| invalid("model canvas is unavailable"))?;
        let beside = choice.nodes.first().and_then(|id| canvas.nodes().get(id)).map(|node| node.pos).unwrap_or_default();
        let pos = nodecraft_graph::Position { x: beside.x + t.card_width + t.layout_gap, y: beside.y };
        let id = crate::ids::node_id(self.session.document(), ("comfy.models.add", from.1, self.session.revision()))
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "no free card id was found; try again"))?;
        let request = json!({"canvas": choice.canvas, "id": id, "pos": pos, "workflow": {"canvas": from.0, "id": from.1}});
        self.session.dispatch("comfy.models.add", &request).map(|_| ())
    }

    fn model_targets_dirty(&self, ids: &[NodeId]) -> bool {
        self.bulk.targets_dirty(self.canvas, ids) || ids.iter().any(|id| self.editors.get(id).is_some_and(EditorState::has_uncommitted))
    }

    /// Whether card `id` has a saved model, known to the catalog or not.
    fn model_chosen(&self, id: NodeId) -> bool {
        let node = self.session.document().canvases().get(&self.canvas).and_then(|canvas| canvas.nodes().get(&id));
        node.is_some_and(|node| node.params.contains_key(nodecraft_nodes::generation::MODEL))
    }

    /// Called before all canvas shortcut/gesture owners. A closing/Apply pass remains owned.
    pub(super) fn model_overlay(&mut self, ui: &mut egui::Ui) -> bool {
        self.model_frame_owned = self.model_choice.is_some();
        let Some(mut choice) = self.model_choice.take() else {
            return false;
        };
        let t = *self.theme.tokens();
        let same_selection = self.selection.edges().is_empty() && self.selection.nodes().iter().copied().eq(choice.nodes.iter().copied());
        choice.stale |= !Arc::ptr_eq(&choice.session, &self.session.view_identity())
            || choice.canvas != self.canvas
            || choice.revision != self.session.revision()
            || !same_selection
            || !self.session.generation_catalog_stamp().is_ok_and(|stamp| stamp == choice.stamp);
        let dirty = self.model_targets_dirty(&choice.nodes);
        let mut close = false;
        let mut refresh = matches!(choice.step, Step::Picking(_)) && !choice.stale && choice.server_read != self.server_read();
        if let Step::Picking(picker) = &choice.step {
            choice.selectable_only = picker.selectable_only();
            choice.ready_only = picker.ready_only();
            self.ready_models_only = choice.ready_only;
            choice.details = picker.details();
        }
        let mut back = false;
        let mut apply = false;
        if choice.stale {
            // A question (#1116): Enter refreshes, Escape cancels, and neither reaches the canvas.
            let keys = crate::floating::answer_keys(ui.ctx(), egui::Id::new("nodecraft.model_stale"), None, crate::floating::Keys::EnterAndEscape);
            refresh |= keys.enter;
            close |= keys.escape;
            let modal = crate::floating::ask(ui.ctx(), egui::Id::new("nodecraft.model_stale"), "Model preview changed", &t, |ui| {
                ui.label("The document, selection or model catalog changed. Nothing was applied. Refresh and review the new proposal.");
                if let Some(error) = &choice.error {
                    crate::feedback::inline_error(ui, &t, error);
                }
                crate::floating::answers(ui, &t, |ui| {
                    if controls::button("Refresh models").look(Look::Primary).show(ui, &t).clicked() {
                        refresh = true;
                    }
                    if controls::button("Cancel model change").look(Look::Quiet).show(ui, &t).clicked() {
                        close = true;
                    }
                });
            });
            close |= modal.backdrop_response.clicked();
        } else {
            match &mut choice.step {
                // A picker-stage failure shows at the top of the picker, where the choice was made.
                Step::Picking(picker) => match picker.show_with(ui.ctx(), choice.snapshot.run_catalog().catalog(), choice.error.as_deref(), &t) {
                    Outcome::Open => {}
                    Outcome::Closed => close = true,
                    Outcome::CatalogChanged => choice.stale = true,
                    Outcome::Unavailable(message) => choice.error = Some(message.into()),
                    Outcome::Chosen(model) => self.preview_model(&mut choice, &model),
                    Outcome::ServerModel { group, name } => {
                        let request = json!({"canvas":choice.canvas,"nodes":choice.nodes,"group":group,"name":name});
                        match self.session.dispatch("comfy.models.preview", &request) {
                            Ok(mut value) => {
                                if let Some(object) = value.as_object_mut() {
                                    object.remove("server_model");
                                }
                                match serde_json::from_value::<Preview>(value) {
                                    Ok(preview) => {
                                        choice.step = Step::Review(preview);
                                        choice.server_model = Some((group, name));
                                        choice.error = None;
                                    }
                                    Err(_) => choice.error = Some("The complete model preview could not be read. Nothing was changed.".into()),
                                }
                            }
                            Err(error) => choice.error = Some(error.message),
                        }
                    }
                    Outcome::Workflow { canvas, id } => match self.place_workflow(&choice, (canvas, id), &t) {
                        Ok(()) => {
                            self.notice = self.notices.success("Placed a copy of the imported workflow beside the card. The card itself is unchanged.");
                            close = true;
                        }
                        Err(error) => choice.error = Some(error.message),
                    },
                    Outcome::RefreshServer => match self.session.dispatch("comfy.nodes.refresh", &json!({})) {
                        Ok(_) => self.notice = Some("Reading the ComfyUI server's models…".into()),
                        Err(error) => choice.error = Some(error.message),
                    },
                },
                Step::Review(preview) => {
                    // A question (#1116): Enter applies (unless edits are unsaved), Escape cancels.
                    let keys = crate::floating::answer_keys(ui.ctx(), egui::Id::new("nodecraft.model_review"), None, crate::floating::Keys::EnterAndEscape);
                    apply |= keys.enter && !dirty;
                    close |= keys.escape;
                    let width = crate::floating::question_width(ui.ctx(), &t);
                    let height = crate::floating::question_height(ui.ctx(), &t);
                    let modal = crate::floating::question(ui.ctx(), egui::Id::new("nodecraft.model_review"), "Review model change", &t).show(ui.ctx(), |ui| {
                        ui.set_width(width);
                        ui.set_max_height(height);
                        ui.spacing_mut().item_spacing.y = t.space_s;
                        ui.title("Review model change");
                        let cards = if preview.targets.len() == 1 { "1 card".to_owned() } else { format!("{} cards", preview.targets.len()) };
                        let catalog = choice.snapshot.run_catalog();
                        let catalog = catalog.catalog();
                        // Its name; the id it is known by in files and commands on hover.
                        let named = |id: &str| catalog.get(id).map_or_else(|| id.to_owned(), |model| model.label.clone());
                        let to = named(&preview.model);
                        ui.label(format!("Change {cards} to {to}")).on_hover_text(preview.model.as_str());
                        if let Some((_, name)) = &choice.server_model {
                            ui.label(format!("Checkpoint from the ComfyUI server: {name}"));
                        }
                        controls::note(ui, &t, "This changes model settings only. Starting a paid run still requires its own quote and consent.");
                        if dirty {
                            ui.label(
                                "Unsaved parameter edits are preserved. Cancel this picker, then finish or cancel those edits before applying a model change.",
                            );
                        }
                        // The change's own error: inline, with the error icon (#1110).
                        if let Some(error) = &choice.error {
                            crate::feedback::inline_error(ui, &t, error);
                        }
                        // Reserve the action row inside the dialog's room on the screen; a fixed
                        // report maximum could otherwise push Apply off the window.
                        let answers_id = egui::Id::new("nodecraft.model_review.answers");
                        let answers = ui.data(|data| data.get_temp::<f32>(answers_id)).unwrap_or(t.space_m + t.control_height);
                        let footer = answers + ui.spacing().item_spacing.y;
                        let room = height - ui.min_rect().height() - footer - ui.spacing().item_spacing.y - t.space_m * 2.0;
                        let report_height = room.max(0.0).min(t.comments_height);
                        let nodes = self.session.document().canvases().get(&choice.canvas).map(|canvas| canvas.nodes());
                        crate::floating::facts(ui, &t, |ui| {
                            egui::ScrollArea::vertical().max_height(report_height).min_scrolled_height(report_height).show(ui, |ui| {
                                for target in &preview.targets {
                                    let card = nodes.and_then(|nodes| nodes.get(&target.id)).map_or_else(
                                        || target.id.to_string(),
                                        |node| card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())),
                                    );
                                    let before = target.previous_model.as_deref().map(named);
                                    let before =
                                        before.as_deref().unwrap_or(if self.model_chosen(target.id) { "Unavailable saved model" } else { card::NO_MODEL });
                                    ui.label(Role::Name.text(card, t.text));
                                    let ids = format!("{} to {}", target.previous_model.as_deref().unwrap_or(before), preview.model);
                                    controls::note(ui, &t, &format!("{before} to {to}")).on_hover_text(ids);
                                    let mut say = |text: String| ui.add(egui::Label::new(Role::Hint.text(text, t.text)).wrap());
                                    for (why, names) in by_reason(&target.dropped) {
                                        say(format!("Not carried over: {names}. {why}"));
                                    }
                                    if !target.reset.is_empty() {
                                        say(format!("Reset: {}. {to} hides or switches these off.", listed(target.reset.iter())));
                                    }
                                    if !target.defaults.is_empty() {
                                        say(format!("Set as {to} suggests: {}.", listed(target.defaults.iter())));
                                    }
                                    ui.add_space(t.space_xs);
                                }
                            })
                        });
                        let above = ui.min_rect().bottom();
                        crate::floating::answers(ui, &t, |ui| {
                            let why_not = dirty.then_some("Finish or cancel the unsaved edits first");
                            if controls::button("Apply model change").look(Look::Primary).enabled(why_not).show(ui, &t).clicked() {
                                apply = true;
                            }
                            if controls::button("Cancel").name("Cancel model change").look(Look::Quiet).show(ui, &t).clicked() {
                                close = true;
                            }
                            back |= crate::floating::apart(ui, &t, controls::button("Back to models").look(Look::Quiet)).clicked();
                        });
                        // In a narrow window they take more than one row; the report gives way.
                        let height = ui.min_rect().bottom() - above - ui.spacing().item_spacing.y;
                        ui.data_mut(|data| data.insert_temp(answers_id, height));
                    });
                    close |= modal.backdrop_response.clicked();
                }
            }
        }
        if apply
            && !dirty
            && let Step::Review(preview) = &choice.step
        {
            let (command, request) = match &choice.server_model {
                Some((group, name)) => (
                    "comfy.models.use",
                    json!({"canvas":choice.canvas,"nodes":choice.nodes,"group":group,"name":name,"expected_revision":preview.revision,"preview_binding":preview.binding}),
                ),
                None => (
                    "node.set_model",
                    json!({"canvas":choice.canvas,"nodes":choice.nodes,"model":preview.model,"expected_revision":preview.revision,"preview_binding":preview.binding}),
                ),
            };
            match self.session.dispatch(command, &request) {
                Ok(_) => {
                    self.notice = if preview.targets.iter().any(|target| target.changed) {
                        self.notices.success("Model settings changed. Review the next run's quote before starting it.")
                    } else {
                        self.notices.notify(NoticeKind::Info, "Model settings already match this choice.")
                    };
                    close = true;
                }
                Err(error) => choice.error = Some(error.message),
            }
        }
        if (refresh || back) && !close {
            // The rebuilt picker first paints on the next frame.
            ui.ctx().request_repaint();
            // Back from a review the search starts afresh; the toggle stays.
            let carried = match &choice.step {
                Step::Picking(picker) => picker.carried(),
                Step::Review(_) => Carried {
                    query: String::new(),
                    selectable_only: choice.selectable_only,
                    ready_only: choice.ready_only,
                    details: choice.details,
                    highlighted: None,
                },
            };
            match self.open_model_picker(choice.canvas, choice.nodes.clone(), self.session.revision()) {
                Ok(()) => {
                    if let Some(ModelChoice { step: Step::Picking(picker), snapshot, .. }) = &mut self.model_choice {
                        picker.restore(carried, snapshot.run_catalog().catalog());
                    }
                }
                Err(error) => {
                    choice.error = Some(error.message);
                    self.model_choice = Some(choice);
                }
            }
        } else if !close {
            self.model_choice = Some(choice);
        }
        true
    }
}
/// The picker's server section from what `comfy.models.list` answered, with each mapped model's
/// fit for these cards checked once, here (#970). Only image workflows are offered to image cards.
fn server_section(
    listed: Result<Listed, String>,
    can_refresh: bool,
    kind: &str,
    snapshot: &GenerationCatalog,
    captures: &[GenerationWiring<'_>],
) -> ServerSection {
    let listed = match listed {
        Ok(listed) => listed,
        Err(error) => {
            return ServerSection {
                server: None,
                read: false,
                can_refresh,
                error: Some(error),
                missing: Vec::new(),
                groups: Vec::new(),
                workflows: Vec::new(),
            };
        }
    };
    let catalog = snapshot.run_catalog();
    let mut fits: std::collections::BTreeMap<String, Option<String>> = std::collections::BTreeMap::new();
    let mut groups = Vec::new();
    for group in listed.groups {
        let mut entries = Vec::new();
        for entry in group.models {
            let unavailable = match (entry.unavailable, &group.unavailable, &entry.model) {
                (Some(reason), _, _) => Some(reason),
                (None, Some(reason), _) => Some(reason.clone()),
                (None, None, None) => Some("No built-in workflow runs it.".into()),
                (None, None, Some(model)) => fits
                    .entry(model.clone())
                    .or_insert_with(|| {
                        captures.iter().try_for_each(|w| snapshot.validate_destination_wiring(kind, w, model, true).map_err(|e| e.message)).err()
                    })
                    .clone(),
            };
            let detail = match (entry.note, entry.model.as_deref().and_then(|model| catalog.catalog().get(model))) {
                (Some(note), _) => note,
                (None, Some(model)) => format!("Runs through the built-in {} workflow", model.label),
                (None, None) => String::new(),
            };
            let current = group.id == comfy_models::CHECKPOINTS && listed.current.iter().any(|card| card.checkpoint == entry.name);
            entries.push(ServerEntry { group: group.id.clone(), name: entry.name, detail, unavailable, current });
        }
        groups.push(ServerGroup { label: group.label, entries, more: group.more });
    }
    let workflows = listed
        .workflows
        .into_iter()
        .filter(|w| w.modalities.iter().any(|m| m == "image"))
        .map(|w| ServerWorkflow { canvas: w.canvas, id: w.id, title: w.title, unavailable: w.unavailable })
        .collect();
    let mut missing: Vec<String> = listed.current.into_iter().filter(|c| c.present == Some(false)).map(|c| c.checkpoint).collect();
    missing.sort();
    missing.dedup();
    ServerSection { server: listed.server, read: listed.read, can_refresh, error: None, missing, groups, workflows }
}

/// A parameter's name as people read it.
fn spoken(param: &str) -> String {
    param.replace('_', " ")
}

/// Several parameters in one go.
fn listed<'a>(params: impl Iterator<Item = &'a String>) -> String {
    params.map(|param| spoken(param)).collect::<Vec<_>>().join(", ")
}

/// What a change of model leaves behind, each reason once with all it holds for.
fn by_reason(dropped: &[nodecraft_engine::model_swap::Dropped]) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for one in dropped {
        let why = reason_label(&one.reason);
        match out.iter_mut().find(|(known, _)| *known == why) {
            Some((_, names)) => {
                names.push_str(", ");
                names.push_str(&spoken(&one.param));
            }
            None => out.push((why, spoken(&one.param))),
        }
    }
    out
}

fn reason_label(code: &str) -> &'static str {
    match code {
        "not_in_source" => "The model used until now doesn't describe this.",
        "not_in_target" => "The new model doesn't have this.",
        "control_changed" => "The new model sets this in another way.",
        "unit_changed" => "The new model counts this in other units.",
        "meaning_changed" => "This means something else to the new model.",
        "unverified_meaning" => "Nothing says it means the same to both models.",
        "invalid_in_target" => "The value is outside what the new model takes.",
        "source_unavailable" => "The model used until now isn't known here, so its values can't be compared.",
        _ => "The two models don't match here.",
    }
}

#[cfg(test)]
mod comfy970_tests;
#[cfg(test)]
mod tests;
