//! Bulk view state. Mixed is presentation state, never a document Value or a schema default.
use crate::controls::{self, Size};
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_engine::Session;
use nodecraft_nodes::NodeDescriptor;
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SharedValue {
    /// Stored absence remains distinct from an explicit value equal to the default.
    Uniform(Option<Value>),
    Mixed,
}

pub(crate) enum Intent {
    Parameters(serde_json::Value),
    OpenModel { canvas: CanvasId, exact_ids: Vec<NodeId>, revision: u64 },
}

pub(crate) struct Snapshot {
    identity: Arc<()>,
    catalog: Option<nodecraft_engine::generation_catalog::GenerationCatalogStamp>,
    pub revision: u64,
    pub canvas: CanvasId,
    pub ids: BTreeSet<NodeId>,
    pub descriptor: NodeDescriptor,
    pub fields: BTreeMap<String, SharedValue>,
    pub enabled: BTreeSet<String>,
    defaults_mixed: BTreeSet<String>,
    model_repair_only: bool,
    /// A card's saved model is gone from the catalog, rather than none being chosen yet.
    model_missing: bool,
    /// What the catalog calls the model they all have.
    model: Option<String>,
}
impl Snapshot {
    pub fn matches(&self, session: &Session, canvas: CanvasId, ids: &BTreeSet<NodeId>) -> bool {
        self.canvas == canvas
            && self.revision == session.revision()
            && self.ids == *ids
            && Arc::ptr_eq(&self.identity, &session.view_identity())
            && self.catalog.as_ref().is_none_or(|stamp| session.generation_catalog_stamp().ok().as_ref() == Some(stamp))
    }
    #[cfg(test)]
    pub fn read(session: &Session, canvas: CanvasId, ids: &BTreeSet<NodeId>) -> Result<Self, Error> {
        Self::read_from(session, canvas, ids, 2)
    }
    /// [`Self::read`] for at least `min` nodes: a Batch Generate sheet (#163) edits one row's
    /// settings here too, since a row has no card body of its own.
    pub fn read_from(session: &Session, canvas: CanvasId, ids: &BTreeSet<NodeId>, min: usize) -> Result<Self, Error> {
        if !(min.max(1)..=nodecraft_engine::bulk_cmds::MAX_TARGETS).contains(&ids.len()) {
            return Err(invalid(if min <= 1 {
                "Select between 1 and 256 rows to edit their settings."
            } else {
                "Select between 2 and 256 cards to edit shared parameters."
            }));
        }
        let graph = session.document().canvases().get(&canvas).ok_or_else(|| invalid("The selected canvas is unavailable."))?;
        let selected = ids.iter().map(|id| graph.nodes().get(id).ok_or_else(|| invalid("A selected card is unavailable."))).collect::<Result<Vec<_>, _>>()?;
        nodecraft_engine::bulk_cmds::check_selection_payload(selected.iter().copied())?;
        let catalog =
            if selected.iter().any(|node| nodecraft_nodes::generation::is_generation(&node.kind)) { Some(session.generation_catalog_stamp()?) } else { None };
        let mut descriptors = Vec::with_capacity(ids.len());
        let mut contracts = Vec::with_capacity(ids.len());
        let mut nodes = Vec::with_capacity(ids.len());
        let mut resolutions = Vec::with_capacity(ids.len());
        let mut schema_bytes = 0usize;
        let mut model_repair_only = false;
        let mut model_missing = false;
        for node in selected {
            let kind = session.kinds().get(&node.kind)?;
            if nodecraft_nodes::generation::is_generation(&node.kind) {
                session.generation_catalog()?.validate_instance_binding(kind, node)?;
            }
            // Resolve first: future versions and invalid payloads remain refused. A saved
            // unavailable generation model can retain its former ports; only the common
            // explicit model repair action may operate on that opaque source layout.
            let instance = kind.resolve_instance(node)?;
            let unavailable = if nodecraft_nodes::generation::is_generation(&node.kind) {
                match node.params.get(nodecraft_nodes::generation::MODEL) {
                    Some(value @ Value::Text(model)) if session.generation_catalog()?.model(&node.kind, model).is_none() => {
                        nodecraft_types::ParamControl::Model.validate_value(value)?;
                        model_missing = true;
                        true
                    }
                    None => true,
                    _ => false,
                }
            } else {
                false
            };
            model_repair_only |= unavailable;
            if !unavailable && (node.inputs != instance.inputs || node.outputs != instance.outputs) {
                return Err(invalid("A selected card has incompatible ports."));
            }
            if nodes.first().is_some_and(|first: &&nodecraft_graph::Node| first.kind != node.kind) {
                return Err(invalid("Select cards of the same kind."));
            }
            let descriptor_bytes = crate::app::descriptor_bytes(&instance).ok_or_else(|| invalid("The shared parameter schema exceeds the view budget."))?;
            schema_bytes = schema_bytes.checked_add(descriptor_bytes).ok_or_else(|| invalid("The selection schema exceeds the view budget."))?;
            let contract = kind.instance_contract(node)?;
            account_contract(&contract, &mut schema_bytes)?;
            resolutions.push(contract.resolve(&node.params, false)?);
            contracts.push(contract);
            descriptors.push(instance);
            nodes.push(node);
        }
        let mut descriptor = descriptors.first().ok_or_else(|| invalid("No shared parameter schema is available."))?.as_ref().clone();
        let refs: Vec<_> = contracts.iter().collect();
        descriptor.params.params = nodecraft_engine::bulk_cmds::shared_node_specs(&refs);
        if model_repair_only {
            descriptor.params.params.retain(|spec| spec.name == nodecraft_nodes::generation::MODEL && spec.control == nodecraft_types::ParamControl::Model);
        }
        let mut fields = BTreeMap::new();
        let mut enabled = BTreeSet::new();
        let mut defaults_mixed = BTreeSet::new();
        for spec in &descriptor.params.params {
            if !resolutions.iter().all(|resolution| resolution.get(&spec.name).is_some_and(|state| state.visible)) {
                continue;
            }
            if resolutions.iter().all(|resolution| resolution.get(&spec.name).is_some_and(|state| state.enabled)) {
                enabled.insert(spec.name.clone());
            }
            let shared = match nodecraft_types::shared_value(nodes.iter().map(|node| node.params.get(&spec.name))) {
                nodecraft_types::Shared::Same(value) => SharedValue::Uniform(Some(value)),
                nodecraft_types::Shared::Unset => SharedValue::Uniform(None),
                nodecraft_types::Shared::Mixed => SharedValue::Mixed,
            };
            if matches!(shared, SharedValue::Uniform(None))
                && resolutions.first().is_some_and(|first| {
                    resolutions.iter().skip(1).any(|other| first.get(&spec.name).map(|state| &state.value) != other.get(&spec.name).map(|state| &state.value))
                })
            {
                defaults_mixed.insert(spec.name.clone());
            }
            fields.insert(spec.name.clone(), shared);
        }
        let model = match fields.get(nodecraft_nodes::generation::MODEL) {
            Some(SharedValue::Uniform(Some(Value::Text(id)))) if catalog.is_some() => {
                session.generation_catalog()?.run_catalog().catalog().get(id).map(|model| model.label.clone())
            }
            _ => None,
        };
        Ok(Self {
            identity: session.view_identity(),
            catalog,
            revision: session.revision(),
            canvas,
            ids: ids.clone(),
            descriptor,
            fields,
            enabled,
            defaults_mixed,
            model_repair_only,
            model_missing,
            model,
        })
    }
}
// Account the complete contract before retaining per-target resolutions/default clones.
fn account_contract(contract: &nodecraft_nodes::NodeContract, bytes: &mut usize) -> Result<(), Error> {
    struct Counter<'a>(&'a mut usize);
    impl std::io::Write for Counter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            *self.0 = self.0.saturating_add(bytes.len().saturating_mul(4));
            if *self.0 > crate::app::MAX_SCHEMA_CACHE_BYTES {
                return Err(std::io::Error::other("bulk contract view budget"));
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Counter(bytes), contract).map_err(|_| invalid("The selection contracts exceed the view budget."))
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

struct Refusal {
    identity: Arc<()>,
    revision: u64,
    canvas: CanvasId,
    ids: BTreeSet<NodeId>,
    catalog_dependent: bool,
    catalog: Option<nodecraft_engine::generation_catalog::GenerationCatalogStamp>,
}
impl Refusal {
    fn token(session: &Session, canvas: CanvasId, ids: &BTreeSet<NodeId>) -> (bool, Option<nodecraft_engine::generation_catalog::GenerationCatalogStamp>) {
        let needs = session
            .document()
            .canvases()
            .get(&canvas)
            .is_some_and(|graph| ids.iter().any(|id| graph.nodes().get(id).is_some_and(|node| nodecraft_nodes::generation::is_generation(&node.kind))));
        (needs, if needs { session.generation_catalog_stamp().ok() } else { None })
    }
    fn new(session: &Session, canvas: CanvasId, ids: &BTreeSet<NodeId>) -> Self {
        let (catalog_dependent, catalog) = Self::token(session, canvas, ids);
        Self { identity: session.view_identity(), revision: session.revision(), canvas, ids: ids.clone(), catalog_dependent, catalog }
    }
    fn matches(&self, session: &Session, canvas: CanvasId, ids: &BTreeSet<NodeId>) -> bool {
        self.revision == session.revision()
            && self.canvas == canvas
            && self.ids == *ids
            && Arc::ptr_eq(&self.identity, &session.view_identity())
            && Self::token(session, canvas, ids) == (self.catalog_dependent, self.catalog.clone())
    }
}

/// How the panel is shown: the canvas's bulk panel, or a sheet's row settings (#163).
pub(crate) struct Place {
    pub title: &'static str,
    /// What a selected target is called.
    pub noun: &'static str,
    /// The fewest targets it is shown for.
    pub min: usize,
    /// How far below the top of the window it starts, at the right edge; `None` is where the other
    /// panels at the right open.
    pub top: Option<f32>,
}
impl Place {
    pub const CANVAS: Self = Self { title: "Shared parameters", noun: "card", min: 2, top: None };
    /// Below a sheet's tools, which end at `top`: beside its table, or over the right of it.
    pub fn sheet(top: f32) -> Self {
        Self { title: "Row settings", noun: "row", min: 1, top: Some(top) }
    }
}

/// Shows `row` with the button that puts its setting back at its right, on its first line, `height` tall. `resets` is
/// why there is nothing to put back, said on hover. Returns what `row` did, and whether that was clicked.
fn beside_reset<R>(ui: &mut egui::Ui, resets: Option<&str>, height: f32, t: &crate::theme::Tokens, row: impl FnOnce(&mut egui::Ui) -> R) -> (R, bool) {
    let side = t.icon_button_height + t.space_xs;
    let width = (ui.available_width() - side).max(t.control_height);
    let shown = ui.scope(|ui| {
        ui.set_width(width);
        row(ui)
    });
    let line = egui::Rect::from_min_size(shown.response.rect.min + egui::vec2(width + t.space_xs, 0.0), egui::vec2(t.icon_button_height, height));
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("reset").max_rect(line).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let reset = child.add_enabled_ui(resets.is_none(), |ui| controls::icon_button(ui, t, Icon::Retry, "Reset all to default", None, Size::Card, false)).inner;
    (shown.inner, reset.on_disabled_hover_text(resets.unwrap_or_default()).clicked())
}

/// A setting the cards differ in: its name and that they do, and at the right the buttons `offers`, each with
/// what it returns.
fn differing<T>(ui: &mut egui::Ui, spec: &nodecraft_types::ParamSpec, offers: Vec<(&'static str, T)>, t: &crate::theme::Tokens) -> Option<T> {
    let buttons: Vec<_> = offers.into_iter().map(|(name, offer)| (controls::button(name).size(Size::Card), offer)).collect();
    let gap = t.space_xs;
    let width: f32 = buttons.iter().map(|(button, _)| button.width(ui, t) + gap).sum();
    let (row, _) = crate::card::fact(ui, &spec.label, Err("Mixed"), width, t);
    if let Some(description) = &spec.description {
        ui.interact(row.with_max_x(row.right() - width), ui.id().with("about"), egui::Sense::hover()).on_hover_text(description);
    }
    let place = egui::Rect::from_min_max(egui::pos2(row.right() - width - t.inset + gap, row.top()), row.max);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.scope_builder(egui::UiBuilder::new().max_rect(place).layout(layout), |ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let mut taken = None;
        for (button, offer) in buttons {
            if button.show(ui, t).clicked() {
                taken = Some(offer);
            }
        }
        taken
    })
    .inner
}

#[derive(Default)]
pub(crate) struct Panel {
    snapshot: Option<Snapshot>,
    refused: Option<Refusal>,
    editor: crate::card::EditorState,
    editing_mixed: BTreeSet<String>,
    error: Option<String>,
}
impl Panel {
    pub fn show(
        &mut self,
        ui: &egui::Ui,
        session: &Session,
        canvas: CanvasId,
        ids: &BTreeSet<NodeId>,
        enabled: bool,
        t: &crate::theme::Tokens,
    ) -> (bool, Option<Intent>) {
        self.show_as(ui, session, canvas, ids, enabled, &Place::CANVAS, t)
    }
    /// [`Self::show`] titled, placed and admitting as `place` says.
    #[allow(clippy::too_many_arguments)]
    pub fn show_as(
        &mut self,
        ui: &egui::Ui,
        session: &Session,
        canvas: CanvasId,
        ids: &BTreeSet<NodeId>,
        enabled: bool,
        place: &Place,
        t: &crate::theme::Tokens,
    ) -> (bool, Option<Intent>) {
        if ids.len() < place.min.max(1) {
            *self = Self::default();
            return (false, None);
        }
        // A docked panel has the whole of a small window: this one waits below it, as it is.
        if crate::floating::filled(ui.ctx()) {
            return (false, None);
        }
        let current = self.snapshot.as_ref().is_some_and(|snapshot| snapshot.matches(session, canvas, ids))
            || self.refused.as_ref().is_some_and(|refused| refused.matches(session, canvas, ids));
        if !current {
            // A draft can never follow a selection or document replacement into other nodes.
            self.editor = Default::default();
            self.editor.set_draft_limit(16 * 1024 * 1024);
            self.editing_mixed.clear();
            match Snapshot::read_from(session, canvas, ids, place.min) {
                Ok(snapshot) => {
                    self.snapshot = Some(snapshot);
                    self.refused = None;
                    self.error = None;
                }
                Err(error) => {
                    self.snapshot = None;
                    self.refused = Some(Refusal::new(session, canvas, ids));
                    self.error = Some(error.message);
                }
            }
        }
        // Freeze ownership before controls process the click/blur. Otherwise a later control
        // could replace this frame's text commit and discard the user's draft on refresh.
        let text_owner = ui.ctx().memory(|memory| memory.focused()).filter(|id| egui::TextEdit::load_state(ui.ctx(), *id).is_some());
        let mut request = None;
        // Above the settings, which take all the room that is left.
        let said = self.problem().map(str::to_owned);
        // Pinned under the row; floating panels that open over it keep its header in view (#957).
        let corner = match place.top {
            Some(top) => ui.ctx().content_rect().right_top() + egui::vec2(-t.navigation_margin, top),
            None => crate::floating::bounds(ui.ctx(), t).home,
        };
        let low = !crate::floating::roomy(ui.ctx(), t);
        let selected = format!("{} selected {}{}", ids.len(), place.noun, if ids.len() == 1 { "" } else { "s" });
        let shown = crate::floating::pinned(ui.ctx(), place.title, ui.id().with("bulk_parameters"), corner, t)
            .hint(if low { selected.as_str() } else { "" })
            .show(ui.ctx(), |ui| {
                // In a low window it stands beside the title: every row counts there.
                if !low {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().interact_size.y = Role::Hint.line_height();
                        ui.label(Role::Hint.text(selected.clone(), t.text_muted));
                        if let Some(snapshot) = &self.snapshot {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(Role::Hint.text(&snapshot.descriptor.label, t.text_muted)).truncate());
                            });
                        }
                    });
                }
                if let Some(message) = &said {
                    crate::feedback::inline_error(ui, t, message);
                }
                if let Some(snapshot) = &self.snapshot {
                    if snapshot.model_repair_only {
                        crate::feedback::remark(ui, t, crate::feedback::Tone::Warning, if snapshot.model_missing {
                            "Some saved models are unavailable. Choose a model for all of them to edit their other settings."
                        } else {
                            "Some cards have no model yet. Choose a model for all of them to edit their other settings."
                        });
                    }
                    if snapshot.fields.is_empty() {
                        controls::empty(ui, t, Icon::Sliders, "No parameters are shared by this selection.", "Select cards of one kind to set them together.", None);
                    }
                    // A low panel scrolls as a whole, this in it too.
                    let mut list = |ui: &mut egui::Ui| {
                            ui.add_enabled_ui(enabled, |ui| {
                                ui.spacing_mut().item_spacing.y = t.space_xs;
                                for spec in &snapshot.descriptor.params.params {
                                    let Some(shared) = snapshot.fields.get(&spec.name) else { continue };
                                    // A workflow card's model is fixed: it runs the workflow it holds.
                                    if snapshot.descriptor.id == nodecraft_nodes::comfy_workflow::ID && spec.name == nodecraft_nodes::comfy_workflow::MODEL { continue; }
                                    let decided = snapshot.enabled.contains(&spec.name);
                                    let row_enabled = decided && text_owner.is_none_or(|id| self.editor.field_owns_focus(&spec.name, id));
                                    ui.add_enabled_ui(row_enabled, |ui| { ui.push_id(&spec.name, |ui| {
                                        if matches!(spec.control, nodecraft_types::ParamControl::Model) {
                                            if nodecraft_nodes::generation::is_generation(&snapshot.descriptor.id) && spec.name == nodecraft_nodes::generation::MODEL {
                                                let (shown, id) = match shared {
                                                    SharedValue::Mixed => ("Mixed models", None),
                                                    SharedValue::Uniform(Some(Value::Text(id))) => (snapshot.model.as_deref().unwrap_or(id), Some(id.as_str())),
                                                    _ => (crate::card::NO_MODEL, None),
                                                };
                                                let unset = matches!(shared, SharedValue::Uniform(None));
                                                let row = crate::card::model_row(ui, &spec.label, shown, unset, None, t);
                                                if row.on_hover_text(id.unwrap_or(shown)).clicked() {
                                                    request = Some(Intent::OpenModel { canvas: snapshot.canvas, exact_ids: snapshot.ids.iter().copied().collect(), revision: snapshot.revision });
                                                }
                                            } else { ui.label("This model parameter has no shared migration picker."); }
                                            return;
                                        }
                                        let unset = matches!(shared, SharedValue::Uniform(None));
                                        let mixed = matches!(shared, SharedValue::Mixed) || unset && snapshot.defaults_mixed.contains(&spec.name);
                                        let resets = unset.then_some(if mixed { "Each has its own default already" } else { "They have the default already" });
                                        let editor = &mut self.editor;
                                        // What is typed for all of them is there to go on with until it is set or given up.
                                        if !editor.is_typed(&spec.name) { self.editing_mixed.remove(&spec.name); }
                                        let typed = self.editing_mixed.contains(&spec.name);
                                        // Several lines of text have their name above them.
                                        let block = matches!(spec.control, nodecraft_types::ParamControl::Text { multiline: true, .. }) && (typed || !mixed);
                                        if block { ui.add_space(t.space_xs); }
                                        let line = if block { Role::Label.line_height() } else { t.card_row_height };
                                        let (intent, reset) = beside_reset(ui, resets, line, t, |ui| match &spec.control {
                                            nodecraft_types::ParamControl::Toggle if mixed => {
                                                differing(ui, spec, vec![("On for all", true), ("Off for all", false)], t).map(|on| Some(Value::Bool(on)))
                                            }
                                            nodecraft_types::ParamControl::Choice { .. } if mixed => crate::card::shared(ui, spec, None, true, editor, t),
                                            // There is no file for all of them here.
                                            nodecraft_types::ParamControl::Asset { .. } if mixed => differing(ui, spec, vec![], t),
                                            _ if mixed && !typed => {
                                                if differing(ui, spec, vec![("Edit for all…", ())], t).is_some() {
                                                    self.editing_mixed.insert(spec.name.clone());
                                                    editor.begin_empty(&spec.name);
                                                }
                                                None
                                            }
                                            _ => {
                                                let value = if let SharedValue::Uniform(value) = shared { value.as_ref().or(spec.default.as_ref()).filter(|_| !mixed) } else { None };
                                                crate::card::shared(ui, spec, value, false, editor, t)
                                            }
                                        });
                                        let intent = if reset { Some(None) } else { intent };
                                        if let Some(value) = intent {
                                            request = Some(Intent::Parameters(serde_json::json!({"canvas":snapshot.canvas,"ids":snapshot.ids,"revision":snapshot.revision,"name":spec.name,"value":value})));
                                        }
                                    }); });
                                }
                            });
                        };
                    if low { list(ui) } else { crate::floating::to_the_end(ui, t, list) }
                }
            });
        if self.problem() != said.as_deref() {
            ui.ctx().request_repaint();
        }
        let blocked = shown.is_some_and(|response| ui.input(|i| i.pointer.hover_pos()).is_some_and(|pos| response.response.rect.contains(pos)));
        (blocked, request)
    }
    /// What is wrong, to be said in the panel.
    fn problem(&self) -> Option<&str> {
        self.error.as_deref().or_else(|| self.editor.error())
    }
    pub(crate) fn has_uncommitted(&self) -> bool {
        self.editor.has_uncommitted()
    }
    pub(crate) fn targets_dirty(&self, canvas: CanvasId, ids: &[NodeId]) -> bool {
        self.snapshot.as_ref().is_some_and(|snapshot| snapshot.canvas == canvas && ids.iter().any(|id| snapshot.ids.contains(id)))
            && self.editor.has_uncommitted()
    }
    pub fn finish_frame(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.editor.take_focus_request() {
            ctx.memory_mut(|memory| memory.request_focus(id));
            ctx.request_repaint();
        }
    }
    pub fn owns_text_focus(&self, ctx: &egui::Context) -> bool {
        self.editor.owns_text_focus(ctx)
    }
    pub fn owns_popup(&self, ctx: &egui::Context) -> bool {
        self.editor.owns_popup(ctx)
    }
    pub fn failed(&mut self, message: String) {
        self.error = Some(message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_graph::{Canvas, Change, Project};
    use nodecraft_types::ProjectId;
    fn session() -> (Session, CanvasId, BTreeSet<NodeId>) {
        let canvas = CanvasId::from_bytes([1; 16]);
        let ids: BTreeSet<_> = [NodeId::from_bytes([2; 16]), NodeId::from_bytes([3; 16])].into_iter().collect();
        let kinds = nodecraft_nodes::Registry::builtins().unwrap();
        let mut document = Project::new(ProjectId::from_bytes([4; 16]), "Public bulk fixture").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut document).unwrap();
        for id in &ids {
            let node = kinds.get("source.text").unwrap().descriptor().instantiate(*id, &Default::default()).unwrap();
            Change::AddNode { canvas, node }.apply(&mut document).unwrap();
        }
        (Session::new(document).unwrap(), canvas, ids)
    }
    #[test]
    fn mixed_is_distinct_from_missing_and_explicit_schema_default() {
        let (mut session, canvas, ids) = session();
        let first = *ids.first().unwrap();
        let args = serde_json::json!({"canvas":canvas,"id":first,"name":"text","value":null});
        session.dispatch("node.param_set", &args).unwrap();
        let snapshot = Snapshot::read(&session, canvas, &ids).unwrap();
        assert_eq!(snapshot.fields.get("text"), Some(&SharedValue::Mixed));
        assert_eq!(snapshot.descriptor.id, "source.text");
        assert!(snapshot.matches(&session, canvas, &ids));
        let args = serde_json::json!({"canvas":canvas,"ids":ids,"revision":session.revision(),"name":"text","value":null});
        session.dispatch("node.params_set_bulk", &args).unwrap();
        assert!(!snapshot.matches(&session, canvas, &ids));
        let snapshot = Snapshot::read(&session, canvas, &ids).unwrap();
        assert_eq!(snapshot.fields.get("text"), Some(&SharedValue::Uniform(None)));
        assert!(!snapshot.matches(&Session::new(session.document().clone()).unwrap(), canvas, &ids));
        assert!(!snapshot.matches(&session, canvas, &BTreeSet::new()));
    }
}
