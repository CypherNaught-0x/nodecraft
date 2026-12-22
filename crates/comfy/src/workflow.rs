//! ComfyUI workflows: the API format the server executes, and conversion from the UI format the
//! ComfyUI editor saves.
//!
//! API format: `{"<node id>": {"class_type": "KSampler", "inputs": {"steps": 20,
//! "model": ["4", 0]}, "_meta": {"title": "…"}}}`, where a two-element `[node id, output index]`
//! array is a connection. UI format: `{"nodes": [...], "links": [...]}` with widget values stored
//! by position, which needs the server's [`NodeCatalog`] to map back to input names.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Map, Value};

use crate::ComfyError;
use crate::dynamic::{Lookup, MAX_GROWN, option};
use crate::object_info::{InputKind, InputSpec, NodeCatalog, NodeInfo};
use crate::ordered::OValue;

/// Cap on a workflow file.
pub const MAX_WORKFLOW_BYTES: usize = 32 * 1024 * 1024;
/// Cap on nodes in one workflow.
pub const MAX_NODES: usize = 10_000;
/// Longest chain of reroutes, primitives or bypassed nodes followed when resolving a link.
const MAX_LINK_HOPS: usize = 256;

/// Node types the ComfyUI editor shows but the server never executes.
const FRONTEND_ONLY: &[&str] = &["Note", "MarkdownNote", "Reroute", "PrimitiveNode", "SetNode", "GetNode"];

/// The value of one input in an API workflow.
#[derive(Clone, PartialEq)]
pub enum InputValue {
    /// Connected to output `output` of node `node`.
    Link { node: String, output: u32 },
    /// A literal value.
    Value(Value),
}

impl std::fmt::Debug for InputValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Link { .. } => f.write_str("Link"),
            Self::Value(value) => f.debug_tuple("Value").field(&crate::json_bounds::kind(value)).finish(),
        }
    }
}

impl InputValue {
    fn from_json(v: Value) -> Self {
        if let Value::Array(items) = &v
            && let [node, output] = items.as_slice()
            && let Some(output) = output.as_u64().and_then(|o| u32::try_from(o).ok())
        {
            let node = match node {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            };
            if let Some(node) = node {
                return Self::Link { node, output };
            }
        }
        Self::Value(v)
    }

    fn to_json(&self) -> Value {
        match self {
            Self::Link { node, output } => Value::Array(vec![Value::String(node.clone()), Value::from(*output)]),
            Self::Value(v) => v.clone(),
        }
    }
}

/// One node of an API workflow.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiNode {
    pub class_type: String,
    pub inputs: BTreeMap<String, InputValue>,
    /// The title the user gave the node in the editor, if any.
    pub title: Option<String>,
}

/// A workflow in the API format, ready to queue.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ApiWorkflow {
    pub nodes: BTreeMap<String, ApiNode>,
}

/// Node ids are usually numbers; order them numerically, then the rest by text.
pub(crate) fn id_order(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

impl ApiWorkflow {
    /// Reads a workflow file in either format. The UI format needs the server's `catalog`.
    /// See [`ApiWorkflow::convert`] to also get seed control modes and conversion warnings.
    pub fn parse(bytes: &[u8], catalog: Option<&NodeCatalog>) -> Result<Self, ComfyError> {
        Self::convert(bytes, catalog).map(|c| c.workflow)
    }

    fn from_api_json(v: Value) -> Result<Self, ComfyError> {
        let Value::Object(map) = v else {
            return Err(ComfyError::InvalidWorkflow("expected a JSON object of nodes".into()));
        };
        if map.len() > MAX_NODES {
            return Err(ComfyError::InvalidWorkflow(format!("{} nodes is more than the {MAX_NODES}-node limit", map.len())));
        }
        let mut nodes = BTreeMap::new();
        for (id, node) in map {
            let Value::Object(mut node) = node else {
                return Err(ComfyError::InvalidWorkflow(format!("node {id} is not an object")));
            };
            let Some(Value::String(class_type)) = node.remove("class_type") else {
                return Err(ComfyError::InvalidWorkflow(format!("node {id} has no class_type")));
            };
            let inputs = match node.remove("inputs") {
                Some(Value::Object(inputs)) => inputs.into_iter().map(|(k, v)| (k, InputValue::from_json(v))).collect(),
                None | Some(Value::Null) => BTreeMap::new(),
                Some(_) => return Err(ComfyError::InvalidWorkflow(format!("node {id}: inputs is not an object"))),
            };
            let title = node.get("_meta").and_then(|m| m.get("title")).and_then(Value::as_str).map(str::to_owned);
            nodes.insert(id, ApiNode { class_type, inputs, title });
        }
        if nodes.is_empty() {
            return Err(ComfyError::InvalidWorkflow("the workflow has no nodes".into()));
        }
        Ok(Self { nodes })
    }

    /// The API-format JSON the server's `/prompt` takes, also what "Open in ComfyUI" exports.
    /// Validates the shared JSON depth/item/byte limits before cloning any literal value.
    pub fn to_json(&self) -> Result<Value, ComfyError> {
        self.validate_budget(&mut crate::json_bounds::Budget::default(), 0)?;
        Ok(self.to_json_validated())
    }

    pub(crate) fn validate_budget(&self, budget: &mut crate::json_bounds::Budget, depth: usize) -> Result<(), ComfyError> {
        self.validate_budget_with(budget, depth, None)
    }

    fn validate_budget_with(&self, budget: &mut crate::json_bounds::Budget, depth: usize, replacement: Option<(&str, &str, &Value)>) -> Result<(), ComfyError> {
        if self.nodes.len() > MAX_NODES {
            return Err(ComfyError::InvalidWorkflow("workflow exceeds the 10000-node limit".into()));
        }
        budget.container(self.nodes.len(), depth)?;
        for (id, node) in &self.nodes {
            budget.key(id, depth + 1)?;
            budget.container(if node.title.is_some() { 3 } else { 2 }, depth + 1)?;
            budget.key("class_type", depth + 2)?;
            budget.text(&node.class_type, depth + 2)?;
            budget.key("inputs", depth + 2)?;
            let replacement = replacement.filter(|(target, _, _)| *target == id);
            let added = replacement.filter(|(_, name, _)| !node.inputs.contains_key(*name));
            budget.container(node.inputs.len().saturating_add(usize::from(added.is_some())), depth + 2)?;
            if let Some((_, name, value)) = added {
                budget.key(name, depth + 3)?;
                budget.value(value, depth + 3)?;
            }
            for (name, input) in &node.inputs {
                budget.key(name, depth + 3)?;
                if let Some((_, _, value)) = replacement.filter(|(_, target, _)| *target == name) {
                    budget.value(value, depth + 3)?;
                    continue;
                }
                match input {
                    InputValue::Value(value) => budget.value(value, depth + 3)?,
                    InputValue::Link { node, output } => {
                        budget.container(2, depth + 3)?;
                        budget.text(node, depth + 4)?;
                        budget.value(&Value::from(*output), depth + 4)?;
                    }
                }
            }
            if let Some(title) = &node.title {
                budget.key("_meta", depth + 2)?;
                budget.container(1, depth + 2)?;
                budget.key("title", depth + 3)?;
                budget.text(title, depth + 3)?;
            }
        }
        Ok(())
    }

    pub(crate) fn to_json_validated(&self) -> Value {
        let mut out = Map::new();
        for (id, node) in &self.nodes {
            let inputs: Map<String, Value> = node.inputs.iter().map(|(k, v)| (k.clone(), v.to_json())).collect();
            let mut obj = Map::new();
            obj.insert("class_type".into(), Value::String(node.class_type.clone()));
            obj.insert("inputs".into(), Value::Object(inputs));
            if let Some(title) = &node.title {
                obj.insert("_meta".into(), serde_json::json!({ "title": title }));
            }
            out.insert(id.clone(), Value::Object(obj));
        }
        Value::Object(out)
    }

    /// Node ids in numeric order.
    pub fn ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.nodes.keys().map(String::as_str).collect();
        ids.sort_by(|a, b| id_order(a, b));
        ids
    }

    /// Sets a literal input value, checked against the server's description of the input.
    pub fn set_input(&mut self, catalog: &NodeCatalog, node: &str, input: &str, value: Value) -> Result<(), ComfyError> {
        if let Err(error) = crate::json_bounds::Budget::default().value(&value, 0) {
            crate::json_bounds::dispose(value);
            return Err(error);
        }
        // Selectors may be copied into an error even when the node does not exist.
        let mut selectors = crate::json_bounds::Budget::default();
        selectors.text(node, 0)?;
        selectors.text(input, 0)?;
        // Validate both the current tree (safe replacement/drop) and its prospective aggregate.
        self.validate_budget(&mut crate::json_bounds::Budget::default(), 0)?;
        self.validate_budget_with(&mut crate::json_bounds::Budget::default(), 0, Some((node, input, &value)))?;
        let err = |message: String| ComfyError::InvalidInput { node: node.into(), input: input.into(), message };
        let n = self.nodes.get_mut(node).ok_or_else(|| err("no such node in the workflow".into()))?;
        let info = catalog.get(&n.class_type).ok_or_else(|| ComfyError::MissingNodes(vec![n.class_type.clone()]))?;
        info.set(&mut n.inputs, input, value).map_err(err)
    }

    /// Sets several literal inputs, `(node, input, value)`. A value for a choice that isn't made (the
    /// width of a resize that now scales by a multiplier) is left out: the server would ignore it.
    pub fn set_inputs<'a>(&mut self, catalog: &NodeCatalog, values: impl IntoIterator<Item = (&'a str, &'a str, Value)>) -> Result<(), ComfyError> {
        let mut values: Vec<_> = values.into_iter().collect();
        // A choice goes before the inputs it brings.
        values.sort_by_key(|(_, input, _)| input.matches('.').count());
        for (node, input, value) in values {
            let inactive = self
                .nodes
                .get(node)
                .and_then(|n| Some((n, catalog.get(&n.class_type)?)))
                .is_some_and(|(n, info)| info.lookup(&n.inputs, input) == Lookup::Inactive);
            if inactive {
                crate::json_bounds::dispose(value);
            } else {
                self.set_input(catalog, node, input, value)?;
            }
        }
        Ok(())
    }

    /// Checks the workflow against what the server has: missing node classes (custom nodes not
    /// installed), values the server would reject (including model files that aren't installed),
    /// missing required inputs and broken connections. Run before queueing to show a clear error
    /// card instead of a server error.
    pub fn check(&self, catalog: &NodeCatalog) -> CheckReport {
        let mut report = CheckReport::default();
        let mut budget = crate::json_bounds::Budget::default();
        let preflight = (|| -> Result<(), ComfyError> {
            self.validate_budget(&mut budget, 0)?;
            for (id, node) in &self.nodes {
                let Some(info) = catalog.get(&node.class_type) else { continue };
                budget.container(info.inputs.len(), 0)?;
                let inputs = info.active(&node.inputs);
                budget.container(inputs.len(), 0)?;
                for input in &inputs {
                    // Every input can produce a report row with copied context.
                    budget.text(id, 1)?;
                    budget.text(&input.name, 1)?;
                    budget.bytes(256)?;
                    if let Some(InputValue::Link { node: from, output }) = node.inputs.get(&input.name) {
                        if let Some(kind) = self.nodes.get(from).and_then(|src| catalog.get(&src.class_type)).and_then(|src| src.outputs.get(*output as usize))
                        {
                            budget.text(&kind.kind, 1)?;
                        }
                        if let InputKind::Link(kind) = &input.spec.kind {
                            budget.text(kind, 1)?;
                        }
                    }
                }
            }
            Ok(())
        })();
        if let Err(error) = preflight {
            report.problems.push(InputProblem { node: "-".into(), input: "-".into(), message: error.to_string() });
            return report;
        }
        let mut missing = HashSet::new();
        let mut editor_types: HashMap<&str, bool> = HashMap::new();
        for id in self.ids() {
            let Some(node) = self.nodes.get(id) else { continue };
            let Some(info) = catalog.get(&node.class_type) else {
                if missing.insert(node.class_type.clone()) {
                    report.missing_nodes.push(node.class_type.clone());
                }
                continue;
            };
            let mut problem = |input: &str, message: String| report.problems.push(InputProblem { node: id.into(), input: input.into(), message });
            for input in info.active(&node.inputs) {
                let (name, spec) = (input.name.as_str(), input.spec);
                match node.inputs.get(name) {
                    // A dynamic input newer than this client may be set through inputs of its own.
                    None if matches!(spec.kind, InputKind::Custom { .. }) && node.inputs.keys().any(|k| is_under(k, name)) => {}
                    None if input.required => problem(name, "required input is not set".into()),
                    None => {}
                    Some(InputValue::Value(v)) => {
                        // An input no node on the server has an output for can only be filled in the
                        // editor (a 3D view, a recording), so a value there is right.
                        let mut editor_only = || match &spec.kind {
                            InputKind::Link(ty) => *editor_types.entry(ty).or_insert_with(|| !catalog.produces(ty)),
                            _ => false,
                        };
                        if let Err(m) = spec.check(v)
                            && !editor_only()
                        {
                            problem(name, m);
                        }
                    }
                    Some(InputValue::Link { node: from, output }) => match self.nodes.get(from) {
                        None => problem(name, format!("connected to node {from}, which is not in the workflow")),
                        Some(src) => {
                            let out = catalog.get(&src.class_type).map(|i| i.outputs.get(*output as usize).map(|o| o.kind.clone()));
                            match (out, &spec.kind) {
                                (Some(None), _) => problem(name, format!("node {from} has no output {output}")),
                                (Some(Some(kind)), InputKind::Link(want)) if !types_match(&kind, want) => {
                                    problem(name, format!("expects {want} but is connected to {kind}"));
                                }
                                _ => {}
                            }
                        }
                    },
                }
            }
        }
        report
    }
}

/// ComfyUI's `*` type and comma-separated type lists match loosely, on either side: an output that
/// follows its input's type (`IMAGE,MASK`) fits wherever one of its types does.
fn types_match(have: &str, want: &str) -> bool {
    let any = |list: &str| list.split(',').any(|t| t.trim() == "*");
    have == want || any(have) || any(want) || want.split(',').any(|w| have.split(',').any(|h| h.trim() == w.trim()))
}

/// Whether `name` belongs to the dynamic input `parent`.
fn is_under(name: &str, parent: &str) -> bool {
    name.strip_prefix(parent).is_some_and(|rest| rest.starts_with('.'))
}

/// What [`ApiWorkflow::check`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckReport {
    /// Node classes the server doesn't have.
    pub missing_nodes: Vec<String>,
    pub problems: Vec<InputProblem>,
}

impl CheckReport {
    pub fn is_ok(&self) -> bool {
        self.missing_nodes.is_empty() && self.problems.is_empty()
    }

    /// The report as an error, or `Ok` when nothing is wrong.
    pub fn into_result(self) -> Result<(), ComfyError> {
        if !self.missing_nodes.is_empty() {
            return Err(ComfyError::MissingNodes(self.missing_nodes));
        }
        match self.problems.into_iter().next() {
            Some(p) => Err(ComfyError::InvalidInput { node: p.node, input: p.input, message: p.message }),
            None => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputProblem {
    pub node: String,
    pub input: String,
    pub message: String,
}

// ---- UI format -------------------------------------------------------------------------------

/// The result of reading a workflow file: the API workflow plus what the UI format carried that
/// the API format doesn't.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Conversion {
    pub workflow: ApiWorkflow,
    /// "Control after generate" modes (`fixed`, `randomize`, …) by (node, input), so the Workflow
    /// node can keep randomising seeds per run.
    pub controls: BTreeMap<(String, String), String>,
    /// Things worth a look after import: widget values that didn't line up with the server's
    /// inputs, unknown unconnected nodes that were ignored.
    pub warnings: Vec<String>,
}

struct UiNode {
    id: String,
    class: String,
    mode: i64,
    title: Option<String>,
    inputs: Vec<UiInput>,
    output_types: Vec<String>,
    has_output_links: bool,
    widgets: Value,
    /// The same values by input name, which newer editors save beside the positional list.
    named: Option<NamedWidgets>,
}

/// Widget values by input name. The editor's own widgets are among them: the "control after
/// generate" mode follows its input's value.
#[derive(Default)]
struct NamedWidgets {
    values: HashMap<String, Value>,
    controls: HashMap<String, String>,
}

impl NamedWidgets {
    /// Reads a node's `widgets_values_named`, whose order carries meaning.
    fn read(node: &OValue) -> Option<Self> {
        let entries = node.get("widgets_values_named")?.as_object()?;
        let mut named = Self::default();
        let mut last: Option<&str> = None;
        for (name, value) in entries {
            // A node with several modes numbers them: `control_after_generate#1`.
            if name == CONTROL_WIDGET || name.strip_prefix(CONTROL_WIDGET).is_some_and(|n| n.starts_with('#')) {
                if let (Some(input), Some(mode)) = (last.take(), value.as_str().filter(|mode| SEED_CONTROLS.contains(mode))) {
                    named.controls.insert(input.to_owned(), mode.to_owned());
                }
                continue;
            }
            named.values.insert(name.clone(), value.to_value());
            last = Some(name);
        }
        Some(named)
    }
}

struct UiInput {
    name: String,
    kind: String,
    link: Option<i64>,
    /// The input is a widget the editor also lets one wire.
    widget: bool,
}

enum Source<'a> {
    Link {
        node: &'a str,
        output: u32,
    },
    /// A value from a PrimitiveNode, with its own "control after generate" mode.
    Value(&'a Value, Option<String>),
}

/// ComfyUI writes ids as numbers; newer files may use strings.
fn id_text(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn parse_ui_node(v: &Value) -> Option<UiNode> {
    let id = id_text(v.get("id")?)?;
    let class = v.get("type")?.as_str()?.to_owned();
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    let inputs = v
        .get("inputs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|i| UiInput {
                    name: str_of(i, "name"),
                    kind: str_of(i, "type"),
                    link: i.get("link").and_then(Value::as_i64),
                    widget: i.get("widget").is_some_and(Value::is_object),
                })
                .collect()
        })
        .unwrap_or_default();
    let outputs = v.get("outputs").and_then(Value::as_array);
    let output_types = outputs.map(|a| a.iter().map(|o| str_of(o, "type")).collect()).unwrap_or_default();
    let has_output_links = outputs.is_some_and(|a| a.iter().any(|o| o.get("links").and_then(Value::as_array).is_some_and(|l| !l.is_empty())));
    Some(UiNode {
        id,
        class,
        mode: v.get("mode").and_then(Value::as_i64).unwrap_or(0),
        title: v.get("title").and_then(Value::as_str).map(str::to_owned),
        inputs,
        output_types,
        has_output_links,
        widgets: v.get("widgets_values").cloned().unwrap_or(Value::Null),
        named: None,
    })
}

/// Node modes in UI workflows.
const MODE_MUTED: i64 = 2;
const MODE_BYPASS: i64 = 4;

/// Values of the editor's "control after generate" widget, saved after seed widgets.
const SEED_CONTROLS: &[&str] = &["fixed", "increment", "decrement", "randomize"];
/// The name of that widget among a node's named values.
const CONTROL_WIDGET: &str = "control_after_generate";
/// Values the editor saves for an upload button, after a loader's required widgets.
const UPLOAD_MARKERS: &[&str] = &["image", "video", "audio", "upload"];

impl ApiWorkflow {
    /// Reads a workflow file in either format, keeping what the UI format adds (seed control
    /// modes) and warnings about the conversion. The UI format needs the server's `catalog`.
    pub fn convert(bytes: &[u8], catalog: Option<&NodeCatalog>) -> Result<Conversion, ComfyError> {
        let v: Value = crate::error::parse_json("workflow", bytes, MAX_WORKFLOW_BYTES)?;
        crate::json_bounds::Budget::default().value(&v, 0)?;
        if v.get("nodes").is_some_and(Value::is_array) {
            let catalog = catalog.ok_or_else(|| {
                ComfyError::InvalidWorkflow("this is a ComfyUI editor (UI) workflow; connect to a server to convert it, or export it in API format".into())
            })?;
            // Named widget values are read in document order, which `Value` doesn't keep.
            let named = v.get("nodes").and_then(Value::as_array).is_some_and(|nodes| nodes.iter().any(|n| n.get("widgets_values_named").is_some()));
            let ordered: Option<OValue> = named.then(|| crate::error::parse_json("workflow", bytes, MAX_WORKFLOW_BYTES)).transpose()?;
            return from_ui(&v, ordered.as_ref(), catalog);
        }
        Ok(Conversion { workflow: Self::from_api_json(v)?, ..Conversion::default() })
    }
}

fn from_ui(v: &Value, ordered: Option<&OValue>, catalog: &NodeCatalog) -> Result<Conversion, ComfyError> {
    let raw_nodes = v.get("nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    if raw_nodes.len() > MAX_NODES {
        return Err(ComfyError::InvalidWorkflow(format!("{} nodes is more than the {MAX_NODES}-node limit", raw_nodes.len())));
    }
    let subgraphs: HashSet<String> = v
        .get("definitions")
        .and_then(|d| d.get("subgraphs"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|s| s.get("id").and_then(Value::as_str)).map(str::to_owned).collect())
        .unwrap_or_default();
    let group_nodes = v.get("extra").and_then(|e| e.get("groupNodes")).and_then(Value::as_object);
    let ordered = ordered.and_then(|v| v.get("nodes")).and_then(OValue::as_array).unwrap_or_default();
    let mut nodes: HashMap<String, UiNode> = HashMap::new();
    for (n, raw) in raw_nodes.iter().enumerate() {
        let mut node = parse_ui_node(raw).ok_or_else(|| ComfyError::InvalidWorkflow("a node has no id or type".into()))?;
        node.named = ordered.get(n).and_then(NamedWidgets::read);
        if subgraphs.contains(&node.class) {
            return Err(ComfyError::InvalidWorkflow("subgraphs aren't supported yet; unpack them in ComfyUI and export again".into()));
        }
        let group_name = node.class.strip_prefix("workflow>").or_else(|| node.class.strip_prefix("workflow/"));
        if group_name.is_some_and(|g| group_nodes.is_none_or(|gn| gn.contains_key(g))) {
            return Err(ComfyError::InvalidWorkflow("group nodes aren't supported yet; convert them back to nodes in ComfyUI and export again".into()));
        }
        nodes.insert(node.id.clone(), node);
    }
    // link id -> (origin node, origin slot); both the array and the object link forms.
    let mut links: HashMap<i64, (String, u32)> = HashMap::new();
    for l in v.get("links").and_then(Value::as_array).into_iter().flatten() {
        let (id, origin, slot) = match l {
            Value::Array(a) => (a.first(), a.get(1), a.get(2)),
            Value::Object(_) => (l.get("id"), l.get("origin_id"), l.get("origin_slot")),
            _ => continue,
        };
        if let (Some(id), Some(origin), Some(slot)) = (id.and_then(Value::as_i64), origin.and_then(id_text), slot.and_then(Value::as_u64)) {
            links.insert(id, (origin, u32::try_from(slot).unwrap_or(u32::MAX)));
        }
    }
    // Frontend "set/get" variable nodes (KJNodes): a GetNode reads the SetNode with its name.
    let first_widget = |n: &UiNode| n.widgets.as_array().and_then(|a| a.first()).and_then(Value::as_str).map(str::to_owned);
    let setters: HashMap<String, i64> =
        nodes.values().filter(|n| n.class == "SetNode").filter_map(|n| Some((first_widget(n)?, n.inputs.first()?.link?))).collect();

    let resolve = |link: i64| -> Option<Source<'_>> {
        let mut current = link;
        let mut seen = HashSet::new();
        for _ in 0..MAX_LINK_HOPS {
            if !seen.insert(current) {
                return None;
            }
            let (origin_id, slot) = links.get(&current)?;
            let origin = nodes.get(origin_id)?;
            if origin.class == "Reroute" || origin.class == "SetNode" {
                current = origin.inputs.first()?.link?;
            } else if origin.class == "GetNode" {
                current = *setters.get(&first_widget(origin)?)?;
            } else if origin.class == "PrimitiveNode" {
                let widgets = origin.widgets.as_array()?;
                let mode = widgets.get(1).and_then(Value::as_str).filter(|s| SEED_CONTROLS.contains(s)).map(str::to_owned);
                return widgets.first().map(|v| Source::Value(v, mode));
            } else if origin.mode == MODE_MUTED {
                return None;
            } else if origin.mode == MODE_BYPASS {
                // A bypassed node passes through the input in the same slot when its type
                // matches (positive→positive, negative→negative), else the first input of that type.
                let ty = origin.output_types.get(*slot as usize)?;
                let wired = |i: &&UiInput| i.link.is_some() && !i.widget;
                let same_slot = origin.inputs.get(*slot as usize).filter(|i| &i.kind == ty && i.link.is_some());
                let same_type = || origin.inputs.iter().find(|i| &i.kind == ty && i.link.is_some());
                // An input that takes several types (`IMAGE,MASK`) is saved with all of them.
                let fits = || origin.inputs.iter().filter(wired).find(|i| types_match(&i.kind, ty));
                current = same_slot.or_else(same_type).or_else(fits)?.link?;
            } else {
                return Some(Source::Link { node: origin_id.as_str(), output: *slot });
            }
        }
        None
    };

    // Source bytes are bounded, but shared primitive values and catalog metadata can be
    // copied into many consumers. Charge the retained output before each clone.
    let mut output_budget = crate::json_bounds::Budget::default();
    let mut conversion = Conversion::default();
    let mut missing: Vec<String> = Vec::new();
    let mut ids: Vec<&String> = nodes.keys().collect();
    ids.sort_by(|a, b| id_order(a, b));
    for id in ids {
        let Some(node) = nodes.get(id) else { continue };
        if node.mode == MODE_MUTED || node.mode == MODE_BYPASS || matches!(node.class.as_str(), "SetNode" | "GetNode") {
            continue;
        }
        let Some(info) = catalog.get(&node.class) else {
            if FRONTEND_ONLY.contains(&node.class.as_str()) {
                continue;
            }
            // An unknown node wired into the graph is a missing custom node; an unconnected one is
            // most likely a frontend helper (group bypassers, bookmarks) and is left out.
            let connected = node.has_output_links || node.inputs.iter().any(|i| i.link.is_some());
            if connected {
                if !missing.contains(&node.class) {
                    missing.push(node.class.clone());
                }
            } else {
                conversion.warnings.push(format!("ignored node {id} ({}): not on the server and not connected", node.class));
            }
            continue;
        };
        output_budget.container(info.inputs.len().saturating_add(node.inputs.len()), 0)?;
        output_budget.text(&node.id, 1)?;
        output_budget.text(&node.class, 1)?;
        if let Some(title) = &node.title {
            output_budget.text(title, 1)?;
        }
        let mut widgets = Widgets::new(node, info);
        let mut converter = NodeConverter {
            id,
            node,
            resolve: &resolve,
            widgets: &mut widgets,
            budget: &mut output_budget,
            inputs: BTreeMap::new(),
            controls: &mut conversion.controls,
        };
        converter.convert(&info.inputs, "")?;
        converter.wires()?;
        let inputs = converter.inputs;
        if let Some((saved, consumed)) = widgets.unmatched() {
            conversion
                .warnings
                .push(format!("node {id} ({}): {saved} saved widget values but {consumed} matched the server's inputs; check its settings", node.class,));
        }
        conversion.workflow.nodes.insert(node.id.clone(), ApiNode { class_type: node.class.clone(), inputs, title: node.title.clone() });
    }
    if !missing.is_empty() {
        return Err(ComfyError::MissingNodes(missing));
    }
    if conversion.workflow.nodes.is_empty() {
        return Err(ComfyError::InvalidWorkflow("the workflow has no nodes the server can run".into()));
    }
    conversion.workflow.validate_budget(&mut crate::json_bounds::Budget::default(), 0)?;
    Ok(conversion)
}

/// A node's saved widget values: by name when the editor saved them so, else by position.
struct Widgets<'a> {
    node: &'a UiNode,
    positional: Option<std::iter::Peekable<std::slice::Iter<'a, Value>>>,
    consumed: usize,
    /// The node uploads a file, so the editor saves a marker for its button after the required
    /// widgets.
    has_upload: bool,
    upload_marker_checked: bool,
}

impl<'a> Widgets<'a> {
    fn new(node: &'a UiNode, info: &NodeInfo) -> Self {
        let positional = if node.named.is_some() { None } else { node.widgets.as_array().map(|a| a.iter().peekable()) };
        let has_upload = info.inputs.iter().any(|i| matches!(i.kind, InputKind::Combo { upload: Some(_), .. }));
        Self { node, positional, consumed: 0, has_upload, upload_marker_checked: false }
    }

    /// Whether the editor saved a value for `name`: always for the kinds it edits as a widget. For
    /// the others the node's own list of inputs says whether it is a widget or a socket; only a
    /// type NodeCraft doesn't know that isn't listed is judged by the server's description.
    fn saves(&self, spec: &InputSpec, name: &str) -> bool {
        match &spec.kind {
            InputKind::Link(_) | InputKind::Custom { .. } => {
                let mut listed = self.node.inputs.iter().filter(|i| i.name == name).peekable();
                if listed.peek().is_some() { listed.any(|i| i.widget) } else { spec.is_widget() }
            }
            _ => spec.is_widget(),
        }
    }

    /// The value saved for `name` and its "control after generate" mode.
    fn take(&mut self, spec: &InputSpec, name: &str) -> (Option<&'a Value>, Option<String>) {
        if let Some(named) = &self.node.named {
            return (named.values.get(name), named.controls.get(name).cloned());
        }
        let Some(values) = &mut self.positional else {
            return (self.node.widgets.get(name), None);
        };
        let value = values.next();
        self.consumed = self.consumed.saturating_add(usize::from(value.is_some()));
        let control = values.peek().and_then(|v| v.as_str()).filter(|s| SEED_CONTROLS.contains(s)).map(str::to_owned);
        let has_control = spec.control_after_generate || matches!(spec.kind, InputKind::Int { .. });
        let mode = control.filter(|_| has_control);
        if mode.is_some() {
            values.next();
            self.consumed = self.consumed.saturating_add(1);
        }
        (value, mode)
    }

    fn skip_upload_marker(&mut self) {
        if std::mem::replace(&mut self.upload_marker_checked, true) || !self.has_upload {
            return;
        }
        if let Some(values) = &mut self.positional
            && values.peek().and_then(|v| v.as_str()).is_some_and(|s| UPLOAD_MARKERS.contains(&s))
        {
            values.next();
            self.consumed = self.consumed.saturating_add(1);
        }
    }

    /// How many values were saved and how many found an input, when those differ.
    fn unmatched(&mut self) -> Option<(usize, usize)> {
        self.skip_upload_marker();
        self.positional.as_ref()?;
        let saved = self.node.widgets.as_array()?.len();
        (saved != self.consumed).then_some((saved, self.consumed))
    }
}

/// Turns one editor node's wires and widget values into API inputs.
struct NodeConverter<'a, 'b, R> {
    id: &'a str,
    node: &'a UiNode,
    resolve: &'b R,
    widgets: &'b mut Widgets<'a>,
    budget: &'b mut crate::json_bounds::Budget,
    inputs: BTreeMap<String, InputValue>,
    controls: &'b mut BTreeMap<(String, String), String>,
}

impl<'a, R: Fn(i64) -> Option<Source<'a>>> NodeConverter<'a, '_, R> {
    /// Converts `specs`, named under `prefix`. A dynamic input's own inputs follow it, as the
    /// editor saves them. Recursion follows the parsed catalog's nesting, which is bounded.
    fn convert(&mut self, specs: &[InputSpec], prefix: &str) -> Result<(), ComfyError> {
        for spec in specs {
            let name = format!("{prefix}{}", spec.name);
            if prefix.is_empty() && !spec.required {
                self.widgets.skip_upload_marker();
            }
            match &spec.kind {
                // Mostly wires, which `wires` copies; an editor may save values too.
                InputKind::Autogrow(grow) => {
                    if let Some(named) = &self.node.named {
                        let below = format!("{name}.");
                        for (item, value) in &named.values {
                            if item.strip_prefix(&below).is_some_and(|item| grow.has(item)) {
                                self.literal(item, Some(value))?;
                            }
                        }
                    }
                    continue;
                }
                InputKind::DynamicGroup { row, max, .. } => {
                    // The editor saves how many rows there are, then each row's values.
                    let (rows, _) = self.widgets.take(spec, &name);
                    let rows = rows.and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
                    for n in 0..rows.min(max.unwrap_or(MAX_GROWN)).min(MAX_GROWN) {
                        self.budget.container(row.len(), 3)?;
                        self.convert(row, &format!("{name}.{n}."))?;
                    }
                    continue;
                }
                _ => {}
            }
            let (saved, own_mode) = if self.widgets.saves(spec, &name) { self.widgets.take(spec, &name) } else { (None, None) };
            // The editor's seed mode belongs to whatever supplies the value: a primitive's own mode,
            // none for a live connection, else the node's saved one.
            let mode = match self.wire(&name) {
                Some(source) => self.connect(&name, source)?,
                None => {
                    self.literal(&name, saved)?;
                    own_mode
                }
            };
            if let Some(mode) = mode {
                self.budget.text(self.id, 1)?;
                self.budget.text(&name, 1)?;
                self.controls.insert((self.id.to_owned(), name.clone()), mode);
            }
            if let InputKind::DynamicCombo { options } = &spec.kind {
                let chosen = match self.inputs.get(&name) {
                    Some(InputValue::Value(Value::String(key))) => option(options, Some(key)),
                    _ => None,
                };
                if let Some(chosen) = chosen {
                    self.budget.container(chosen.inputs.len(), 3)?;
                    self.convert(&chosen.inputs, &format!("{name}."))?;
                }
            }
        }
        Ok(())
    }

    /// Copies the wires into inputs `/object_info` doesn't name: the items of a growing input, and
    /// inputs some custom nodes add at runtime.
    fn wires(&mut self) -> Result<(), ComfyError> {
        for input in &self.node.inputs {
            if !matches!(self.inputs.get(&input.name), Some(InputValue::Link { .. }))
                && let Some(source) = input.link.and_then(self.resolve)
            {
                self.connect(&input.name, source)?;
            }
        }
        Ok(())
    }

    fn wire(&self, name: &str) -> Option<Source<'a>> {
        self.node.inputs.iter().find(|i| i.name == name).and_then(|i| i.link).and_then(self.resolve)
    }

    /// Sets `name` to what is wired into it; returns the mode a primitive carries.
    fn connect(&mut self, name: &str, source: Source<'a>) -> Result<Option<String>, ComfyError> {
        match source {
            Source::Link { node, output } => {
                self.budget.key(name, 3)?;
                self.budget.text(node, 4)?;
                self.inputs.insert(name.to_owned(), InputValue::Link { node: node.into(), output });
                Ok(None)
            }
            Source::Value(value, mode) => {
                self.literal(name, Some(value))?;
                Ok(mode)
            }
        }
    }

    /// Sets `name` to a saved value; an empty one (`null`) leaves it unset, as the editor does.
    fn literal(&mut self, name: &str, value: Option<&Value>) -> Result<(), ComfyError> {
        let Some(value) = value.filter(|v| !v.is_null()) else { return Ok(()) };
        self.budget.key(name, 3)?;
        self.budget.value(value, 3)?;
        // The API format reads a bare list as a connection, so the editor wraps one that is a value.
        let value = if value.is_array() { serde_json::json!({ "__value__": value }) } else { value.clone() };
        self.inputs.insert(name.to_owned(), InputValue::Value(value));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;
    use serde_json::json;

    fn catalog() -> NodeCatalog {
        NodeCatalog::parse(fixtures::OBJECT_INFO.as_bytes()).unwrap().0
    }

    #[test]
    fn api_format_round_trips() {
        let wf = ApiWorkflow::parse(fixtures::API_WORKFLOW.as_bytes(), None).unwrap();
        assert_eq!(wf.ids(), ["3", "4", "5", "6", "7", "8", "9", "10"]);
        let ks = &wf.nodes["3"];
        assert_eq!(ks.class_type, "KSampler");
        assert_eq!(ks.inputs["model"], InputValue::Link { node: "10".into(), output: 0 });
        assert_eq!(ks.inputs["steps"], InputValue::Value(json!(20)));
        assert_eq!(wf.nodes["6"].title.as_deref(), Some("Positive"));
        let again = ApiWorkflow::parse(&serde_json::to_vec(&wf.to_json().unwrap()).unwrap(), None).unwrap();
        assert_eq!(again, wf);
        assert!(wf.check(&catalog()).is_ok(), "{:?}", wf.check(&catalog()));
    }

    #[test]
    fn ui_format_converts_like_the_api_export() {
        let c = catalog();
        let ui = ApiWorkflow::parse(fixtures::UI_WORKFLOW.as_bytes(), Some(&c)).unwrap();
        let api = ApiWorkflow::parse(fixtures::API_WORKFLOW.as_bytes(), None).unwrap();
        for id in api.ids() {
            assert_eq!(ui.nodes.get(id).map(|n| &n.inputs), Some(&api.nodes[id].inputs), "node {id}");
            assert_eq!(ui.nodes[id].class_type, api.nodes[id].class_type);
        }
        assert_eq!(ui.ids(), api.ids(), "notes, reroutes, primitives, muted and bypassed nodes are dropped");
        let conv = ApiWorkflow::convert(fixtures::UI_WORKFLOW.as_bytes(), Some(&c)).unwrap();
        assert_eq!(conv.controls.get(&("3".to_string(), "seed".to_string())).map(String::as_str), Some("fixed"), "the primitive's mode, not the stale one");
        assert!(ui.check(&c).is_ok(), "{:?}", ui.check(&c));
    }

    #[test]
    fn ui_format_needs_a_server() {
        let err = ApiWorkflow::parse(fixtures::UI_WORKFLOW.as_bytes(), None).unwrap_err();
        assert!(matches!(err, ComfyError::InvalidWorkflow(_)));
    }

    #[test]
    fn missing_custom_nodes_are_named() {
        let ui = fixtures::UI_WORKFLOW.replace("\"type\": \"VAEDecode\"", "\"type\": \"FancyCustomDecode\"");
        let err = ApiWorkflow::parse(ui.as_bytes(), Some(&catalog())).unwrap_err();
        assert_eq!(err, ComfyError::MissingNodes(vec!["FancyCustomDecode".into()]));
        assert!(err.to_string().contains("install the custom nodes"));

        let mut api = ApiWorkflow::parse(fixtures::API_WORKFLOW.as_bytes(), None).unwrap();
        api.nodes.get_mut("8").unwrap().class_type = "FancyCustomDecode".into();
        let report = api.check(&catalog());
        assert_eq!(report.missing_nodes, ["FancyCustomDecode"]);
        assert!(matches!(report.into_result(), Err(ComfyError::MissingNodes(_))));
    }

    #[test]
    fn check_finds_missing_models_and_bad_links() {
        let c = catalog();
        let mut wf = ApiWorkflow::parse(fixtures::API_WORKFLOW.as_bytes(), None).unwrap();
        wf.nodes.get_mut("4").unwrap().inputs.insert("ckpt_name".into(), InputValue::Value(json!("not_installed.safetensors")));
        wf.nodes.get_mut("3").unwrap().inputs.insert("latent_image".into(), InputValue::Link { node: "6".into(), output: 0 });
        wf.nodes.get_mut("3").unwrap().inputs.insert("negative".into(), InputValue::Link { node: "99".into(), output: 0 });
        wf.nodes.get_mut("8").unwrap().inputs.insert("samples".into(), InputValue::Link { node: "3".into(), output: 5 });
        wf.nodes.get_mut("3").unwrap().inputs.remove("steps");
        let report = wf.check(&c);
        let messages: Vec<String> = report.problems.iter().map(|p| format!("{} {} {}", p.node, p.input, p.message)).collect();
        assert_eq!(report.problems.len(), 5, "{messages:#?}");
        assert!(messages.iter().any(|m| m.starts_with("4 ckpt_name") && m.contains("not available")));
        assert!(messages.iter().any(|m| m.starts_with("3 latent_image") && m.contains("expects LATENT but is connected to CONDITIONING")));
        assert!(messages.iter().any(|m| m.starts_with("3 negative") && m.contains("not in the workflow")));
        assert!(messages.iter().any(|m| m.starts_with("8 samples") && m.contains("no output 5")));
        assert!(messages.iter().any(|m| m.starts_with("3 steps") && m.contains("required")));
    }

    #[test]
    fn set_input_validates() {
        let c = catalog();
        let mut wf = ApiWorkflow::parse(fixtures::API_WORKFLOW.as_bytes(), None).unwrap();
        wf.set_input(&c, "6", "text", json!("a red fox")).unwrap();
        assert_eq!(wf.nodes["6"].inputs["text"], InputValue::Value(json!("a red fox")));
        assert!(wf.set_input(&c, "3", "steps", json!(-1)).is_err());
        assert!(wf.set_input(&c, "3", "nope", json!(1)).is_err());
        assert!(wf.set_input(&c, "42", "steps", json!(1)).is_err());
        assert!(wf.set_input(&c, "3", "model", json!("x")).is_err(), "links can't be set to values");
    }

    #[test]
    fn hostile_workflows_are_errors() {
        let c = catalog();
        for bad in [
            "",
            "[]",
            "{}",
            r#"{"1":5}"#,
            r#"{"1":{"inputs":{}}}"#,
            r#"{"1":{"class_type":"X","inputs":7}}"#,
            r#"{"nodes":[{"id":1}],"links":[]}"#,
            r#"{"nodes":[],"links":[]}"#,
            r#"{"nodes":[{"id":1,"type":"Note"}],"links":[]}"#,
        ] {
            assert!(ApiWorkflow::parse(bad.as_bytes(), Some(&c)).is_err(), "{bad}");
        }
        // A reroute loop terminates.
        let looped = r#"{"nodes":[
            {"id":1,"type":"Reroute","inputs":[{"name":"","type":"*","link":2}],"outputs":[{"type":"*"}]},
            {"id":2,"type":"Reroute","inputs":[{"name":"","type":"*","link":1}],"outputs":[{"type":"*"}]},
            {"id":3,"type":"VAEDecode","inputs":[{"name":"samples","type":"LATENT","link":1},{"name":"vae","type":"VAE","link":null}],"widgets_values":[]}
        ],"links":[[1,2,0,3,0,"*"],[2,1,0,2,0,"*"]]}"#;
        let wf = ApiWorkflow::parse(looped.as_bytes(), Some(&c)).unwrap();
        assert!(wf.nodes["3"].inputs.is_empty());
        let subgraph = r#"{"nodes":[{"id":1,"type":"5d1f-uuid"}],"links":[],"definitions":{"subgraphs":[{"id":"5d1f-uuid"}]}}"#;
        assert!(ApiWorkflow::parse(subgraph.as_bytes(), Some(&c)).unwrap_err().to_string().contains("subgraphs"));
    }

    /// Replaces random leaves of the fixtures with hostile values; conversion, checking and
    /// discovery must never panic.
    #[test]
    fn mutated_workflows_never_panic() {
        let c = catalog();
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let hostile = [json!(null), json!(-1), json!(u64::MAX), json!(1e308), json!("x"), json!([]), json!({}), json!([1, -5]), json!(["3", 99999])];
        fn leaves(v: &Value) -> usize {
            match v {
                Value::Array(a) => a.iter().map(leaves).sum(),
                Value::Object(o) => o.values().map(leaves).sum(),
                _ => 1,
            }
        }
        for source in [fixtures::UI_WORKFLOW, fixtures::API_WORKFLOW] {
            let original: Value = serde_json::from_str(source).unwrap();
            for _ in 0..400 {
                let mut v = original.clone();
                for _ in 0..1 + next() % 4 {
                    let target = (next() % leaves(&v) as u64) as usize;
                    let mut i = 0;
                    replace_nth(&mut v, target, &mut i, &hostile[(next() % hostile.len() as u64) as usize]);
                }
                if let Ok(wf) = ApiWorkflow::parse(&serde_json::to_vec(&v).unwrap(), Some(&c)) {
                    let _ = wf.check(&c);
                    let _ = crate::discover(&wf, &c);
                }
            }
        }
    }

    fn replace_nth(v: &mut Value, target: usize, i: &mut usize, with: &Value) -> bool {
        match v {
            Value::Array(a) => a.iter_mut().any(|x| replace_nth(x, target, i, with)),
            Value::Object(o) => o.values_mut().any(|x| replace_nth(x, target, i, with)),
            leaf => {
                if *i == target {
                    *leaf = with.clone();
                    return true;
                }
                *i += 1;
                false
            }
        }
    }

    /// A UI workflow around the fixture catalog: `nodes` and `links` JSON arrays.
    fn ui(nodes: &str, links: &str) -> String {
        format!(r#"{{"nodes":[{nodes}],"links":[{links}]}}"#)
    }

    const CKPT: &str = r#"{"id":1,"type":"CheckpointLoaderSimple","outputs":[{"type":"MODEL","links":[1]},{"type":"CLIP","links":[2,3]},{"type":"VAE","links":[]}],"widgets_values":["sd_xl_base_1.0.safetensors"]}"#;
    const POS: &str = r#"{"id":2,"type":"CLIPTextEncode","inputs":[{"name":"clip","type":"CLIP","link":2}],"outputs":[{"type":"CONDITIONING","links":[4]}],"widgets_values":["pos"]}"#;
    const NEG: &str = r#"{"id":3,"type":"CLIPTextEncode","inputs":[{"name":"clip","type":"CLIP","link":3}],"outputs":[{"type":"CONDITIONING","links":[5]}],"widgets_values":["neg"]}"#;

    #[test]
    fn bypassed_node_passes_each_slot_through() {
        // A bypassed two-in/two-out conditioning node (like an advanced ControlNet apply) must
        // keep positive on positive and negative on negative.
        let bypassed = r#"{"id":4,"type":"SomeControlNetApply","mode":4,
            "inputs":[{"name":"positive","type":"CONDITIONING","link":4},{"name":"negative","type":"CONDITIONING","link":5}],
            "outputs":[{"type":"CONDITIONING","links":[6]},{"type":"CONDITIONING","links":[7]}]}"#;
        let sampler = r#"{"id":5,"type":"KSampler","inputs":[{"name":"model","type":"MODEL","link":1},{"name":"positive","type":"CONDITIONING","link":6},{"name":"negative","type":"CONDITIONING","link":7}],
            "outputs":[{"type":"LATENT","links":[]}],"widgets_values":[1,"fixed",20,7.0,"euler","normal",1.0]}"#;
        let links = "[1,1,0,5,0,\"MODEL\"],[2,1,1,2,0,\"CLIP\"],[3,1,1,3,0,\"CLIP\"],[4,2,0,4,0,\"CONDITIONING\"],[5,3,0,4,1,\"CONDITIONING\"],[6,4,0,5,1,\"CONDITIONING\"],[7,4,1,5,2,\"CONDITIONING\"]";
        let c = catalog();
        let conv = ApiWorkflow::convert(ui(&[CKPT, POS, NEG, bypassed, sampler].join(","), links).as_bytes(), Some(&c)).unwrap();
        let ks = &conv.workflow.nodes["5"].inputs;
        assert_eq!(ks["positive"], InputValue::Link { node: "2".into(), output: 0 });
        assert_eq!(ks["negative"], InputValue::Link { node: "3".into(), output: 0 });
        assert_eq!(conv.controls.get(&("5".to_string(), "seed".to_string())).map(String::as_str), Some("fixed"));
        assert!(conv.warnings.is_empty(), "{:?}", conv.warnings);
    }

    #[test]
    fn object_links_set_get_variables_and_linked_widgets() {
        let set = r#"{"id":10,"type":"SetNode","inputs":[{"name":"CONDITIONING","type":"CONDITIONING","link":11}],"outputs":[],"widgets_values":["cond"]}"#;
        let get = r#"{"id":11,"type":"GetNode","outputs":[{"type":"CONDITIONING","links":[12]}],"widgets_values":["cond"]}"#;
        let latent = r#"{"id":12,"type":"EmptyLatentImage","outputs":[{"type":"LATENT","links":[]}],"widgets_values":[512,512,1]}"#;
        // `steps` converted to an input and fed from a real node's INT output (batch_size here, for the test).
        let steps_src = r#"{"id":13,"type":"SomeIntNode","inputs":[],"outputs":[{"type":"INT","links":[14]}]}"#;
        let sampler = r#"{"id":5,"type":"KSampler","inputs":[{"name":"positive","type":"CONDITIONING","link":12},{"name":"steps","type":"INT","link":14,"widget":{"name":"steps"}}],
            "outputs":[{"type":"LATENT","links":[]}],"widgets_values":[1,"randomize",20,7.0,"euler","normal",1.0]}"#;
        let links = r#"{"id":11,"origin_id":2,"origin_slot":0,"target_id":10,"target_slot":0,"type":"CONDITIONING"},
                       {"id":12,"origin_id":11,"origin_slot":0,"target_id":5,"target_slot":1,"type":"CONDITIONING"},
                       {"id":14,"origin_id":13,"origin_slot":0,"target_id":5,"target_slot":2,"type":"INT"},
                       {"id":2,"origin_id":1,"origin_slot":1,"target_id":2,"target_slot":0,"type":"CLIP"}"#;
        let c = catalog();
        let err = ApiWorkflow::convert(ui(&[CKPT, POS, set, get, latent, steps_src, sampler].join(","), links).as_bytes(), Some(&c)).unwrap_err();
        assert_eq!(err, ComfyError::MissingNodes(vec!["SomeIntNode".into()]), "a connected unknown node is a missing custom node");
        let mut catalog_with_int = c.clone();
        let (extra, _) = NodeCatalog::parse(br#"{"SomeIntNode":{"input":{},"output":["INT"]}}"#).unwrap();
        catalog_with_int.extend(extra);
        let conv = ApiWorkflow::convert(ui(&[CKPT, POS, set, get, latent, steps_src, sampler].join(","), links).as_bytes(), Some(&catalog_with_int)).unwrap();
        let ks = &conv.workflow.nodes["5"].inputs;
        assert_eq!(ks["positive"], InputValue::Link { node: "2".into(), output: 0 }, "GetNode resolves through SetNode");
        assert_eq!(ks["steps"], InputValue::Link { node: "13".into(), output: 0 });
        assert_eq!(ks["cfg"], InputValue::Value(json!(7.0)), "values after the converted widget stay aligned");
        assert!(!conv.workflow.nodes.contains_key("10") && !conv.workflow.nodes.contains_key("11"));
    }

    #[test]
    fn upload_marker_after_required_widgets_and_mismatch_warnings() {
        let c = {
            let (c, _) = NodeCatalog::parse(
                br#"{"LoadThing":{"input":{"required":{"image":[["a.png"],{"image_upload":true}]},"optional":{"strength":["FLOAT",{"default":1.0}]}},"output":["IMAGE"]}}"#,
            )
            .unwrap();
            c
        };
        let node = r#"{"id":1,"type":"LoadThing","outputs":[{"type":"IMAGE","links":[]}],"widgets_values":["cat.png","image",0.5]}"#;
        let conv = ApiWorkflow::convert(ui(node, "").as_bytes(), Some(&c)).unwrap();
        assert_eq!(conv.workflow.nodes["1"].inputs["strength"], InputValue::Value(json!(0.5)), "the upload marker is skipped");
        assert!(conv.warnings.is_empty(), "{:?}", conv.warnings);

        let extra = r#"{"id":1,"type":"LoadThing","outputs":[{"type":"IMAGE","links":[]}],"widgets_values":["cat.png","image",0.5,"surprise"]}"#;
        let conv = ApiWorkflow::convert(ui(extra, "").as_bytes(), Some(&c)).unwrap();
        assert_eq!(conv.warnings.len(), 1);
        assert!(conv.warnings[0].contains("4 saved widget values but 3"), "{:?}", conv.warnings);
    }

    #[test]
    fn group_nodes_and_unconnected_helpers() {
        let c = catalog();
        let group = r#"{"nodes":[{"id":1,"type":"workflow>MyGroup"}],"links":[],"extra":{"groupNodes":{"MyGroup":{}}}}"#;
        assert!(ApiWorkflow::parse(group.as_bytes(), Some(&c)).unwrap_err().to_string().contains("group nodes"));
        let helper = r#"{"id":9,"type":"Fast Groups Bypasser (rgthree)","inputs":[],"outputs":[]}"#;
        let conv = ApiWorkflow::convert(ui(&[CKPT, helper].join(","), "").as_bytes(), Some(&c)).unwrap();
        assert_eq!(conv.warnings.len(), 1);
        assert!(conv.warnings[0].contains("not on the server and not connected"));
    }

    #[test]
    fn widget_values_by_name_and_string_ids() {
        let c = catalog();
        let ui = r#"{"nodes":[{"id":"a","type":"EmptyLatentImage","widgets_values":{"width":640,"height":480,"batch_size":2}}],"links":[]}"#;
        let wf = ApiWorkflow::parse(ui.as_bytes(), Some(&c)).unwrap();
        assert_eq!(wf.nodes["a"].inputs["width"], InputValue::Value(json!(640)));
        assert_eq!(wf.nodes["a"].inputs["batch_size"], InputValue::Value(json!(2)));
    }
}
