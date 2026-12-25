//! Putting a Convert for editing card after a video that can't be edited as it is. One undo step; the
//! original stays on its card, and the wire from it says what the converted video was made from.
use crate::command_schemas::{id, object, position};
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use nodecraft_exec::routing::onward;
use nodecraft_graph::{Canvas, Change, Changeset, Edge, Endpoint, Position};
use nodecraft_nodes::video_convert::ID as CONVERT;
use nodecraft_nodes::{Registry, bypass};
use nodecraft_types::{CanvasId, EdgeId, Error, ErrorKind, Modality, NodeId, ParamValues};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// The canvas extent positions may use (as `node.move`).
const MAX_COORDINATE: f32 = 10_000_000.0;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConvertParams {
    canvas: CanvasId,
    /// The card with the video.
    id: NodeId,
    /// The new card and its connection from the video, supplied so replay stays deterministic. A
    /// video that already goes into such a card needs neither.
    convert: NodeId,
    edge: EdgeId,
    pos: Position,
}

/// The Convert for editing card the video of card `id` already goes into: the first of them.
pub fn conversion(canvas: &Canvas, id: NodeId) -> Option<NodeId> {
    first_conversion(canvas, |from| from.node == id)
}
fn first_conversion(canvas: &Canvas, of: impl Fn(&Endpoint) -> bool) -> Option<NodeId> {
    let converts = |edge: &&Edge| of(&edge.from) && canvas.nodes().get(&edge.to.node).is_some_and(|node| node.kind == CONVERT);
    canvas.edges().values().filter(converts).map(|edge| edge.to.node).min()
}

/// Whether converting the video of card `id` once more changes nothing: it has its Convert for editing card,
/// and every connection that is left sends the original on, also to a card that edits it.
pub fn keeps_original(canvas: &Canvas, kinds: &Registry, id: NodeId) -> bool {
    conversion(canvas, id).is_some() && !canvas.edges().values().any(|edge| edge.from.node == id && gets_converted(canvas, kinds, edge))
}

/// Whether `edge`, which carries a video, is to carry the converted one. What edits the video gets that. What sends it
/// somewhere or writes it out keeps the original. Batches and routers only pass it on: they get the converted one
/// where all that is behind them edits it. A bypassed card passes it on too, but only for now: it counts itself as
/// well, so that a model gets the original once it is switched on again.
fn gets_converted(canvas: &Canvas, kinds: &Registry, edge: &Edge) -> bool {
    let into = onward(canvas, kinds, vec![(edge.to.node, &edge.to.port)], true);
    let edits = |id| canvas.nodes().get(id).is_some_and(|to| to.kind != CONVERT && crate::live_actions::renders_video(&to.kind));
    let off = |id: &&NodeId| canvas.nodes().get(id).is_some_and(|node| bypass::is_on(canvas, kinds, node));
    let mut takers = into.inputs.iter().map(|(id, _)| id).chain(into.passed.iter().filter(off)).peekable();
    takers.peek().is_some() && takers.all(edits)
}

fn convert(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: ConvertParams = params(value)?;
    if !(p.pos.x.is_finite() && p.pos.y.is_finite() && p.pos.x.abs() <= MAX_COORDINATE && p.pos.y.abs() <= MAX_COORDINATE) {
        return Err(invalid("position is outside the canvas"));
    }
    let canvas = c.document.canvases().get(&p.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    let node = canvas.nodes().get(&p.id).ok_or_else(|| Error::new(ErrorKind::NotFound, "node does not exist"))?;
    if node.kind == CONVERT {
        return Err(invalid("this card's video is converted already"));
    }
    let port = node.outputs.iter().find(|port| port.port_type.modality == Modality::Video).ok_or_else(|| invalid("pick a card that holds a video"))?;
    let from = Endpoint { node: p.id, port: port.name.clone() };
    // A second conversion of the same video would only cost its time again.
    let existing = first_conversion(canvas, |of| *of == from);
    let converted = existing.unwrap_or(p.convert);
    let mut changes = Vec::new();
    if existing.is_none() {
        let mut card = c.kinds.get(CONVERT)?.instantiate_instance(p.convert, BTreeMap::new(), &ParamValues::new())?;
        card.pos = p.pos;
        let wire = Edge { id: p.edge, from: from.clone(), to: Endpoint { node: p.convert, port: "video".into() }, order: 0 };
        changes.extend([Change::AddNode { canvas: p.canvas, node: card }, Change::Connect { canvas: p.canvas, edge: wire }]);
    }
    let mut moved = 0usize;
    // Through the same connection.
    for edge in canvas.edges().values().filter(|edge| edge.from == from).filter(|edge| gets_converted(canvas, c.kinds, edge)) {
        changes.push(Change::Disconnect { canvas: p.canvas, id: edge.id });
        let from = Endpoint { node: converted, port: "out".into() };
        changes.push(Change::Connect { canvas: p.canvas, edge: Edge { from, ..edge.clone() } });
        moved = moved.saturating_add(1);
    }
    let result = json!({"id": converted, "moved": moved});
    if changes.is_empty() {
        return Ok(Effect::None { result });
    }
    let changes = Changeset::new(changes);
    c.preview_changes(&changes)?;
    Ok(Effect::Edit { changes, result, gesture: None })
}

fn enabled(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    convert(c, value).map(|_| ())
}

fn schema() -> Json {
    object(json!({"canvas": id(), "id": id(), "convert": id(), "edge": id(), "pos": position()}), &["canvas", "id", "convert", "edge", "pos"])
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "video.convert",
        label: "Convert for editing",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{canvas, id, convert, edge, pos} -> {id, moved}; for a card `id` whose video can't be edited as it is (HEVC, AV1, ProRes, 10-bit, HDR, interlaced): adds a Convert for editing card (id `convert`, at `pos`) connected to it by the new edge `edge`, and moves the video's connections to the cards that edit it (`moved` of them; also through a batch, router or bypassed card with only such cards behind it) onto the converted video. Connections that send the original to a model or write it out stay. A video that already goes into such a card gets no second one: its connections move to that card, whose id is returned. Nothing runs yet: running the new card or one after it converts the video with your own ffmpeg, which costs nothing. One undo step.",
        enabled,
        run: convert,
    }]
}

#[cfg(test)]
mod tests;
