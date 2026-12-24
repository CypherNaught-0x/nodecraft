//! `history.continue` (#1248): go on with several results at once. The chosen results become source
//! cards collected by a Batch, and the Batch takes over the wires that carried the result in use,
//! so the cards behind it run once per chosen result.
//!
//! - **One undo step.** Cards, Batch and wires are one changeset; undo brings the old wires back.
//! - **The old wires are replaced, never kept beside the new ones**, so no job runs twice over. The
//!   card the results came from, its results and the one in use stay as they are.
//! - **Nothing runs.** The answer names the cards that take the results, so their price can be
//!   asked for (`run.quote`) before anything is bought.
//! - **Edits stay.** Clips and layers cut from the result in use go on with a chosen one ([`edits`]).
//! - **All or nothing.** A result that is gone, whose file is missing or that is of another kind
//!   refuses the whole request.
use crate::commands::{CommandSpec, Context, Effect, Phase, invalid, params};
use crate::history_cmds::{list_items, result_value, source_kind, uuid};
use crate::library_attach_cmds::{MAX_ITEMS, columns};
use crate::library_browse_cmds::{kind_of, short_label};
/// One result to go on with, or one value of it. Without an output it is the one that feeds other cards, else
/// the first; without a place in a list output, all of the list.
pub use crate::results_export::ResultSelector as Chosen;
use crate::source_grid::{Card, Grid, result_value_schema, schema as grid_schema};
use nodecraft_exec::node_mentions;
use nodecraft_graph::{Canvas, CanvasKind, Change, Changeset, Edge, Endpoint, Generation, Node, Position};
use nodecraft_nodes::{Registry, batch, router};
use nodecraft_types::{AssetRef, CanvasId, ColorProfile, ColorSpace, EdgeId, Error, ErrorKind, Modality, NodeId, ParamValues, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

mod edits;

/// The node config key recording which result a card made this way holds: JSON text.
pub const ORIGIN_CONFIG: &str = "nodecraft.from_result";

/// What a card made this way recorded of the result it holds.
pub fn origin(node: &Node) -> Option<Chosen> {
    match node.config.get(ORIGIN_CONFIG) {
        Some(Value::Text(text)) => params(&serde_json::from_str(text).ok()?).ok(),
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

fn refused(message: String) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn internal(message: &str) -> Error {
    Error::new(ErrorKind::Internal, message)
}

fn not_found(message: &str) -> Error {
    Error::new(ErrorKind::NotFound, message)
}

/// The output a result is read from where none is named: the one that feeds other cards, else the first.
pub fn output_of<'a>(canvas: &Canvas, node: &'a Node) -> Option<&'a str> {
    let feeds = |port: &str| canvas.edges().values().any(|edge| edge.from.node == node.id && edge.from.port == port);
    node.outputs.iter().find(|port| feeds(&port.name)).or_else(|| node.outputs.first()).map(|port| port.name.as_str())
}

/// What `chosen` names of its card `node`, on the output it says.
pub fn value_of<'a>(node: &'a Node, chosen: &Chosen) -> Option<&'a Value> {
    let result = node.history.iter().find(|result| result.id == chosen.generation)?;
    match (output(node, result, chosen.port.as_deref()?)?, chosen.item) {
        (Value::List(items), Some(item)) => list_items(items, !result.items.is_empty()).nth(item),
        (value, None) => Some(value),
        _ => None,
    }
}

/// What `result` holds on output `port`.
fn output<'a>(node: &Node, result: &'a Generation, port: &str) -> Option<&'a Value> {
    result.outputs.get(node.outputs.iter().position(|output| output.name == port)?)
}

/// Whether the card `holder` still holds `value`, however its file is described there.
pub fn holds(holder: &Node, value: &Value) -> bool {
    holder.params.values().any(|held| match (held, value) {
        (Value::Media(held), Value::Media(file)) => held.hash == file.hash,
        _ => held == value,
    })
}

/// How many values a list holds on output `port` of `result`; `None` where it isn't a list. Counts no
/// further than one more than can go on.
fn count_of(node: &Node, result: &Generation, port: &str) -> Option<usize> {
    match output(node, result, port) {
        Some(Value::List(items)) => Some(list_items(items, !result.items.is_empty()).take(MAX_ITEMS + 1).count()),
        _ => None,
    }
}

/// Every value of `result` on output `port`, each on its own; no more than one past what can go on.
pub fn values_of(node: &Node, result: &Generation, port: &str) -> Vec<Chosen> {
    let one = |item| Chosen { node: node.id, generation: result.id, port: Some(port.to_owned()), item };
    count_of(node, result, port).map_or_else(|| vec![one(None)], |count| (0..count).map(|item| one(Some(item))).collect())
}

/// The values item `item` of a batch made, on output `port` of `result`, wherever they are in it; no
/// more than one past what can go on.
pub fn values_of_item(node: &Node, result: &Generation, port: &str, item: usize) -> Vec<Chosen> {
    let Some(Value::List(items)) = output(node, result, port).filter(|_| !result.items.is_empty()) else { return Vec::new() };
    let mut start = 0usize;
    for (at, value) in items.iter().enumerate() {
        let count = if let Value::List(values) = value { values.len() } else { 1 };
        if at == item {
            let one = |place| Chosen { node: node.id, generation: result.id, port: Some(port.to_owned()), item: Some(start.saturating_add(place)) };
            return (0..count.min(MAX_ITEMS + 1)).map(one).collect();
        }
        start = start.saturating_add(count);
    }
    Vec::new()
}

/// `value` as a source card holds it. A picture a model made says nothing about its size or its colour space,
/// while a card made of a file says what the file's header proves (#393). So does this one: what is offered for
/// a large photo, or for an embedded colour profile, goes by it. How its colours are read stays as it was.
fn described(c: &Context<'_>, value: &Value) -> Option<Value> {
    let Value::Media(asset) = value else { return None };
    if !asset.mime.essence().starts_with("image/") || asset.meta.width.is_some() {
        return None;
    }
    let read;
    let bytes = match c.assets.get(&asset.hash) {
        Some(bytes) => bytes,
        // Only on disk: read once, for the change itself.
        None if c.phase == Phase::Dispatch => {
            read = c.assets.preview_read(asset).ok()?.read_verified(&Default::default(), &Default::default()).ok()?;
            &read
        }
        None => return None,
    };
    let mut meta = nodecraft_format::image_header_meta(&nodecraft_media::probe_image(bytes, &Default::default()).ok()?);
    // A profile nobody can use isn't offered; one that wasn't used so far is.
    let unusable = meta.color_space == Some(ColorSpace::IccProfile) && nodecraft_format::image_color_profile(bytes).is_none();
    meta.color_profile = asset.meta.color_profile.or(unusable.then_some(ColorProfile::Unsupported));
    Some(Value::Media(AssetRef { meta, ..asset.clone() }))
}

/// Every value the request names, in its order.
fn pieces<'a>(c: &'a Context<'_>, canvas: &Canvas, p: &ContinueParams) -> Result<Vec<Piece<'a>>, Error> {
    let mut found: Vec<Piece<'a>> = Vec::new();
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
            if found.iter().any(|piece| piece.from == from) {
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

/// How `node` takes several values wired into `port`: one run for each, or all in one.
fn takes(kinds: &Registry, node: &Node, port: &str) -> &'static str {
    let list = node.inputs.iter().any(|input| input.name == port && input.port_type.many);
    let each = !list
        || kinds
            .get(&node.kind)
            .and_then(|kind| kind.instance_contract(node))
            .is_ok_and(|contract| contract.inputs.iter().any(|input| input.port == port && input.fans_out));
    if each { "each" } else { "together" }
}

/// The inputs of other cards that what is wired into `open` reaches, looking through routers and other
/// batches, which only pass it on; and those routers and batches.
pub(crate) fn reached<'a>(canvas: &'a Canvas, mut open: Vec<(NodeId, &'a str)>) -> (BTreeSet<(NodeId, &'a str)>, BTreeSet<NodeId>) {
    let mut found = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut onward: BTreeMap<NodeId, Vec<(NodeId, &str)>> = BTreeMap::new();
    for edge in canvas.edges().values() {
        onward.entry(edge.from.node).or_default().push((edge.to.node, &edge.to.port));
    }
    while let Some((id, port)) = open.pop() {
        let Some(node) = canvas.nodes().get(&id) else { continue };
        if node.kind != router::ID && node.kind != batch::ID {
            found.insert((id, port));
        } else if seen.insert(id) {
            open.extend(onward.get(&id).into_iter().flatten().copied());
        }
    }
    (found, seen)
}

/// An input, and one more word about it.
fn about(node: NodeId, port: &str, what: &str, word: &str) -> Json {
    json!({"node": node, "port": port, what: word})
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
    let mut grid = Grid::new(c, p.canvas, p.results.len(), p.at, p.step)?;
    let canvas = grid.canvas;
    match canvas.kind() {
        CanvasKind::Canvas => {}
        CanvasKind::Sheet => return Err(invalid("a sheet's rows feed no cards; send the results to a canvas first")),
        CanvasKind::Technique => return Err(invalid("a published technique can't change; continue on a canvas")),
    }
    let pieces = pieces(c, canvas, &p)?;
    let modality = pieces.first().map(|piece| piece.modality).ok_or_else(|| invalid("choose at least one result to go on with"))?;
    let one = pieces.len() == 1;
    grid.columns = columns(pieces.len());

    let fresh = |id: NodeId| {
        let taken = c.document.canvases().values().any(|canvas| canvas.nodes().contains_key(&id));
        if taken { Err(Error::new(ErrorKind::Conflict, "a new card id is already taken; choose a fresh id")) } else { Ok(id) }
    };

    let mut changes = Vec::new();
    let mut sources = Vec::with_capacity(pieces.len());
    let mut joins = Vec::new();
    for (index, piece) in pieces.iter().enumerate() {
        let id = fresh(if one { p.id } else { NodeId::from_bytes(derive(p.id, "source", index)) })?;
        let record = json!(piece.from);
        let config = BTreeMap::from([(ORIGIN_CONFIG.to_owned(), Value::Text(record.to_string()))]);
        let described = described(c, piece.value);
        let node = grid.card(index, Card { id, modality, value: described.as_ref().unwrap_or(piece.value), config, title: piece.title.clone() })?;
        let port = node.outputs.first().map(|port| port.name.clone()).ok_or_else(|| internal("a source card has no output"))?;
        sources.push(json!({"id": id, "kind": node.kind, "from": record}));
        changes.push(Change::AddNode { canvas: p.canvas, node });
        joins.push(Endpoint { node: id, port });
    }
    let mut wires = 0usize;
    let mut connect = |from: Endpoint, to: Endpoint, order: u32| {
        let id = EdgeId::from_bytes(derive(p.id, "wire", wires));
        wires = wires.saturating_add(1);
        Change::Connect { canvas: p.canvas, edge: Edge { id, from, to, order } }
    };
    let giver = if one {
        joins.pop().ok_or_else(|| internal("no source card was made"))?
    } else {
        let mut node = c.kinds.get(batch::ID)?.instantiate_instance(fresh(p.id)?, batch::config(modality), &ParamValues::new())?;
        node.pos = grid.position(grid.columns, 0)?;
        node.title = format!("{} chosen {}", pieces.len(), noun(modality));
        let name = |ports: &[nodecraft_graph::Port]| ports.first().map(|port| port.name.clone());
        let (Some(input), Some(output)) = (name(&node.inputs), name(&node.outputs)) else {
            return Err(internal("a Batch has no input or output"));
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
            kept.push(about(edge.to.node, &edge.to.port, "reason", "it is one of the cards you go on from"));
            continue;
        }
        replaced.push(edge.id);
        inputs.entry((edge.to.node, edge.to.port.as_str())).and_modify(|order| *order = edge.order.min(*order)).or_insert(edge.order);
    }
    let (feeds, passed) = reached(canvas, inputs.keys().copied().collect());
    // A card fed by another output too goes on taking that from the result in use.
    let rest = canvas.edges().values().filter(|edge| cards.contains(&edge.from.node) && !outputs.contains(&(edge.from.node, edge.from.port.as_str())));
    for edge in rest.filter(|edge| feeds.iter().any(|(node, _)| *node == edge.to.node)) {
        kept.push(about(edge.to.node, &edge.to.port, "reason", "another output of the card feeds it, from the result in use"));
    }
    // A prompt that names the card (`@mention`) takes one text, so it has no wire to take over.
    if modality == Modality::Text {
        for node in canvas.nodes().values() {
            let named = node_mentions::of(canvas, node, &BTreeSet::new());
            if named.iter().any(|mention| mention.resolved.is_ok_and(|port| outputs.contains(&(mention.id, port)))) {
                kept.push(about(node.id, nodecraft_nodes::generation::PROMPT, "reason", "its prompt names the card, which gives it the result in use"));
            }
        }
    }
    changes.extend(replaced.iter().map(|id| Change::Disconnect { canvas: p.canvas, id: *id }));
    let mut wired = Vec::new();
    for ((node, port), order) in inputs {
        let to = Endpoint { node, port: port.to_owned() };
        wired.push(json!(to));
        changes.push(connect(giver.clone(), to, order));
    }
    let edits = edits::carry(c, canvas, (&feeds, &passed), &pieces, &mut changes)?;
    let feeds: Vec<Json> = feeds.into_iter().filter_map(|(id, port)| Some(about(id, port, "takes", takes(c.kinds, canvas.nodes().get(&id)?, port)))).collect();
    let answer =
        json!({"batch": (!one).then_some(p.id), "sources": sources, "wired": wired, "feeds": feeds, "replaced": replaced, "kept": kept, "edits": edits});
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
    grid_schema("results", result_value_schema(&["node", "generation"]), "id", uuid())
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "history.continue",
        label: "Continue with results",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{canvas, results: [{node, generation, port?: output (the one that feeds other cards, else the first), item?: list index as history.extract (every item when absent)}] (1-32 values of one kind), id: new NodeId, at: {x, y}, step?: grid spacing (320)} -> {batch: id | null, sources: [{id, kind, from}], wired: [{node, port}], feeds: [{node, port, takes: \"each\" | \"together\"}], replaced: [EdgeId], kept: [{node, port, reason}], edits: [{node, port, edits: \"moved\" | \"left\" | \"unfollowed\"}]}; goes on with several results at once: each becomes a source card, a Batch (`id`) collects them in the order given and takes over the wires that left those outputs (`replaced`), so the cards behind run once per result. The results' own cards stay as they are, and nothing runs: price it with run.quote {canvas, mode: \"selected\", nodes: the `feeds` nodes} first. `feeds` looks through routers and batches; a card that `takes` them \"together\" gets all in one job. `kept`: wires left alone, and why. `edits`: Timeline and Layer Editor inputs whose clips or layers used the result in use; `moved`, they show a chosen one now, with their trims and place; `left`, some show nothing; `unfollowed`, they are behind a Batch that can't be read now (a card in it has no result), so they may show another file once it can: check them with timeline.list or layers.list. One value needs no Batch: its source card (`id`) is wired in directly. Cards that feed nothing yet give the cards and the Batch without wires. One undo step; refused whole if a result is gone, its file is missing or the kinds differ.",
        enabled,
        run,
    }]
}
