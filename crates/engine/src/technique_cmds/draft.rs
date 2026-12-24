//! `technique.draft`: what publishing a selection would most likely mean, for a person or an agent
//! to change and hand to `technique.check` and `technique.publish`. The cards nothing is made
//! from here are outputs, the sources feeding them inputs (of sources alone, what is made from
//! them), and a prompt typed on a generation card a setting; the names are the cards' own. For a
//! technique published before, it is the last version again, on the cards its copies were made from.
use super::{Last, called, source};
use crate::commands::{Context, Effect, Phase, invalid, params};
use nodecraft_graph::{Canvas, MAX_TECHNIQUE_NAME_BYTES, MAX_TECHNIQUE_PORTS, Node, Technique, upstream_of};
use nodecraft_nodes::{Category, technique};
use nodecraft_types::{CanvasId, Error, ErrorKind, Modality, NodeId, ParamControl, PortType, TechniqueId, Value};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};

/// Most inputs, outputs and settings offered to choose from, each.
const MAX_CHOICES: usize = 200;
/// Most characters of a value shown as an example.
const MAX_EXAMPLE: usize = 160;

/// An input or an output, as `technique.check` and `technique.publish` take it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechniqueDraftPort {
    pub node: NodeId,
    pub port: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// What it was in the version before, so cards using that keep their wires and values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// A setting, as the same commands take it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechniqueDraftParam {
    pub node: NodeId,
    pub param: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// What it was in the version before, so cards using that keep their wires and values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// The fields `technique.check` takes, and `technique.publish` with its new ids.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechniqueDraft {
    pub canvas: CanvasId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub technique: Option<TechniqueId>,
    pub name: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub inputs: Vec<TechniqueDraftPort>,
    pub outputs: Vec<TechniqueDraftPort>,
    pub params: Vec<TechniqueDraftParam>,
}

/// An output of a card that could be an input or an output of the technique.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechniquePortChoice {
    pub node: NodeId,
    pub port: String,
    /// The name it would get.
    pub name: String,
    /// What the card is called.
    pub card: String,
    #[serde(rename = "type")]
    pub port_type: PortType,
    /// Whether an app can ask for it: a text or a file, held by a source card.
    pub fillable: bool,
    /// What the card holds now, if that is text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<String>,
}

/// A parameter of a card that could be a setting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechniqueParamChoice {
    pub node: NodeId,
    pub param: String,
    pub name: String,
    pub card: String,
    /// What the card calls it.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<String>,
    /// Why the card can't run with the value it has: its provider switched that choice off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// What `technique.draft` answers with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechniqueSuggestion {
    pub draft: TechniqueDraft,
    pub inputs: Vec<TechniquePortChoice>,
    pub outputs: Vec<TechniquePortChoice>,
    pub params: Vec<TechniqueParamChoice>,
    /// The version the draft was filled in from.
    pub version: Option<u32>,
    /// The names of what that version had and this canvas no longer has.
    pub missing: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftParams {
    canvas: CanvasId,
    /// The cards to publish; all of the canvas when left out.
    #[serde(default)]
    nodes: Vec<NodeId>,
    /// The technique to publish the next version of.
    #[serde(default)]
    technique: Option<TechniqueId>,
}

fn fillable(node: &Node, port_type: PortType) -> bool {
    crate::app_cmds::source_kind(port_type).is_ok_and(|(kind, _)| kind == node.kind)
}

/// What a value of `modality` is called when nothing better is known.
fn noun(modality: Modality) -> &'static str {
    match modality {
        Modality::Text => "Text",
        Modality::Image => "Image",
        Modality::Video => "Video",
        Modality::Audio => "Sound",
        Modality::Mesh => "3D model",
        Modality::Style => "Style",
        Modality::Document => "Document",
    }
}

/// Whether a title is only the name of the file that was put on the card.
fn is_file_name(title: &str) -> bool {
    title.rsplit_once('.').is_some_and(|(stem, end)| !stem.is_empty() && (2..=5).contains(&end.len()) && end.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// `text` on one line, at most `chars` characters of it.
fn line(text: &str, chars: usize) -> String {
    let mut words = String::new();
    let mut left = chars;
    for word in text.split_whitespace() {
        if !words.is_empty() {
            words.push(' ');
        }
        for c in word.chars() {
            if left == 0 {
                words.push('…');
                return words;
            }
            words.push(c);
            left = left.saturating_sub(1);
        }
    }
    words
}

/// A name of at most as many bytes as a technique's names have.
fn bounded(name: &str) -> String {
    let mut end = name.len().min(MAX_TECHNIQUE_NAME_BYTES.saturating_sub(8));
    while !name.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    name.get(..end).unwrap_or_default().trim().to_owned()
}

/// `name`, or with the first number that makes it one nobody has.
fn unique(name: String, taken: &mut BTreeSet<String>) -> String {
    let mut own = name.clone();
    let mut n = 1u32;
    while !taken.insert(own.clone()) {
        n = n.saturating_add(1);
        own = format!("{name} {n}");
    }
    own
}

/// A port or parameter's name as words: `last_frame` is "Last frame".
fn words(name: &str) -> String {
    let spaced = name.replace(['_', '.'], " ");
    let mut chars = spaced.trim().chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn example(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Text(text) => {
            Some(line(&nodecraft_nodes::mention::display_start(text, MAX_EXAMPLE.saturating_add(1)), MAX_EXAMPLE)).filter(|text| !text.is_empty())
        }
        Value::Integer(n) => Some(n.0.to_string()),
        Value::Unsigned(n) => Some(n.0.to_string()),
        Value::Number(n) => Some(n.get().to_string()),
        Value::Bool(on) => Some(if *on { "On" } else { "Off" }.into()),
        Value::Media(_) | Value::List(_) => None,
    }
}

/// [`example`], with a choice as its setting calls it; none for one the setting doesn't list.
pub(super) fn shown(control: &ParamControl, value: Option<&Value>) -> Option<String> {
    match (control, value) {
        (ParamControl::Choice { options }, Some(Value::Text(value))) => options.iter().find(|option| &option.value == value).map(|option| option.label.clone()),
        (_, value) => example(value),
    }
}

/// What an input or output is called: after its card, unless the card is only called after its file.
fn port_name(c: &Context<'_>, node: &Node, port: &nodecraft_graph::Port) -> String {
    let title = node.title.trim();
    let card = if title.is_empty() || is_file_name(title) {
        match c.kinds.get(&node.kind) {
            Ok(kind) if kind.descriptor().category == Category::Source => noun(port.port_type.modality).to_owned(),
            Ok(kind) if title.is_empty() && node.kind != technique::ID => match kind.descriptor().category {
                // "Image generation" says how it is made; what comes out is an image.
                Category::Generation => noun(port.port_type.modality).to_owned(),
                _ => kind.descriptor().label.clone(),
            },
            _ => called(c.kinds, node),
        }
    } else {
        title.to_owned()
    };
    if node.outputs.len() < 2 {
        return bounded(&card);
    }
    let own = technique::interface(node).ok().filter(|_| node.kind == technique::ID);
    let own = own.and_then(|pinned| pinned.outputs.into_iter().find(|output| output.port == port.name)).map(|output| output.name);
    bounded(&own.unwrap_or_else(|| words(&port.name)))
}

/// The outputs of `nodes`: the first [`MAX_CHOICES`], and all of the cards `kept` names.
fn port_choices<'n>(c: &Context<'_>, nodes: impl Iterator<Item = &'n Node>, kept: &Kept<'_>) -> Vec<TechniquePortChoice> {
    nodes
        .flat_map(|node| node.outputs.iter().map(move |port| (node, port)))
        .enumerate()
        .filter(|(at, (node, _))| *at < MAX_CHOICES || kept.contains_key(&node.id))
        .map(|(_, (node, port))| TechniquePortChoice {
            node: node.id,
            port: port.name.clone(),
            name: port_name(c, node, port),
            card: called(c.kinds, node),
            port_type: port.port_type,
            fillable: fillable(node, port.port_type),
            example: example(node.params.get("text")).filter(|_| port.port_type.modality == Modality::Text && is_source(c, node)),
        })
        .collect()
}

fn is_source(c: &Context<'_>, node: &Node) -> bool {
    c.kinds.get(&node.kind).is_ok_and(|kind| kind.descriptor().category == Category::Source)
}

fn generates(c: &Context<'_>, node: &Node) -> bool {
    c.kinds.get(&node.kind).is_ok_and(|kind| kind.descriptor().category == Category::Generation)
}

/// What a draft uses, by card: the names of its settings, of which a card used for a port alone has
/// none. It is always among the choices, which are otherwise suggestions: they end somewhere, and
/// leave out what a card doesn't show at the moment.
type Kept<'a> = BTreeMap<NodeId, Vec<&'a str>>;

/// The parameters of cards that make something, those people change most first.
fn param_choices(c: &Context<'_>, nodes: &[&Node], fed: &BTreeSet<(NodeId, &str)>, kept: &Kept<'_>) -> Vec<TechniqueParamChoice> {
    let mut found = Vec::new();
    let mut suggested = 0usize;
    for node in nodes {
        let kept: &[&str] = kept.get(&node.id).map_or(&[], Vec::as_slice);
        let suggests = suggested < MAX_CHOICES && !is_source(c, node);
        if kept.is_empty() && !suggests {
            continue;
        }
        let Ok(instance) = c.kinds.get(&node.kind).and_then(|kind| kind.resolve_instance(node)) else { continue };
        // A value its setting no longer takes hides nothing: the others are what they are without it.
        let takes = |name: &String, value: &Value| {
            instance.params.params.iter().find(|spec| spec.name == *name).is_some_and(|spec| spec.control.validate_value(value).is_ok())
        };
        let taken = node.params.iter().filter(|(name, value)| takes(name, value)).map(|(name, value)| (name.clone(), value.clone())).collect();
        let resolved = instance.params.resolve(&taken, false).ok();
        for spec in &instance.params.params {
            if !kept.contains(&spec.name.as_str()) {
                // A prompt that comes in through a wire is what the wired card says.
                let wired = spec.name == nodecraft_nodes::generation::PROMPT && fed.contains(&(node.id, spec.name.as_str()));
                let shown =
                    resolved.as_ref().is_some_and(|resolved| resolved.visible.contains(&spec.name)) && !matches!(spec.control, ParamControl::Asset { .. });
                if !suggests || suggested >= MAX_CHOICES || wired || !shown {
                    continue;
                }
                suggested = suggested.saturating_add(1);
            }
            let now = node.params.get(&spec.name).or_else(|| resolved.as_ref()?.values.get(&spec.name));
            found.push(TechniqueParamChoice {
                node: node.id,
                param: spec.name.clone(),
                name: bounded(&spec.label),
                card: called(c.kinds, node),
                label: spec.label.clone(),
                example: shown(&spec.control, now),
                problem: super::switched_off::notice(c, node, &spec.name),
            });
        }
    }
    found
}

/// A title somebody gave, rather than the one a new canvas or project starts with.
fn given_title(title: &str) -> Option<&str> {
    let title = title.trim();
    let own = title.strip_prefix("Canvas").or_else(|| title.strip_prefix("Untitled")).unwrap_or(title).trim();
    (!own.is_empty() && !own.bytes().all(|b| b.is_ascii_digit())).then_some(title)
}

/// A technique's own name: what its canvas, its project or its result is called, else what it makes.
fn technique_name(c: &Context<'_>, canvas: &Canvas, whole: bool, outputs: &[&TechniquePortChoice], first: Option<&Node>) -> String {
    if let Some(title) = given_title(canvas.title()).or_else(|| given_title(c.document.title())).filter(|_| whole) {
        return bounded(title);
    }
    let titled = outputs
        .first()
        .map_or(first, |output| canvas.nodes().get(&output.node))
        .map(|node| node.title.trim())
        .filter(|title| !title.is_empty() && !is_file_name(title));
    match (titled, outputs.first()) {
        (Some(title), _) => bounded(title),
        (None, Some(output)) => format!("{} Technique", noun(output.port_type.modality)),
        (None, None) => String::new(),
    }
}

/// The nodes of `ids` on `canvas` as they are read: from the top down, and from left to right.
fn in_order(canvas: &Canvas, ids: impl IntoIterator<Item = NodeId>) -> Vec<&Node> {
    let mut nodes: Vec<&Node> = ids.into_iter().filter_map(|id| canvas.nodes().get(&id)).collect();
    nodes.sort_by(|a, b| a.pos.y.total_cmp(&b.pos.y).then(a.pos.x.total_cmp(&b.pos.x)).then(a.id.cmp(&b.id)));
    nodes
}

/// `from`, and every node reached from it along the wires.
fn made_from(canvas: &Canvas, from: BTreeSet<NodeId>) -> BTreeSet<NodeId> {
    let mut to: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for edge in canvas.edges().values() {
        to.entry(edge.from.node).or_default().push(edge.to.node);
    }
    let mut queue: Vec<NodeId> = from.into_iter().collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = queue.pop() {
        if seen.insert(id) {
            queue.extend(to.get(&id).into_iter().flatten().filter(|down| !seen.contains(down)));
        }
    }
    seen
}

fn port_of(choice: &TechniquePortChoice, taken: &mut BTreeSet<String>) -> TechniqueDraftPort {
    TechniqueDraftPort { node: choice.node, port: choice.port.clone(), name: unique(choice.name.clone(), taken), description: String::new(), key: None }
}

fn suggest(c: &Context<'_>, p: &DraftParams, last: Option<&Last<'_>>) -> Result<TechniqueSuggestion, Error> {
    let canvas = source(c, p.canvas)?;
    if canvas.nodes().is_empty() {
        return Err(Error::new(ErrorKind::Conflict, "This canvas is empty. Add some cards first."));
    }
    let whole = p.nodes.is_empty();
    let mut scope: BTreeSet<NodeId> = if whole { canvas.nodes().keys().copied().collect() } else { p.nodes.iter().copied().collect() };
    if let Some(id) = scope.iter().find(|id| !canvas.nodes().contains_key(id)) {
        return Err(Error::new(ErrorKind::NotFound, format!("Node {id} is not on this canvas.")));
    }
    // Sources alone make nothing: what was meant is what is made from them.
    let makes = |id: &NodeId| canvas.nodes().get(id).is_some_and(|node| !node.outputs.is_empty() && !is_source(c, node));
    if !whole && !scope.iter().any(makes) {
        scope = made_from(canvas, scope);
    }
    let gives = |id: NodeId| canvas.nodes().get(&id).is_some_and(|node| !node.outputs.is_empty());
    // Bypassed cards with nothing after them but others like them make nothing: what goes into them
    // is what ends here.
    let off = |id: &NodeId| canvas.nodes().get(id).is_some_and(|node| nodecraft_nodes::bypass::is_on(c.kinds, node));
    let mut idle: BTreeSet<NodeId> = scope.iter().copied().filter(off).collect();
    loop {
        let read =
            |id: &NodeId| canvas.edges().values().any(|e| e.from.node == *id && scope.contains(&e.to.node) && gives(e.to.node) && !idle.contains(&e.to.node));
        let used: Vec<NodeId> = idle.iter().copied().filter(|id| read(id)).collect();
        if used.is_empty() {
            break;
        }
        idle.retain(|id| !used.contains(id));
    }
    // Cards that only take something in, such as an export, don't use a result up.
    let goes_on: BTreeSet<NodeId> = canvas
        .edges()
        .values()
        .filter(|edge| scope.contains(&edge.from.node) && scope.contains(&edge.to.node) && gives(edge.to.node) && !idle.contains(&edge.to.node))
        .map(|edge| edge.from.node)
        .collect();
    let fed: BTreeSet<NodeId> = canvas.edges().values().map(|edge| edge.to.node).collect();
    let mut fed_ports: BTreeSet<(NodeId, &str)> = BTreeSet::new();
    for edge in canvas.edges().values() {
        fed_ports.insert((edge.to.node, edge.to.port.as_str()));
    }

    // A version published before shows every card, as its output may have moved to a new one.
    let offered = in_order(canvas, if last.is_some() { canvas.nodes().keys().copied().collect() } else { scope.clone() });
    let ends = |node: &Node| scope.contains(&node.id) && !goes_on.contains(&node.id) && !node.outputs.is_empty() && !is_source(c, node) && !off(&node.id);
    // What ends here is offered first.
    let (first, rest): (Vec<&Node>, Vec<&Node>) = offered.iter().copied().partition(|node| ends(node));
    let ending: BTreeSet<NodeId> = first.iter().map(|node| node.id).collect();
    let mut kept = Kept::new();
    match last {
        Some(last) => {
            for port in last.info.inputs.iter().chain(&last.info.outputs) {
                kept.extend(last.origin(port.node).map(|node| (node, Vec::new())));
            }
            for param in &last.info.params {
                if let Some(node) = last.origin(param.node) {
                    kept.entry(node).or_default().push(&param.param);
                }
            }
        }
        // Prompts typed on the cards that generate something.
        None => {
            for id in upstream_of(canvas, ending.iter().copied()) {
                let generates = canvas.nodes().get(&id).is_some_and(|node| generates(c, node));
                if generates && !fed_ports.contains(&(id, nodecraft_nodes::generation::PROMPT)) {
                    kept.insert(id, vec![nodecraft_nodes::generation::PROMPT]);
                }
            }
        }
    }
    let outputs = port_choices(c, first.iter().chain(&rest).copied(), &kept);
    let traced = upstream_of(canvas, offered.iter().map(|node| node.id));
    let traced = in_order(canvas, traced);
    let inputs = port_choices(c, traced.iter().copied().filter(|node| !fed.contains(&node.id)), &kept);
    let params = param_choices(c, &traced, &fed_ports, &kept);

    let draft = match last {
        Some(last) => return Ok(again(p, canvas, last, inputs, outputs, params)),
        None => {
            let ended: Vec<&TechniquePortChoice> = outputs.iter().filter(|choice| ending.contains(&choice.node)).take(MAX_TECHNIQUE_PORTS).collect();
            let made_from = upstream_of(canvas, ended.iter().map(|choice| choice.node));
            let mut taken = BTreeSet::new();
            let ins: Vec<TechniqueDraftPort> = inputs
                .iter()
                .filter(|choice| choice.fillable && made_from.contains(&choice.node) && !ending.contains(&choice.node))
                .take(MAX_TECHNIQUE_PORTS)
                .map(|choice| port_of(choice, &mut taken))
                .collect();
            let name = technique_name(c, canvas, whole, &ended, offered.first().copied());
            let outs = ended.into_iter().map(|choice| port_of(choice, &mut taken)).collect();
            let mut taken = BTreeSet::new();
            let settings = params
                .iter()
                .filter(|choice| choice.param == nodecraft_nodes::generation::PROMPT && made_from.contains(&choice.node) && kept.contains_key(&choice.node))
                .take(MAX_TECHNIQUE_PORTS)
                .map(|choice| TechniqueDraftParam {
                    node: choice.node,
                    param: choice.param.clone(),
                    name: unique(choice.name.clone(), &mut taken),
                    description: String::new(),
                    key: None,
                })
                .collect();
            TechniqueDraft {
                canvas: p.canvas,
                technique: None,
                name,
                description: String::new(),
                category: String::new(),
                tags: Vec::new(),
                inputs: ins,
                outputs: outs,
                params: settings,
            }
        }
    };
    Ok(TechniqueSuggestion { draft, inputs, outputs, params, version: None, missing: Vec::new() })
}

/// The last version again, on the cards its copies were made from.
fn again(
    p: &DraftParams,
    canvas: &Canvas,
    last: &Last<'_>,
    inputs: Vec<TechniquePortChoice>,
    outputs: Vec<TechniquePortChoice>,
    params: Vec<TechniqueParamChoice>,
) -> TechniqueSuggestion {
    let info: &Technique = last.info;
    let mut missing = Vec::new();
    let mut ports = |ports: &[nodecraft_graph::TechniquePort]| -> Vec<TechniqueDraftPort> {
        ports
            .iter()
            .zip(technique::port_keys(ports))
            .filter_map(|(port, key)| {
                let node =
                    last.origin(port.node).and_then(|id| canvas.nodes().get(&id)).filter(|node| node.outputs.iter().any(|output| output.name == port.port));
                if node.is_none() {
                    missing.push(port.name.clone());
                }
                Some(TechniqueDraftPort {
                    node: node?.id,
                    port: port.port.clone(),
                    name: port.name.clone(),
                    description: port.description.clone(),
                    key: Some(key),
                })
            })
            .collect()
    };
    let ins = ports(&info.inputs);
    let outs = ports(&info.outputs);
    let mut settings = Vec::new();
    for (param, key) in info.params.iter().zip(technique::param_keys(&info.params)) {
        match last.origin(param.node) {
            Some(node) if params.iter().any(|choice| choice.node == node && choice.param == param.param) => {
                settings.push(TechniqueDraftParam {
                    node,
                    param: param.param.clone(),
                    name: param.name.clone(),
                    description: param.description.clone(),
                    key: Some(key),
                });
            }
            _ => missing.push(param.name.clone()),
        }
    }
    let draft = TechniqueDraft {
        canvas: p.canvas,
        technique: Some(info.id),
        name: info.name.clone(),
        description: info.description.clone(),
        category: info.category.clone(),
        tags: info.tags.clone(),
        inputs: ins,
        outputs: outs,
        params: settings,
    };
    TechniqueSuggestion { draft, inputs, outputs, params, version: Some(info.version), missing }
}

pub(super) fn draft(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: DraftParams = params(value)?;
    if p.nodes.len() > nodecraft_graph::MAX_NODES {
        return Err(invalid("too many cards"));
    }
    let canvas = source(c, p.canvas)?;
    if c.phase == Phase::Preview {
        if canvas.nodes().is_empty() {
            return Err(Error::new(ErrorKind::Conflict, "This canvas is empty. Add some cards first."));
        }
        return Ok(Effect::None { result: Json::Null });
    }
    let suggestion = filled_in(c, &p)?;
    let result = serde_json::to_value(suggestion).map_err(|_| Error::new(ErrorKind::Internal, "a draft could not be described"))?;
    Ok(Effect::None { result })
}

fn filled_in(c: &Context<'_>, p: &DraftParams) -> Result<TechniqueSuggestion, Error> {
    let last = match p.technique {
        Some(technique) => Some(
            Last::of(c.document, technique, source(c, p.canvas)?)
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "that technique has no published version here"))?,
        ),
        None => None,
    };
    suggest(c, p, last.as_ref())
}

/// `technique.draft` for a caller that has the session, as [`super::check`] is.
pub fn suggestion(
    session: &crate::session::Session,
    canvas: CanvasId,
    nodes: Vec<NodeId>,
    technique: Option<TechniqueId>,
) -> Result<TechniqueSuggestion, Error> {
    filled_in(&session.context(Phase::Dispatch), &DraftParams { canvas, nodes, technique })
}
