//! `history.continue` (#1248): go on with several results at once. The chosen results become source
//! cards collected by a Batch, and the Batch takes over the wires that carried the result in use,
//! so the cards behind it run once per chosen result.
//!
//! - **One undo step.** Cards, Batch and wires are one changeset; undo brings the old wires back.
//! - **The old wires are replaced, never kept beside the new ones**, so no job runs twice over. The
//!   card the results came from, its results and the one in use stay as they are.
//! - **Nothing runs.** The answer names the cards that take the results, so their price can be
//!   asked for (`run.quote`) before anything is bought.
//! - **All or nothing.** A result that is gone, whose file is missing or that is of another kind
//!   refuses the whole request.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use crate::history_cmds::{fan_of, list_items, result_value, source_kind};
use crate::library_attach_cmds::{DEFAULT_STEP, MAX_COORDINATE, MAX_ITEMS, MAX_STEP, columns, within};
use crate::library_browse_cmds::{kind_of, short_label};
use nodecraft_exec::node_mentions;
use nodecraft_graph::{Canvas, CanvasKind, Change, Changeset, Edge, Endpoint, Generation, Node, Position};
use nodecraft_nodes::{Registry, batch, router};
use nodecraft_types::{CanvasId, EdgeId, Error, ErrorKind, GenerationId, Modality, NodeId, ParamValues, Value};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

/// The node config key recording which result a card made this way holds: JSON text.
pub const ORIGIN_CONFIG: &str = "nodecraft.from_result";

/// One result to go on with, or one value of it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chosen {
    pub node: NodeId,
    pub generation: GenerationId,
    /// The output; when absent the one that feeds other cards, else the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// The value of a list output; every one when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<usize>,
}

/// What a card made this way recorded of the result it holds.
pub fn origin(node: &Node) -> Option<Chosen> {
    match node.config.get(ORIGIN_CONFIG) {
        Some(Value::Text(text)) => serde_json::from_str(text).ok(),
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContinueParams {
    canvas: CanvasId,
    results: Vec<Chosen>,
    /// The Batch's id, or the one source card's; every other new id is derived from it.
    id: NodeId,
    /// The first source card's top-left corner.
    at: Position,
    #[serde(default)]
    step: Option<f32>,
}

/// A value to place, and where it came from.
struct Piece<'a> {
    from: Chosen,
    value: &'a Value,
    modality: Modality,
    title: String,
}

/// How a card takes several values wired into `port`: one run for each, or all in one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
enum Takes {
    Each,
    Together,
}

fn refused(message: String) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn not_found(message: &str) -> Error {
    Error::new(ErrorKind::NotFound, message)
}

/// The output a result is read from where none is named: the one that feeds other cards, else the first.
pub fn output_of<'a>(canvas: &Canvas, node: &'a Node) -> Option<&'a str> {
    let feeds = |port: &str| canvas.edges().values().any(|edge| edge.from.node == node.id && edge.from.port == port);
    node.outputs.iter().find(|port| feeds(&port.name)).or_else(|| node.outputs.first()).map(|port| port.name.as_str())
}

/// How many values a list holds on output `port` of `result`; `None` where it isn't a list. Counts no
/// further than one more than can go on.
fn count_of(node: &Node, result: &Generation, port: &str) -> Option<usize> {
    match node.outputs.iter().position(|output| output.name == port).and_then(|at| result.outputs.get(at)) {
        Some(Value::List(items)) => Some(list_items(items, !result.items.is_empty()).take(MAX_ITEMS + 1).count()),
        _ => None,
    }
}

/// Every value of `result` on output `port`, each on its own.
pub fn values_of(node: &Node, result: &Generation, port: &str) -> Vec<Chosen> {
    let one = |item| Chosen { node: node.id, generation: result.id, port: Some(port.to_owned()), item };
    count_of(node, result, port).map_or_else(|| vec![one(None)], |count| (0..count).map(|item| one(Some(item))).collect())
}

/// The values one item of a batch made, on output `port` of `result`.
pub fn values_of_item(node: &Node, result: &Generation, port: &str, item: usize) -> Vec<Chosen> {
    let mut values = values_of(node, result, port);
    values.retain(|value| value.item.is_some_and(|at| fan_of(node, result.id, port, at) == Some(item)));
    values
}

/// Every value the request names, in its order.
fn pieces<'a>(c: &'a Context<'_>, canvas: &Canvas, p: &ContinueParams) -> Result<Vec<Piece<'a>>, Error> {
    let mut found: Vec<Piece<'a>> = Vec::new();
    let mut seen = BTreeSet::new();
    for chosen in &p.results {
        let node = canvas.nodes().get(&chosen.node).ok_or_else(|| not_found("a chosen result's card is not on this canvas"))?;
        let port = match &chosen.port {
            Some(port) => port.as_str(),
            None => output_of(canvas, node).ok_or_else(|| not_found("the node has no outputs"))?,
        };
        let index = node.history.iter().position(|g| g.id == chosen.generation).ok_or_else(|| not_found("the node has no such result"))?;
        let result = node.history.get(index).ok_or_else(|| not_found("the node has no such result"))?;
        let many = count_of(node, result, port);
        let from = match chosen.item {
            Some(item) => vec![Chosen { node: node.id, generation: result.id, port: Some(port.to_owned()), item: Some(item) }],
            None => values_of(node, result, port),
        };
        if from.is_empty() {
            return Err(invalid("a chosen result holds nothing to go on with"));
        }
        let label = match c.kinds.get(&node.kind) {
            Ok(kind) if node.title.trim().is_empty() => &kind.descriptor().label,
            Err(_) if node.title.trim().is_empty() => &node.kind,
            _ => &node.title,
        };
        let label = format!("{} · {}/{}", short_label(label), index.saturating_add(1), node.history.len());
        for from in from {
            if found.len() >= MAX_ITEMS {
                return Err(refused(format!("at most {MAX_ITEMS} results go on at once; choose fewer")));
            }
            let (value, modality) = result_value(c, p.canvas, node.id, result.id, Some(port), from.item)?;
            if !seen.insert((node.id, result.id, port, from.item)) {
                return Err(invalid("the same result is chosen twice"));
            }
            source_kind(modality)?;
            if let Value::Media(asset) = value {
                // A card that was changed to make something else keeps what it made before.
                if let Some(holds) = kind_of(&asset.mime).filter(|holds| *holds != modality) {
                    let (holds, gives) = (noun(holds), noun(modality));
                    return Err(refused(format!("“{label}” holds {holds}, but its card gives {gives} now; leave that result out")));
                }
                if !c.assets.contains(&asset.hash) {
                    return Err(not_found(&format!(
                        "the file of “{label}” is missing from this project, or still on its way in a shared one; leave that result out, or try again later"
                    )));
                }
            }
            let title = match (from.item, many) {
                (Some(item), Some(count)) if count > 1 => format!("{label} · {}", item.saturating_add(1)),
                _ => label.clone(),
            };
            found.push(Piece { from, value, modality, title });
        }
    }
    if let Some(first) = found.first()
        && let Some(other) = found.iter().find(|piece| piece.modality != first.modality)
    {
        let (a, b) = (noun(first.modality), noun(other.modality));
        return Err(refused(format!("a Batch holds one kind of thing, and these are {a} and {b}; choose results of one kind")));
    }
    Ok(found)
}

/// What several values of `modality` are called.
fn noun(modality: Modality) -> &'static str {
    match modality {
        Modality::Text => "texts",
        Modality::Image => "pictures",
        Modality::Video => "videos",
        Modality::Audio => "sounds",
        Modality::Mesh => "3D models",
        Modality::Document => "documents",
        Modality::Style => "styles",
    }
}

/// How `node` takes several values wired into `port`.
fn takes(kinds: &Registry, node: &Node, port: &str) -> Takes {
    let list = node.inputs.iter().any(|input| input.name == port && input.port_type.many);
    let each = !list
        || kinds
            .get(&node.kind)
            .and_then(|kind| kind.instance_contract(node))
            .is_ok_and(|contract| contract.inputs.iter().any(|input| input.port == port && input.fans_out));
    if each { Takes::Each } else { Takes::Together }
}

/// The cards the values wired into `inputs` reach, looking through routers and other batches,
/// which only pass them on.
fn reached(kinds: &Registry, canvas: &Canvas, inputs: &[Endpoint]) -> BTreeMap<(NodeId, String), Takes> {
    let mut found = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut open: Vec<Endpoint> = inputs.to_vec();
    let mut onward: BTreeMap<NodeId, Vec<&Endpoint>> = BTreeMap::new();
    for edge in canvas.edges().values() {
        onward.entry(edge.from.node).or_default().push(&edge.to);
    }
    while let Some(to) = open.pop() {
        let Some(node) = canvas.nodes().get(&to.node) else { continue };
        if node.kind == router::ID || node.kind == batch::ID {
            if seen.insert(node.id) {
                open.extend(onward.get(&node.id).into_iter().flatten().map(|to| (*to).clone()));
            }
        } else {
            let how = takes(kinds, node, &to.port);
            found.insert((to.node, to.port), how);
        }
    }
    found
}

/// Everything the request changes, and what it answers.
fn plan(c: &Context<'_>, value: &Json) -> Result<(Vec<Change>, Json), Error> {
    let p: ContinueParams = params(value)?;
    if p.results.is_empty() {
        return Err(invalid("choose at least one result to go on with"));
    }
    if p.results.len() > MAX_ITEMS {
        return Err(refused(format!("at most {MAX_ITEMS} results go on at once; choose fewer")));
    }
    let step = p.step.unwrap_or(DEFAULT_STEP);
    if !(step.is_finite() && step > 0.0 && step <= MAX_STEP) {
        return Err(invalid("step must be more than 0 and at most 10000"));
    }
    if !(within(p.at.x) && within(p.at.y)) {
        return Err(invalid("position is outside the canvas"));
    }
    let canvas = c.document.canvases().get(&p.canvas).ok_or_else(|| not_found("canvas does not exist"))?;
    match canvas.kind() {
        CanvasKind::Canvas => {}
        CanvasKind::Sheet => return Err(invalid("a sheet's rows feed no cards; send the results to a canvas first")),
        CanvasKind::Technique => return Err(invalid("a published technique can't change; continue on a canvas")),
    }
    let pieces = pieces(c, canvas, &p)?;
    let modality = pieces.first().map(|piece| piece.modality).ok_or_else(|| invalid("choose at least one result to go on with"))?;
    let one = pieces.len() == 1;

    let mut taken: BTreeSet<NodeId> = c.document.canvases().values().flat_map(|canvas| canvas.nodes().keys().copied()).collect();
    let mut fresh = |id: NodeId| {
        if taken.insert(id) { Ok(id) } else { Err(Error::new(ErrorKind::Conflict, "a new card id is already taken; choose a fresh id")) }
    };
    let columns = columns(pieces.len());
    let down = crate::card_layout_cmds::source_step(canvas, step);
    let place = |column: usize, row: usize| {
        let pos = Position { x: p.at.x + step * column as f32, y: p.at.y + down * row as f32 };
        if within(pos.x) && within(pos.y) { Ok(pos) } else { Err(invalid("the cards would go outside the canvas")) }
    };

    let mut changes = Vec::new();
    let mut sources = Vec::with_capacity(pieces.len());
    let mut joins = Vec::new();
    for (index, piece) in pieces.iter().enumerate() {
        let id = fresh(if one { p.id } else { NodeId::from_bytes(derive(p.id, "source", index)) })?;
        let (kind, parameter) = source_kind(piece.modality)?;
        let supplied: ParamValues = [(parameter.to_owned(), piece.value.clone())].into_iter().collect();
        let record = serde_json::to_string(&piece.from).map_err(|_| Error::new(ErrorKind::Internal, "where a result came from couldn't be recorded"))?;
        let config = [(ORIGIN_CONFIG.to_owned(), Value::Text(record))].into_iter().collect();
        let mut node = c.kinds.get(kind)?.instantiate_instance(id, config, &supplied)?;
        node.pos = place(index % columns, index / columns)?;
        node.title = piece.title.clone();
        let port = node.outputs.first().map(|port| port.name.clone()).ok_or_else(|| Error::new(ErrorKind::Internal, "a source card has no output"))?;
        changes.push(Change::AddNode { canvas: p.canvas, node });
        sources.push(json!({"id": id, "kind": kind, "from": piece.from}));
        joins.push(Endpoint { node: id, port });
    }
    let mut wires = 0usize;
    let mut connect = |from: Endpoint, to: Endpoint, order: u32| {
        let id = EdgeId::from_bytes(derive(p.id, "wire", wires));
        wires = wires.saturating_add(1);
        Change::Connect { canvas: p.canvas, edge: Edge { id, from, to, order } }
    };
    let giver = if one {
        joins.pop().ok_or_else(|| Error::new(ErrorKind::Internal, "no source card was made"))?
    } else {
        let mut node = c.kinds.get(batch::ID)?.instantiate_instance(fresh(p.id)?, batch::config(modality), &ParamValues::new())?;
        node.pos = place(columns, 0)?;
        node.title = format!("{} chosen {}", pieces.len(), noun(modality));
        let name = |ports: &[nodecraft_graph::Port]| ports.first().map(|port| port.name.clone());
        let (Some(input), Some(output)) = (name(&node.inputs), name(&node.outputs)) else {
            return Err(Error::new(ErrorKind::Internal, "a Batch has no input or output"));
        };
        changes.push(Change::AddNode { canvas: p.canvas, node });
        for (order, from) in joins.into_iter().enumerate() {
            changes.push(connect(from, Endpoint { node: p.id, port: input.clone() }, u32::try_from(order).unwrap_or(u32::MAX)));
        }
        Endpoint { node: p.id, port: output }
    };

    // The wires that carried the results in use, by the input they end in.
    let cards: BTreeSet<NodeId> = pieces.iter().map(|piece| piece.from.node).collect();
    let outputs: BTreeSet<(NodeId, &str)> = pieces.iter().filter_map(|piece| Some((piece.from.node, piece.from.port.as_deref()?))).collect();
    let mut kept = Vec::new();
    let mut replaced = Vec::new();
    let mut inputs: BTreeMap<(NodeId, &str), u32> = BTreeMap::new();
    for edge in canvas.edges().values().filter(|edge| outputs.contains(&(edge.from.node, edge.from.port.as_str()))) {
        if cards.contains(&edge.to.node) {
            kept.push(json!({"node": edge.to.node, "port": edge.to.port, "reason": "it is one of the cards you go on from"}));
            continue;
        }
        replaced.push(edge.id);
        inputs.entry((edge.to.node, edge.to.port.as_str())).and_modify(|order| *order = edge.order.min(*order)).or_insert(edge.order);
    }
    let targets: Vec<Endpoint> = inputs.keys().map(|(node, port)| Endpoint { node: *node, port: (*port).to_owned() }).collect();
    let feeds = reached(c.kinds, canvas, &targets);
    // A card fed by another output too goes on taking that from the result in use.
    let rest = canvas.edges().values().filter(|edge| cards.contains(&edge.from.node) && !outputs.contains(&(edge.from.node, edge.from.port.as_str())));
    for edge in rest.filter(|edge| feeds.keys().any(|(node, _)| *node == edge.to.node)) {
        kept.push(json!({"node": edge.to.node, "port": edge.to.port, "reason": "another output of the card feeds it, from the result in use"}));
    }
    // A prompt that names the card (`@mention`) takes one text, so it has no wire to take over.
    if modality == Modality::Text {
        for node in canvas.nodes().values() {
            let named = node_mentions::of(canvas, node, &BTreeSet::new());
            if named.iter().any(|mention| mention.resolved.is_ok_and(|port| outputs.contains(&(mention.id, port)))) {
                kept.push(json!({"node": node.id, "port": nodecraft_nodes::generation::PROMPT, "reason": "its prompt names the card, which gives it the result in use"}));
            }
        }
    }
    changes.extend(replaced.iter().map(|id| Change::Disconnect { canvas: p.canvas, id: *id }));
    for (to, order) in targets.iter().zip(inputs.values()) {
        changes.push(connect(giver.clone(), to.clone(), *order));
    }
    let feeds: Vec<Json> = feeds.into_iter().map(|((node, port), takes)| json!({"node": node, "port": port, "takes": takes})).collect();
    let answer = json!({
        "batch": (!one).then_some(p.id),
        "sources": sources,
        "wired": targets,
        "feeds": feeds,
        "replaced": replaced,
        "kept": kept,
    });
    Ok((changes, answer))
}

/// A new id for the `n`th card or wire made from `seed`.
fn derive(seed: NodeId, what: &str, n: usize) -> [u8; 16] {
    crate::technique_cmds::derive(seed, &format!("continue {what}"), n)
}

fn run(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let (changes, result) = plan(c, value)?;
    let changes = Changeset::new(changes);
    c.preview_changes(&changes)?;
    Ok(Effect::Edit { changes, result, gesture: None })
}

fn enabled(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    c.editable()?;
    run(c, value).map(|_| ())
}

fn schema() -> Json {
    let uuid = json!({"type": "string", "format": "uuid"});
    let coordinate = json!({"type": "number", "minimum": -MAX_COORDINATE, "maximum": MAX_COORDINATE});
    let chosen = json!({"type": "object", "additionalProperties": false, "required": ["node", "generation"],
        "properties": {"node": uuid, "generation": uuid, "port": {"type": "string", "maxLength": 256}, "item": {"type": "integer", "minimum": 0}}});
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "results", "id", "at"],
        "properties": {
            "canvas": uuid,
            "results": {"type": "array", "minItems": 1, "maxItems": MAX_ITEMS, "items": chosen},
            "id": uuid,
            "at": {"type": "object", "required": ["x", "y"], "additionalProperties": false, "properties": {"x": coordinate, "y": coordinate}},
            "step": {"type": "number", "exclusiveMinimum": 0, "maximum": MAX_STEP}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "history.continue",
        label: "Continue with results",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{canvas, results: [{node, generation, port?: output (the one that feeds other cards, else the first), item?: list index as history.extract (every item when absent)}] (1-32 values of one kind), id: new NodeId, at: {x, y}, step?: grid spacing (320)} -> {batch: id | null, sources: [{id, kind, from}], wired: [{node, port}], feeds: [{node, port, takes: \"each\" | \"together\"}], replaced: [EdgeId], kept: [{node, port, reason}]}; goes on with several results at once: each becomes a source card, a Batch (`id`) collects them in the order given, and the Batch takes over the wires that left those outputs, so the cards behind run once per result. The old wires are removed (`replaced`), the results' own cards stay as they are, and nothing runs: price it with run.quote {canvas, mode: \"selected\", nodes: the `feeds` nodes} first. `feeds` looks through routers and batches; a card that `takes` them \"together\" gets all of them in one job. `kept` lists wires left alone and why. One value needs no Batch: its source card (`id`) is wired in directly. Cards that feed nothing yet give the cards and the Batch without wires. One undo step; refused whole if a result is gone, its file is missing or the kinds differ.",
        enabled,
        run,
    }]
}
