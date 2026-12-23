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
                "Select between 2 and 256 nodes to edit shared parameters."
            }));
        }
        let graph = session.document().canvases().get(&canvas).ok_or_else(|| invalid("The selected canvas is unavailable."))?;
        let selected = ids.iter().map(|id| graph.nodes().get(id).ok_or_else(|| invalid("A selected node is unavailable."))).collect::<Result<Vec<_>, _>>()?;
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
                return Err(invalid("A selected node has incompatible ports."));
            }
            if nodes.first().is_some_and(|first: &&nodecraft_graph::Node| first.kind != node.kind) {
                return Err(invalid("Select nodes of the same kind."));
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
    /// How many control rows below the top of the window it starts, at the right edge; `None` is
    /// where the other panels at the right open.
    pub rows_down: Option<f32>,
}
impl Place {
    pub const CANVAS: Self = Self { title: "Shared parameters", noun: "node", min: 2, rows_down: None };
    /// Below a sheet's title and two toolbars, over the right of its table.
    pub const SHEET: Self = Self { title: "Row settings", noun: "row", min: 1, rows_down: Some(5.0) };
}

/// The line above a field: its name, and at the right whether the cards differ or none has set it, and
/// the button that puts it back. Returns the name's label and whether that was clicked.
fn field_head(ui: &mut egui::Ui, spec: &nodecraft_types::ParamSpec, state: &str, resets: bool, t: &crate::theme::Tokens) -> (egui::Response, bool) {
    let line = egui::vec2(ui.available_width(), t.min_target);
    ui.allocate_ui_with_layout(line, egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let reset = resets && controls::icon_button(ui, t, Icon::Retry, "Reset all to default", None, Size::Card, false).clicked();
        if !state.is_empty() {
            ui.label(Role::Hint.text(state, t.text_muted));
        }
        let label = ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let label = ui.add(egui::Label::new(Role::Label.text(&spec.label, t.text)).truncate());
            if let Some(description) = &spec.description {
                label.clone().on_hover_text(description);
            }
            label
        });
        (label.inner, reset)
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
        let corner = match place.rows_down {
            Some(rows) => ui.ctx().content_rect().right_top() + egui::vec2(-t.navigation_margin, t.control_row_height * rows + t.navigation_margin),
            None => crate::floating::bounds(ui.ctx(), t).home,
        };
        let shown = crate::floating::pinned(ui.ctx(), place.title, ui.id().with("bulk_parameters"), corner, t)
            .show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().interact_size.y = Role::Hint.line_height();
                    let (n, noun) = (ids.len(), place.noun);
                    ui.label(Role::Hint.text(format!("{n} selected {noun}{}", if n == 1 { "" } else { "s" }), t.text_muted));
                    if let Some(snapshot) = &self.snapshot {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(Role::Hint.text(&snapshot.descriptor.label, t.text_muted)).truncate());
                        });
                    }
                });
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
                    crate::floating::to_the_end(ui, t, |ui| {
                            ui.add_enabled_ui(enabled, |ui| {
                                let mut first = true;
                                for spec in &snapshot.descriptor.params.params {
                                    let Some(shared) = snapshot.fields.get(&spec.name) else { continue };
                                    // A workflow card's model is fixed: it runs the workflow it holds.
                                    if snapshot.descriptor.id == nodecraft_nodes::comfy_workflow::ID && spec.name == nodecraft_nodes::comfy_workflow::MODEL { continue; }
                                    if !std::mem::take(&mut first) {
                                        ui.add_space(t.space_s);
                                    }
                                    let row_enabled = snapshot.enabled.contains(&spec.name) && text_owner.is_none_or(|id| self.editor.field_owns_focus(&spec.name, id));
                                    ui.add_enabled_ui(row_enabled, |ui| { ui.push_id(&spec.name, |ui| {
                                        let model = matches!(spec.control, nodecraft_types::ParamControl::Model);
                                        let unset = matches!(shared, SharedValue::Uniform(None));
                                        let mixed_defaults = unset && snapshot.defaults_mixed.contains(&spec.name);
                                        let mixed = matches!(shared, SharedValue::Mixed) || mixed_defaults;
                                        let state = if model { "" } else if mixed_defaults { "Mixed defaults" } else if mixed { "Mixed" } else if unset { "Default" } else { "" };
                                        let (label, reset) = field_head(ui, spec, state, !model, t);
                                        if model {
                                            if nodecraft_nodes::generation::is_generation(&snapshot.descriptor.id) && spec.name == nodecraft_nodes::generation::MODEL {
                                                match shared {
                                                    SharedValue::Mixed => { ui.label(Role::Name.text("Mixed models", t.text)); }
                                                    SharedValue::Uniform(Some(Value::Text(model))) => { ui.add(egui::Label::new(Role::Name.text(model, t.text)).truncate()); }
                                                    _ => { ui.label(Role::Name.text(crate::card::NO_MODEL, t.text_muted)); }
                                                }
                                                if controls::button(if unset { "Choose model…" } else { "Change model…" }).size(Size::Card).show(ui, t).clicked() {
                                                    request=Some(Intent::OpenModel { canvas:snapshot.canvas,exact_ids:snapshot.ids.iter().copied().collect(),revision:snapshot.revision });
                                                }
                                            } else { ui.label("This model parameter has no shared migration picker."); }
                                            return;
                                        }
                                        let mut intent = None;
                                        if mixed {
                                            match &spec.control {
                                                nodecraft_types::ParamControl::Toggle => {
                                                    ui.horizontal(|ui| {
                                                        if controls::button("On for all").size(Size::Card).show(ui, t).clicked() { intent = Some(Some(Value::Bool(true))); }
                                                        if controls::button("Off for all").size(Size::Card).show(ui, t).clicked() { intent = Some(Some(Value::Bool(false))); }
                                                    });
                                                }
                                                nodecraft_types::ParamControl::Choice { .. } | nodecraft_types::ParamControl::Asset { .. } => {
                                                    intent = crate::card::control_with_mode(ui, &spec.control, None, &spec.name, &mut self.editor, label.id, t, true);
                                                }
                                                _ => {
                                                    if !self.editing_mixed.contains(&spec.name) && controls::button("Edit for all…").size(Size::Card).show(ui, t).clicked() {
                                                        self.editing_mixed.insert(spec.name.clone());
                                                        self.editor.begin_empty(&spec.name);
                                                    }
                                                    if self.editing_mixed.contains(&spec.name) {
                                                        intent = crate::card::control_with_mode(ui, &spec.control, None, &spec.name, &mut self.editor, label.id, t, true);
                                                    }
                                                }
                                            }
                                        } else if let SharedValue::Uniform(value) = shared {
                                            // Words not being edited stand on a field's ground, so that an empty one is there to click.
                                            let ground = ui.painter().add(egui::Shape::Noop);
                                            let shown = ui.scope(|ui| crate::card::control_with_mode(ui, &spec.control, value.as_ref().or(spec.default.as_ref()), &spec.name, &mut self.editor, label.id, t, false));
                                            if matches!(spec.control, nodecraft_types::ParamControl::Text { .. }) {
                                                ui.painter().set(ground, egui::epaint::RectShape::filled(shown.response.rect, t.control_radius, t.prompt_fill));
                                            }
                                            intent = shown.inner;
                                        }
                                        if reset { intent = Some(None); }
                                        if let Some(value) = intent {
                                            request = Some(Intent::Parameters(serde_json::json!({"canvas":snapshot.canvas,"ids":snapshot.ids,"revision":snapshot.revision,"name":spec.name,"value":value})));
                                        }
                                    }); });
                                }
                            });
                        });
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
