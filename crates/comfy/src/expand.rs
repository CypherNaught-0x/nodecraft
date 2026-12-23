//! Editor workflows as one flat graph: every subgraph and group node is replaced by the nodes
//! inside it, as ComfyUI does when it queues a workflow. A node inside gets the id
//! `<outer node>:<inner node>` (`10:3`, nested `10:4:1`), the one ComfyUI's own API export gives it.
//!
//! What crosses a subgraph's edge is followed rather than rewritten: a link inside that starts at
//! the subgraph's input leads to what is wired into that input outside, or to the value the outer
//! node shows for it ([`Graph::resolve`]).
//!
//! A file can nest and reuse subgraphs so that a few lines describe millions of nodes, so depth,
//! nodes and copied JSON are all bounded, and a subgraph inside itself is refused.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use serde_json::Value;

use crate::ComfyError;
use crate::json_bounds::Budget;
use crate::object_info::NodeCatalog;
use crate::ordered::OValue;
use crate::workflow::{MAX_NODES, types_match};

/// Deepest nesting of subgraphs and group nodes.
const MAX_DEPTH: usize = 32;
/// Longest chain of reroutes, primitives, bypassed nodes or subgraph edges followed for one link.
const MAX_LINK_HOPS: usize = 256;

/// Node modes in UI workflows.
const MODE_MUTED: i64 = 2;
const MODE_BYPASS: i64 = 4;

/// Values of the editor's "control after generate" widget, saved after seed widgets.
pub(crate) const SEED_CONTROLS: &[&str] = &["fixed", "increment", "decrement", "randomize"];
/// The name of that widget among a node's named values.
pub(crate) const CONTROL_WIDGET: &str = "control_after_generate";

/// A link of the flat graph; ids in a file are only unique within one subgraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct LinkId(usize);

/// Where a link starts.
enum Origin {
    /// A link the file names but doesn't have.
    Nowhere,
    Node {
        node: String,
        slot: u32,
    },
    /// An input of the subgraph the link is in (an index into [`Graph::edges`]).
    Edge(usize),
}

/// One input of one placed subgraph.
struct Edge {
    /// What is wired into it outside.
    link: Option<LinkId>,
    /// The value the outer node shows for it, when it is a widget.
    value: Option<Value>,
}

pub(crate) struct UiInput {
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) link: Option<LinkId>,
    /// The input is a widget the editor also lets one wire.
    pub(crate) widget: bool,
}

pub(crate) struct UiNode {
    pub(crate) id: String,
    pub(crate) class: String,
    mode: i64,
    pub(crate) title: Option<String>,
    pub(crate) inputs: Vec<UiInput>,
    output_types: Vec<String>,
    pub(crate) has_output_links: bool,
    pub(crate) widgets: Value,
    /// The same values by input name, which newer editors save beside the positional list.
    pub(crate) named: Option<NamedWidgets>,
    /// Values set on the outer node of the subgraph this node is in, by widget name.
    pub(crate) overrides: HashMap<String, Value>,
    /// Widgets with no place in the positional list: wired inside a group node, whose own list
    /// leaves them out.
    pub(crate) unlisted: HashSet<String>,
    scope: usize,
}

impl UiNode {
    /// Muted or bypassed: not run.
    pub(crate) fn is_off(&self) -> bool {
        self.mode == MODE_MUTED || self.mode == MODE_BYPASS
    }

    fn first_widget(&self) -> Option<&str> {
        self.widgets.as_array()?.first()?.as_str()
    }

    /// `Workflow>Name` in a file is a group node called `Name`.
    pub(crate) fn group_name(&self) -> Option<&str> {
        group_name(&self.class)
    }
}

fn group_name(class: &str) -> Option<&str> {
    class.strip_prefix("workflow>").or_else(|| class.strip_prefix("workflow/"))
}

/// Widget values by input name. The editor's own widgets are among them: the "control after
/// generate" mode follows its input's value.
#[derive(Default)]
pub(crate) struct NamedWidgets {
    pub(crate) values: HashMap<String, Value>,
    pub(crate) controls: HashMap<String, String>,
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

/// Where an input's value comes from.
pub(crate) enum Source<'a> {
    Link {
        node: &'a str,
        output: u32,
    },
    /// A value from a PrimitiveNode, with its own "control after generate" mode.
    Value(&'a Value, Option<String>),
    /// The value the outer node of a subgraph shows for this input; the mode stays the input's own.
    Shown(&'a Value),
}

/// ComfyUI writes ids as numbers; newer files may use strings.
fn id_text(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn items<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

fn text_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// Reads a node saved by the editor, called `id` in the flat graph; `link` finds its links.
fn parse_node(v: &Value, id: String, scope: usize, link: impl Fn(i64) -> LinkId) -> Option<UiNode> {
    let inputs = items(v, "inputs")
        .iter()
        .map(|i| UiInput {
            name: text_of(i, "name"),
            kind: text_of(i, "type"),
            link: i.get("link").and_then(Value::as_i64).map(&link),
            widget: i.get("widget").is_some_and(Value::is_object),
        })
        .collect();
    let outputs = items(v, "outputs");
    Some(UiNode {
        id,
        class: v.get("type")?.as_str()?.to_owned(),
        mode: v.get("mode").and_then(Value::as_i64).unwrap_or(0),
        title: v.get("title").and_then(Value::as_str).map(str::to_owned),
        inputs,
        output_types: outputs.iter().map(|o| text_of(o, "type")).collect(),
        has_output_links: outputs.iter().any(|o| !items(o, "links").is_empty()),
        widgets: v.get("widgets_values").cloned().unwrap_or(Value::Null),
        named: None,
        overrides: HashMap::new(),
        unlisted: HashSet::new(),
        scope,
    })
}

/// A link as saved: an array, or an object in newer files.
struct RawLink {
    id: i64,
    origin: String,
    slot: u32,
    target: Option<String>,
    target_slot: Option<usize>,
}

fn parse_link(l: &Value) -> Option<RawLink> {
    let field = |index: usize, key: &str| match l {
        Value::Array(a) => a.get(index),
        _ => l.get(key),
    };
    Some(RawLink {
        id: field(0, "id")?.as_i64()?,
        origin: id_text(field(1, "origin_id")?)?,
        slot: u32::try_from(field(2, "origin_slot")?.as_u64()?).unwrap_or(u32::MAX),
        target: field(3, "target_id").and_then(id_text),
        target_slot: field(4, "target_slot").and_then(Value::as_u64).and_then(|s| usize::try_from(s).ok()),
    })
}

/// A subgraph as the file defines it; any number of nodes may place it.
struct Definition<'a> {
    name: &'a str,
    nodes: &'a [Value],
    ordered: &'a [OValue],
    links: &'a [Value],
    inputs: Vec<&'a str>,
    /// Which inputs are widgets: they feed a widget inside.
    widgets: HashSet<usize>,
    /// The ids its links use for the subgraph's own inputs and outputs.
    input_node: String,
    output_node: String,
}

impl<'a> Definition<'a> {
    fn read(v: &'a Value, ordered: Option<&'a OValue>) -> Self {
        let edge = |key: &str, usual: &str| v.get(key).and_then(|n| n.get("id")).and_then(id_text).unwrap_or_else(|| usual.to_owned());
        let input_node = edge("inputNode", "-10");
        let (nodes, links) = (items(v, "nodes"), items(v, "links"));
        let from_inputs: HashMap<i64, usize> =
            links.iter().filter_map(parse_link).filter(|l| l.origin == input_node).filter_map(|l| Some((l.id, usize::try_from(l.slot).ok()?))).collect();
        let widgets = nodes
            .iter()
            .flat_map(|n| items(n, "inputs"))
            .filter(|i| i.get("widget").is_some_and(Value::is_object))
            .filter_map(|i| from_inputs.get(&i.get("link")?.as_i64()?).copied())
            .collect();
        Self {
            name: v.get("name").and_then(Value::as_str).unwrap_or("subgraph"),
            nodes,
            ordered: ordered.and_then(|o| o.get("nodes")).and_then(OValue::as_array).unwrap_or_default(),
            links,
            inputs: items(v, "inputs").iter().map(|i| i.get("name").and_then(Value::as_str).unwrap_or_default()).collect(),
            widgets,
            input_node,
            output_node: edge("outputNode", "-20"),
        }
    }
}

/// The values an outer node shows for what is inside its subgraph.
#[derive(Default)]
struct Shown {
    /// By input of the subgraph.
    inputs: HashMap<usize, Value>,
    /// By inner node and widget name.
    widgets: HashMap<String, HashMap<String, Value>>,
}

/// One graph to place: the file's own, or a subgraph for one outer node.
struct Level<'a> {
    /// What its node ids start with.
    prefix: String,
    parent: Option<usize>,
    nodes: &'a [Value],
    ordered: &'a [OValue],
    links: &'a [Value],
    /// The subgraph's inputs as indices into [`Graph::edges`].
    edges: Vec<usize>,
    /// The ids of the subgraph's input and output nodes.
    ends: Option<(String, String)>,
    widgets: HashMap<String, HashMap<String, Value>>,
}

/// What a level's outputs are, by output slot.
type Outputs = HashMap<usize, LinkId>;

/// A flat editor workflow.
#[derive(Default)]
pub(crate) struct Graph {
    pub(crate) nodes: HashMap<String, UiNode>,
    pub(crate) warnings: Vec<String>,
    links: Vec<Origin>,
    edges: Vec<Edge>,
    /// The outer nodes that were replaced by what is inside them.
    placed: HashMap<String, Outputs>,
    /// The enclosing scope of each scope; a scope is one placed graph.
    scopes: Vec<Option<usize>>,
    /// The link a SetNode stores, by scope and variable name.
    setters: HashMap<(usize, String), LinkId>,
}

fn invalid(message: String) -> ComfyError {
    ComfyError::InvalidWorkflow(message)
}

struct Flattener<'a> {
    catalog: &'a NodeCatalog,
    subgraphs: HashMap<&'a str, Rc<Definition<'a>>>,
    groups: Option<&'a serde_json::Map<String, Value>>,
    graph: Graph,
    /// Nodes placed so far, the replaced ones included.
    count: usize,
    /// JSON copied out of definitions, which one file can ask for many times over.
    copied: Budget,
}

impl Graph {
    pub(crate) fn read(v: &Value, ordered: Option<&OValue>, catalog: &NodeCatalog) -> Result<Self, ComfyError> {
        let ordered_subgraphs = ordered.and_then(|o| o.get("definitions")).and_then(|d| d.get("subgraphs")).and_then(OValue::as_array).unwrap_or_default();
        let mut subgraphs = HashMap::new();
        for (n, definition) in v.get("definitions").map(|d| items(d, "subgraphs")).unwrap_or_default().iter().enumerate() {
            if let Some(id) = definition.get("id").and_then(Value::as_str) {
                subgraphs.entry(id).or_insert_with(|| Rc::new(Definition::read(definition, ordered_subgraphs.get(n))));
            }
        }
        let mut flattener = Flattener {
            catalog,
            subgraphs,
            groups: v.get("extra").and_then(|e| e.get("groupNodes")).and_then(Value::as_object),
            graph: Self { links: vec![Origin::Nowhere], ..Self::default() },
            count: 0,
            copied: Budget::default(),
        };
        let root = Level {
            prefix: String::new(),
            parent: None,
            nodes: items(v, "nodes"),
            ordered: ordered.and_then(|v| v.get("nodes")).and_then(OValue::as_array).unwrap_or_default(),
            links: items(v, "links"),
            edges: Vec::new(),
            ends: None,
            widgets: HashMap::new(),
        };
        flattener.place(root, &mut Vec::new())?;
        let mut graph = flattener.graph;
        // Frontend "set/get" variable nodes (KJNodes): a GetNode reads the SetNode with its name.
        graph.setters = graph
            .nodes
            .values()
            .filter(|n| n.class == "SetNode")
            .filter_map(|n| Some(((n.scope, n.first_widget()?.to_owned()), n.inputs.first()?.link?)))
            .collect();
        Ok(graph)
    }

    fn link(&mut self, origin: Origin) -> LinkId {
        self.links.push(origin);
        LinkId(self.links.len().saturating_sub(1))
    }

    /// Follows `link` to the output or value it carries: through reroutes, variables, bypassed
    /// nodes and the edges of subgraphs. Nothing when it leads nowhere a run can follow.
    pub(crate) fn resolve(&self, link: LinkId) -> Option<Source<'_>> {
        let mut current = link;
        let mut seen = HashSet::new();
        // The value shown by the outermost node passed so far, used if nothing is wired further out.
        let mut shown = None;
        for _ in 0..MAX_LINK_HOPS {
            if !seen.insert(current) {
                break;
            }
            let next = match self.links.get(current.0) {
                Some(Origin::Node { node, slot }) => match self.step(node, *slot) {
                    Some(Step::Through(next)) => Some(next),
                    Some(Step::Found(source)) => return Some(source),
                    None => None,
                },
                Some(Origin::Edge(edge)) => self.edges.get(*edge).and_then(|edge| {
                    shown = edge.value.as_ref().or(shown);
                    edge.link
                }),
                Some(Origin::Nowhere) | None => None,
            };
            let Some(next) = next else { break };
            current = next;
        }
        shown.map(Source::Shown)
    }

    /// Where output `slot` of node `id` comes from.
    fn step<'a>(&'a self, id: &'a str, slot: u32) -> Option<Step<'a>> {
        let index = usize::try_from(slot).ok()?;
        if let Some(outputs) = self.placed.get(id) {
            return outputs.get(&index).copied().map(Step::Through);
        }
        let origin = self.nodes.get(id)?;
        Some(match origin.class.as_str() {
            "Reroute" | "SetNode" => Step::Through(origin.inputs.first()?.link?),
            "GetNode" => Step::Through(self.variable(origin)?),
            "PrimitiveNode" => {
                let widgets = origin.widgets.as_array()?;
                let mode = widgets.get(1).and_then(Value::as_str).filter(|s| SEED_CONTROLS.contains(s)).map(str::to_owned);
                Step::Found(Source::Value(widgets.first()?, mode))
            }
            _ if origin.mode == MODE_MUTED => return None,
            _ if origin.mode == MODE_BYPASS => {
                // A bypassed node passes through the input in the same slot when its type
                // matches (positive→positive, negative→negative), else the first input of that type.
                let ty = origin.output_types.get(index)?;
                let wired = |i: &&UiInput| i.link.is_some() && !i.widget;
                let same_slot = origin.inputs.get(index).filter(|i| &i.kind == ty && i.link.is_some());
                let same_type = || origin.inputs.iter().find(|i| &i.kind == ty && i.link.is_some());
                // An input that takes several types (`IMAGE,MASK`) is saved with all of them.
                let fits = || origin.inputs.iter().filter(wired).find(|i| types_match(&i.kind, ty));
                Step::Through(same_slot.or_else(same_type).or_else(fits)?.link?)
            }
            _ => Step::Found(Source::Link { node: id, output: slot }),
        })
    }

    /// The link the variable `get` reads was set from: in its own graph, else the ones around it.
    fn variable(&self, get: &UiNode) -> Option<LinkId> {
        let name = get.first_widget()?;
        let mut scope = Some(get.scope);
        while let Some(at) = scope {
            if let Some(link) = self.setters.get(&(at, name.to_owned())) {
                return Some(*link);
            }
            scope = self.scopes.get(at).copied().flatten();
        }
        None
    }
}

enum Step<'a> {
    Through(LinkId),
    Found(Source<'a>),
}

impl<'a> Flattener<'a> {
    /// Charges JSON copied out of a definition.
    fn copies(&mut self, charge: impl FnOnce(&mut Budget) -> Result<(), ComfyError>) -> Result<(), ComfyError> {
        charge(&mut self.copied).map_err(|_| invalid("its subgraphs unpack to more than NodeCraft can read".into()))
    }

    fn counted(&mut self) -> Result<(), ComfyError> {
        self.count = self.count.saturating_add(1);
        if self.count > MAX_NODES {
            return Err(invalid(format!("it has more than {MAX_NODES} nodes, counting those inside its subgraphs")));
        }
        Ok(())
    }

    fn scope(&mut self, parent: Option<usize>) -> usize {
        self.graph.scopes.push(parent);
        self.graph.scopes.len().saturating_sub(1)
    }

    fn insert(&mut self, node: UiNode, nested: bool) -> Result<(), ComfyError> {
        if nested && (self.graph.nodes.contains_key(&node.id) || self.graph.placed.contains_key(&node.id)) {
            return Err(invalid(format!("two nodes are called {} once its subgraphs are unpacked", node.id)));
        }
        self.graph.nodes.insert(node.id.clone(), node);
        Ok(())
    }

    /// Whether the file says what is inside `node`, so it is replaced by that.
    fn is_outer(&self, node: &UiNode) -> bool {
        !node.is_off() && (self.subgraphs.contains_key(node.class.as_str()) || self.group(node).is_some())
    }

    fn group(&self, node: &UiNode) -> Option<&'a Value> {
        self.groups?.get(node.group_name()?)
    }

    /// Places the nodes of `level`, and what is inside them. `path` names the subgraphs around it.
    fn place(&mut self, mut level: Level<'a>, path: &mut Vec<String>) -> Result<Outputs, ComfyError> {
        let nested = level.parent.is_some();
        let scope = self.scope(level.parent);
        let mut links: HashMap<i64, LinkId> = HashMap::new();
        let mut outputs = Outputs::new();
        for raw in level.links {
            if nested {
                self.copies(|budget| budget.value(raw, 1).and_then(|()| budget.bytes(level.prefix.len())))?;
            }
            let Some(link) = parse_link(raw) else { continue };
            let origin = match &level.ends {
                Some((input_node, _)) if link.origin == *input_node => {
                    usize::try_from(link.slot).ok().and_then(|slot| level.edges.get(slot)).map_or(Origin::Nowhere, |edge| Origin::Edge(*edge))
                }
                _ => Origin::Node { node: format!("{}{}", level.prefix, link.origin), slot: link.slot },
            };
            let id = self.graph.link(origin);
            links.insert(link.id, id);
            if let (Some((_, output_node)), Some(target), Some(slot)) = (&level.ends, &link.target, link.target_slot)
                && target == output_node
            {
                outputs.insert(slot, id);
            }
        }
        let mut outer = Vec::new();
        for (n, raw) in level.nodes.iter().enumerate() {
            self.counted()?;
            if nested {
                self.copies(|budget| budget.value(raw, 1).and_then(|()| budget.bytes(level.prefix.len())))?;
            }
            let id = raw.get("id").and_then(id_text);
            let parsed = id.and_then(|id| {
                let node = parse_node(raw, format!("{}{id}", level.prefix), scope, |link| links.get(&link).copied().unwrap_or(LinkId(0)))?;
                Some((id, node))
            });
            let (id, mut node) = parsed.ok_or_else(|| invalid("a node has no id or type".into()))?;
            node.named = level.ordered.get(n).and_then(NamedWidgets::read);
            node.overrides = level.widgets.remove(&id).unwrap_or_default();
            if self.is_outer(&node) {
                outer.push((node, raw));
            } else {
                self.insert(node, nested)?;
            }
        }
        for (node, raw) in outer {
            self.unpack(node, raw, path)?;
        }
        Ok(outputs)
    }

    /// Replaces the outer node `node`, saved as `raw`, by what is inside it.
    fn unpack(&mut self, node: UiNode, raw: &'a Value, path: &mut Vec<String>) -> Result<(), ComfyError> {
        if path.contains(&node.class) {
            return Err(invalid(format!("node {} is a subgraph that contains itself", node.id)));
        }
        if path.len() >= MAX_DEPTH {
            return Err(invalid(format!("its subgraphs are nested more than {MAX_DEPTH} deep")));
        }
        let (id, class) = (node.id.clone(), node.class.clone());
        if self.graph.nodes.contains_key(&id) || self.graph.placed.contains_key(&id) {
            return Err(invalid(format!("two nodes are called {id}")));
        }
        // Holds the name while its inside is placed.
        self.graph.placed.insert(id.clone(), Outputs::new());
        path.push(class);
        let outputs = match self.group(&node) {
            Some(group) => self.unpack_group(node, group, path)?,
            None => self.unpack_subgraph(node, raw, path)?,
        };
        path.pop();
        self.graph.placed.insert(id, outputs);
        Ok(())
    }

    fn unpack_subgraph(&mut self, node: UiNode, raw: &'a Value, path: &mut Vec<String>) -> Result<Outputs, ComfyError> {
        let Some(definition) = self.subgraphs.get(node.class.as_str()).cloned() else { return Ok(Outputs::new()) };
        self.copies(|budget| definition.inputs.iter().try_for_each(|name| budget.text(name, 1)))?;
        let (Shown { mut inputs, widgets }, matched) = shown(&definition, &node, raw);
        if !matched {
            let title = node.title.as_deref().unwrap_or(definition.name);
            self.graph.warnings.push(format!(
                "node {} ({title}): the values set on this subgraph don't match its inputs, so the values saved inside it are used; check its settings",
                node.id
            ));
        }
        // Matched by name, as the editor leaves out widgets nothing is wired into.
        let by_name: HashMap<&str, &UiInput> = node.inputs.iter().map(|i| (i.name.as_str(), i)).collect();
        let known: HashSet<&str> = definition.inputs.iter().copied().collect();
        let first = self.graph.edges.len();
        for (n, name) in definition.inputs.iter().enumerate() {
            let input = by_name.get(name).copied().or_else(|| node.inputs.get(n).filter(|i| !known.contains(i.name.as_str())));
            let value = node.overrides.get(*name).cloned().or_else(|| inputs.remove(&n)).filter(|v| !v.is_null());
            self.graph.edges.push(Edge { link: input.and_then(|i| i.link), value });
        }
        let level = Level {
            prefix: format!("{}:", node.id),
            parent: Some(node.scope),
            nodes: definition.nodes,
            ordered: definition.ordered,
            links: definition.links,
            edges: (first..self.graph.edges.len()).collect(),
            ends: Some((definition.input_node.clone(), definition.output_node.clone())),
            widgets,
        };
        self.place(level, path)
    }

    /// Places the nodes of a group node, the older form of a subgraph. Its nodes are numbered,
    /// its links name them by number, and its own inputs, outputs and widgets are whatever the
    /// nodes inside leave open, in order.
    fn unpack_group(&mut self, outer: UiNode, group: &'a Value, path: &mut Vec<String>) -> Result<Outputs, ComfyError> {
        let prefix = format!("{}:", outer.id);
        let scope = self.scope(Some(outer.scope));
        let raw_nodes = items(group, "nodes");
        let mut nodes = Vec::new();
        for (n, raw) in raw_nodes.iter().enumerate() {
            self.counted()?;
            self.copies(|budget| budget.value(raw, 1).and_then(|()| budget.bytes(prefix.len())))?;
            // Links outside the group mean nothing to the nodes inside.
            let mut node = parse_node(raw, format!("{prefix}{n}"), scope, |_| LinkId(0)).ok_or_else(|| invalid("a node in a group node has no type".into()))?;
            node.inputs.iter_mut().for_each(|input| input.link = None);
            nodes.push(node);
        }
        let mut feeds: HashSet<(usize, usize)> = HashSet::new();
        for raw in items(group, "links") {
            self.copies(|budget| budget.value(raw, 1).and_then(|()| budget.bytes(prefix.len())))?;
            let at = |n: usize| raw.get(n).and_then(Value::as_u64).and_then(|v| usize::try_from(v).ok());
            let (Some(from), Some(slot), Some(to), Some(input)) = (at(0), at(1), at(2), at(3)) else { continue };
            if from >= nodes.len() {
                continue;
            }
            let Some(target) = nodes.get_mut(to) else { continue };
            let Some(input) = target.inputs.get_mut(input) else { continue };
            let origin = Origin::Node { node: format!("{prefix}{from}"), slot: u32::try_from(slot).unwrap_or(u32::MAX) };
            input.link = Some(self.graph.link(origin));
            if input.widget {
                target.unlisted.insert(input.name.clone());
            }
            feeds.insert((from, slot));
        }
        let external: HashSet<(usize, usize)> = items(group, "external")
            .iter()
            .filter_map(|e| Some((usize::try_from(e.get(0)?.as_u64()?).ok()?, usize::try_from(e.get(1)?.as_u64()?).ok()?)))
            .collect();
        let config = |n: usize, side: &str, key: &str| group.get("config")?.get(n.to_string())?.get(side)?.get(key);
        let visible = |n: usize, side: &str, key: &str| config(n, side, key).and_then(|c| c.get("visible")).and_then(Value::as_bool);

        // The group's own inputs: what isn't wired inside, under its name, or `<node> <name>` once
        // that is taken by an earlier node's.
        let mut taken: HashSet<String> = HashSet::new();
        // The next number to try for a name; without it, many nodes of one name take ever longer.
        let mut numbers: HashMap<String, usize> = HashMap::new();
        let mut open: Vec<(usize, usize, String)> = Vec::new();
        let mut opened: HashSet<(usize, usize)> = HashSet::new();
        for (n, node) in nodes.iter().enumerate() {
            let label = node.title.as_deref().unwrap_or(&node.class);
            let mut unique = |name: &str| {
                let mut unique = name.to_owned();
                if taken.contains(&unique) {
                    unique = format!("{label} {name}");
                }
                if !taken.contains(&unique) {
                    taken.insert(unique.clone());
                    return unique;
                }
                let again = numbers.entry(unique.clone()).or_insert(1);
                loop {
                    unique = format!("{label} {name} {again}");
                    *again = again.saturating_add(1);
                    if taken.insert(unique.clone()) {
                        return unique;
                    }
                }
            };
            let named = |name: &str| config(n, "input", name).and_then(|c| c.get("name")).and_then(Value::as_str).unwrap_or(name).to_owned();
            // Its widgets take their names first.
            let widgets = self.catalog.get(&node.class).map(|info| info.inputs.as_slice()).unwrap_or_default();
            for spec in widgets.iter().filter(|spec| spec.is_widget() && !node.unlisted.contains(&spec.name)) {
                let name = unique(&named(&spec.name));
                if let Some(i) = node.inputs.iter().position(|i| i.name == spec.name && i.link.is_none()) {
                    opened.insert((n, i));
                    open.push((n, i, name));
                }
            }
            for (i, input) in node.inputs.iter().enumerate().filter(|(_, input)| !input.widget && input.link.is_none()) {
                if visible(n, "input", &input.name) != Some(false) && !opened.contains(&(n, i)) {
                    open.push((n, i, unique(&named(&input.name))));
                }
            }
        }
        let by_name: HashMap<&str, &UiInput> = outer.inputs.iter().map(|i| (i.name.as_str(), i)).collect();
        // A renamed or unusually named input is still found by its place among the sockets.
        let outer_sockets: Vec<&UiInput> = outer.inputs.iter().filter(|i| !i.widget).collect();
        let is_socket = |(n, i, _): &&(usize, usize, String)| nodes.get(*n).and_then(|node| node.inputs.get(*i)).is_some_and(|input| !input.widget);
        let same_count = open.iter().filter(is_socket).count() == outer_sockets.len();
        let mut wires = Vec::new();
        let mut place = 0usize;
        for entry in &open {
            let by_place = if is_socket(&entry) {
                place = place.saturating_add(1);
                outer_sockets.get(place.saturating_sub(1)).copied().filter(|_| same_count)
            } else {
                None
            };
            let Some(input) = nodes.get(entry.0).and_then(|node| node.inputs.get(entry.1)) else { continue };
            let found = by_name.get(entry.2.as_str()).copied().or_else(|| by_place.filter(|outer| outer.kind == input.kind));
            if let Some(link) = found.and_then(|outer| outer.link) {
                wires.push((entry.0, entry.1, link));
            }
        }
        for (n, i, link) in wires {
            if let Some(input) = nodes.get_mut(n).and_then(|node| node.inputs.get_mut(i)) {
                input.link = Some(link);
            }
        }

        // Its outputs: those nothing inside uses, or that are also wired outside.
        let mut outputs = Outputs::new();
        for (n, node) in nodes.iter().enumerate() {
            for slot in 0..node.output_types.len() {
                let shown = !feeds.contains(&(n, slot)) || external.contains(&(n, slot));
                if visible(n, "output", &slot.to_string()).unwrap_or(shown) {
                    let origin = Origin::Node { node: format!("{prefix}{n}"), slot: u32::try_from(slot).unwrap_or(u32::MAX) };
                    outputs.insert(outputs.len(), self.graph.link(origin));
                }
            }
        }
        if let Some(values) = outer.widgets.as_array().filter(|values| !values.is_empty()) {
            let shared = crate::workflow::share_widgets(values, &mut nodes, self.catalog);
            if shared != Some(true) {
                let name = outer.group_name().unwrap_or_default();
                self.graph
                    .warnings
                    .push(format!("node {} ({name}): the values set on this group node don't all match what is inside it; check its settings", outer.id));
            }
            if shared.is_none() {
                nodes.iter_mut().for_each(|node| node.unlisted.clear());
            }
        } else {
            nodes.iter_mut().for_each(|node| node.unlisted.clear());
        }
        let mut nested = Vec::new();
        for (n, node) in nodes.into_iter().enumerate() {
            if self.is_outer(&node) {
                nested.extend(raw_nodes.get(n).map(|raw| (node, raw)));
            } else {
                self.insert(node, true)?;
            }
        }
        for (node, raw) in nested {
            self.unpack(node, raw, path)?;
        }
        Ok(outputs)
    }
}

/// The values the outer node `node` (saved as `raw`) shows for `definition`'s inputs and inner
/// widgets, and whether every one of them found its place. Files save them in three ways: by
/// input name; by position, one per widget input; and, before ComfyUI made every shown widget an
/// input, by position in a list of `[inner node, widget]` pairs.
fn shown(definition: &Definition<'_>, node: &UiNode, raw: &Value) -> (Shown, bool) {
    let mut shown = Shown::default();
    // A file can list hundreds of thousands of inputs and as many values, so none is searched for.
    let mut numbered: HashMap<&str, usize> = HashMap::new();
    for (n, name) in definition.inputs.iter().enumerate() {
        numbered.entry(name).or_insert(n);
    }
    let by_name = |values: &mut dyn Iterator<Item = (&str, &Value)>| {
        let mut inputs = HashMap::new();
        for (name, value) in values {
            if let Some(n) = numbered.get(name) {
                inputs.insert(*n, value.clone());
            }
        }
        inputs
    };
    if let Some(named) = node.named.as_ref().filter(|named| !named.values.is_empty()) {
        shown.inputs = by_name(&mut named.values.iter().map(|(name, value)| (name.as_str(), value)));
        return (shown, true);
    }
    let values = match &node.widgets {
        Value::Object(values) => {
            shown.inputs = by_name(&mut values.iter().map(|(name, value)| (name.as_str(), value)));
            return (shown, true);
        }
        Value::Array(values) if !values.is_empty() => values,
        _ => return (shown, true),
    };
    enum Place<'a> {
        Input(usize),
        Widget(String, &'a str),
        Unknown,
    }
    let marked: HashSet<&str> = node.inputs.iter().filter(|i| i.widget).map(|i| i.name.as_str()).collect();
    let own: Vec<usize> =
        definition.inputs.iter().enumerate().filter(|(n, name)| definition.widgets.contains(n) || marked.contains(*name)).map(|(n, _)| n).collect();
    let pairs = raw.get("properties").map(|p| items(p, "proxyWidgets")).unwrap_or_default();
    let paired = pairs.iter().map(|pair| match (pair.get(0).and_then(id_text), pair.get(1).and_then(Value::as_str)) {
        // `-1` is the outer node itself.
        (Some(id), Some(name)) if id == "-1" => numbered.get(name).copied().map_or(Place::Unknown, Place::Input),
        (Some(id), Some(name)) => Place::Widget(id, name),
        _ => Place::Unknown,
    });
    let places: Vec<Place<'_>> = if !pairs.is_empty() && pairs.len() == values.len() {
        paired.collect()
    } else if own.len() == values.len() {
        own.into_iter().map(Place::Input).collect()
    } else if own.len().saturating_add(pairs.len()) == values.len() {
        own.into_iter().map(Place::Input).chain(paired).collect()
    } else {
        return (shown, false);
    };
    let mut matched = true;
    for (place, value) in places.into_iter().zip(values) {
        match place {
            Place::Input(n) => {
                shown.inputs.insert(n, value.clone());
            }
            Place::Widget(id, name) => {
                shown.widgets.entry(id).or_default().insert(name.to_owned(), value.clone());
            }
            Place::Unknown => matched = false,
        }
    }
    (shown, matched)
}

#[cfg(test)]
#[path = "expand_tests.rs"]
mod tests;
