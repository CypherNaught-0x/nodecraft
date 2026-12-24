//! Putting a Convert for editing card after a video that can't be edited as it is. One undo step; the
//! original stays on its card, and the wire from it says what the converted video was made from.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use nodecraft_graph::{Canvas, Change, Changeset, Edge, Endpoint, Position};
use nodecraft_nodes::video_convert::ID as CONVERT;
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
    /// The new card and its connection from the video, supplied so replay stays deterministic.
    convert: NodeId,
    edge: EdgeId,
    pos: Position,
}

/// Whether the video of card `id` already goes into a Convert for editing card.
pub fn converted(canvas: &Canvas, id: NodeId) -> bool {
    let converts = |edge: &Edge| edge.from.node == id && canvas.nodes().get(&edge.to.node).is_some_and(|node| node.kind == CONVERT);
    canvas.edges().values().any(converts)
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
    let mut card = c.kinds.get(CONVERT)?.instantiate_instance(p.convert, BTreeMap::new(), &ParamValues::new())?;
    card.pos = p.pos;
    let wire = Edge { id: p.edge, from: from.clone(), to: Endpoint { node: p.convert, port: "video".into() }, order: 0 };
    let mut changes = vec![Change::AddNode { canvas: p.canvas, node: card }, Change::Connect { canvas: p.canvas, edge: wire }];
    let mut moved = 0usize;
    // What edits the video gets the converted one, through the same connection. What sends it
    // somewhere or writes it out keeps the original.
    let edits = |edge: &&Edge| canvas.nodes().get(&edge.to.node).is_some_and(|to| to.kind != CONVERT && crate::live_actions::renders_video(&to.kind));
    for edge in canvas.edges().values().filter(|edge| edge.from == from).filter(edits) {
        changes.push(Change::Disconnect { canvas: p.canvas, id: edge.id });
        let converted = Endpoint { node: p.convert, port: "out".into() };
        changes.push(Change::Connect { canvas: p.canvas, edge: Edge { from: converted, ..edge.clone() } });
        moved = moved.saturating_add(1);
    }
    let changes = Changeset::new(changes);
    c.preview_changes(&changes)?;
    Ok(Effect::Edit { changes, result: json!({"id": p.convert, "moved": moved}), gesture: None })
}

fn enabled(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    convert(c, value).map(|_| ())
}

fn schema() -> Json {
    let uuid = json!({"type": "string", "format": "uuid"});
    let coordinate = json!({"type": "number", "minimum": -MAX_COORDINATE, "maximum": MAX_COORDINATE});
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "id", "convert", "edge", "pos"],
        "properties": {"canvas": uuid, "id": uuid, "convert": uuid, "edge": uuid,
            "pos": {"type": "object", "required": ["x", "y"], "additionalProperties": false, "properties": {"x": coordinate, "y": coordinate}}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "video.convert",
        label: "Convert for editing",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{canvas, id, convert, edge, pos} -> {id, moved}; for a card `id` whose video can't be edited as it is (HEVC, AV1, ProRes, 10-bit, HDR, interlaced): adds a Convert for editing card (id `convert`, at `pos`) connected to it by the new edge `edge`, and moves the video's connections to the cards that edit it (`moved` of them) onto the converted video. Connections that send the original to a model or write it out stay. Nothing runs yet: running the new card or one after it converts the video with your own ffmpeg, which costs nothing. One undo step.",
        enabled,
        run: convert,
    }]
}

#[cfg(test)]
mod tests;
