//! Making media the canvas holds fit to work on: using the colour profile an image embeds, and
//! making a large photo smaller for a card that can't take it.
//! Each command is one undo step and leaves the original file as it is.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use nodecraft_actions::image::ImageLimits;
use nodecraft_graph::{Canvas, Change, Changeset, Edge, Endpoint, Node, Position};
use nodecraft_nodes::Registry;
use nodecraft_types::{AssetRef, CanvasId, ColorProfile, ColorSpace, EdgeId, Error, ErrorKind, NodeId, Number, ParamValues, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

const RESIZE: &str = "image.resize";
/// The canvas extent positions may use (as `node.move`).
const MAX_COORDINATE: f32 = 10_000_000.0;

/// The setting of a source card that holds its file.
const ASSET: &str = "asset";

fn source<'a>(c: &'a Context<'_>, canvas: CanvasId, id: NodeId) -> Result<(&'a Node, &'a AssetRef), Error> {
    let canvas = c.document.canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    let node = canvas.nodes().get(&id).ok_or_else(|| Error::new(ErrorKind::NotFound, "node does not exist"))?;
    match node.params.get(ASSET) {
        Some(Value::Media(asset)) if node.kind.starts_with("source.") => Ok((node, asset)),
        _ => Err(invalid("pick a card that holds a file")),
    }
}

/// Whether `node` holds an image that embeds a profile its colours aren't read with: one added
/// before NodeCraft applied them. Only the header facts are looked at, so a card can ask each frame.
pub fn profile_unused(node: &Node) -> bool {
    node.kind == "source.image"
        && matches!(node.params.get(ASSET), Some(Value::Media(asset))
            if asset.meta.color_space == Some(ColorSpace::IccProfile) && asset.meta.color_profile.is_none())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileParams {
    canvas: CanvasId,
    id: NodeId,
    /// Read the image's colours with its embedded profile; as sRGB when false.
    #[serde(default = "yes")]
    apply: bool,
}

fn yes() -> bool {
    true
}

fn embedded(c: &Context<'_>, asset: &AssetRef) -> Result<Option<ColorProfile>, Error> {
    if let Some(bytes) = c.assets.get(&asset.hash) {
        return Ok(nodecraft_format::image_color_profile(bytes));
    }
    let unreadable = |_| Error::new(ErrorKind::InvalidInput, "the image can't be read");
    let bytes = c.assets.preview_read(asset).map_err(unreadable)?.read_verified(&Default::default(), &Default::default()).map_err(unreadable)?;
    Ok(nodecraft_format::image_color_profile(&bytes))
}

fn use_profile(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: ProfileParams = params(value)?;
    let (node, asset) = source(c, p.canvas, p.id)?;
    if node.kind != "source.image" {
        return Err(invalid("only an image has a colour profile to use"));
    }
    let profile = if p.apply {
        let found = embedded(c, asset)?;
        Some(found.ok_or_else(|| Error::new(ErrorKind::Unsupported, "this image has no RGB colour profile NodeCraft can use"))?)
    } else {
        None
    };
    let result = json!({"profile": profile, "changed": asset.meta.color_profile != profile});
    if asset.meta.color_profile == profile {
        return Ok(Effect::None { result });
    }
    let mut asset = asset.clone();
    asset.meta.color_profile = profile;
    let change = Change::SetParam { canvas: p.canvas, id: p.id, name: ASSET.into(), value: Some(Value::Media(asset)) };
    Ok(Effect::Edit { changes: Changeset::new(vec![change]), result, gesture: None })
}

fn enabled_use_profile(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    if let Effect::Edit { changes, .. } = use_profile(c, value)? {
        c.preview_changes(&changes)?;
    }
    Ok(())
}

/// A connection that brings a card a photo larger than most tools take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LargePhoto {
    pub edge: EdgeId,
    /// The scale, in hundredths, that brings it to 16 megapixels.
    pub percent: u32,
}

/// The largest whole percentage that brings `width` by `height` within the ordinary limits.
fn reducing(width: u32, height: u32) -> Option<u32> {
    if !ImageLimits::is_large(width, height) {
        return None;
    }
    let side = |v: u32, percent: u32| (f64::from(v) * f64::from(percent) / 100.0).round() as u32;
    (2..100).rev().find(|percent| !ImageLimits::is_large(side(width, *percent), side(height, *percent)))
}

fn large(value: &Value) -> Option<u32> {
    match value {
        Value::Media(asset) if asset.mime.essence().starts_with("image/") => reducing(asset.meta.width?, asset.meta.height?),
        // One scale serves all of a list: that of its largest image.
        Value::List(items) => items.iter().filter_map(large).min(),
        _ => None,
    }
}

/// The first connection of card `id` whose photo is too large for most tools, by what its reference
/// says. Reads results that are there; nothing is run or decoded.
pub fn large_photo(canvas: &Canvas, kinds: &Registry, id: NodeId) -> Option<LargePhoto> {
    let mut edges: Vec<&Edge> = canvas.edges().values().filter(|edge| edge.to.node == id).collect();
    edges.sort_by(|a, b| (&a.to.port, a.order, a.id).cmp(&(&b.to.port, b.order, b.id)));
    edges.into_iter().find_map(|edge| {
        let sources = nodecraft_exec::routing::output_sources(canvas, kinds, &edge.from).ok()?;
        let values = sources.iter().filter_map(|source| nodecraft_exec::planner::value_without_running(kinds, source.node, &source.port.name));
        Some(LargePhoto { edge: edge.id, percent: values.filter_map(|value| large(&value)).min()? })
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReduceParams {
    canvas: CanvasId,
    /// The card that can't take the photo.
    id: NodeId,
    /// The new Resize card and its connection from the photo, supplied so replay stays deterministic.
    resize: NodeId,
    edge: EdgeId,
    pos: Position,
}

fn reduce(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: ReduceParams = params(value)?;
    if !(p.pos.x.is_finite() && p.pos.y.is_finite() && p.pos.x.abs() <= MAX_COORDINATE && p.pos.y.abs() <= MAX_COORDINATE) {
        return Err(invalid("position is outside the canvas"));
    }
    let canvas = c.document.canvases().get(&p.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    if !canvas.nodes().contains_key(&p.id) {
        return Err(Error::new(ErrorKind::NotFound, "node does not exist"));
    }
    let photo = large_photo(canvas, c.kinds, p.id)
        .ok_or_else(|| Error::new(ErrorKind::Unsupported, "no photo of more than 16 megapixels is connected to this card"))?;
    let wire = canvas.edges().get(&photo.edge).ok_or_else(|| Error::new(ErrorKind::NotFound, "the connection does not exist"))?;
    let factor = Number::new(f64::from(photo.percent) / 100.0)?;
    let supplied: ParamValues = [("factor".to_owned(), Value::Number(factor)), ("resampling".to_owned(), Value::Text("area".into()))].into();
    let mut resize = c.kinds.get(RESIZE)?.instantiate_instance(p.resize, BTreeMap::new(), &supplied)?;
    resize.pos = p.pos;
    let changes = Changeset::new(vec![
        Change::AddNode { canvas: p.canvas, node: resize },
        Change::Connect {
            canvas: p.canvas,
            edge: Edge { id: p.edge, from: wire.from.clone(), to: Endpoint { node: p.resize, port: "image".into() }, order: 0 },
        },
        Change::Disconnect { canvas: p.canvas, id: wire.id },
        // The same connection, now from the smaller photo.
        Change::Connect { canvas: p.canvas, edge: Edge { from: Endpoint { node: p.resize, port: "out".into() }, ..wire.clone() } },
    ]);
    c.preview_changes(&changes)?;
    Ok(Effect::Edit { changes, result: json!({"id": p.resize, "scale": factor}), gesture: None })
}

fn enabled_reduce(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    reduce(c, value).map(|_| ())
}

fn reduce_schema() -> Json {
    let uuid = json!({"type": "string", "format": "uuid"});
    let coordinate = json!({"type": "number", "minimum": -MAX_COORDINATE, "maximum": MAX_COORDINATE});
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "id", "resize", "edge", "pos"],
        "properties": {"canvas": uuid, "id": uuid, "resize": uuid, "edge": uuid,
            "pos": {"type": "object", "required": ["x", "y"], "additionalProperties": false, "properties": {"x": coordinate, "y": coordinate}}}})
}

fn use_profile_schema() -> Json {
    let uuid = json!({"type": "string", "format": "uuid"});
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "id"], "properties": {"canvas": uuid, "id": uuid, "apply": {"type": "boolean", "default": true}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "image.use_profile",
            label: "Use embedded color profile",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: use_profile_schema,
            params_doc: "{canvas, id, apply?: true} -> {profile, changed}; reads an image card's colours with the profile its file embeds (Display P3, Adobe RGB and other RGB profiles made of primaries and curves), converted to sRGB wherever the image is shown or worked on. Images added now already do; ones added by an older version keep their colours until this is used. `apply: false` reads them as sRGB again. The file isn't changed, and results made from the image become out of date. One undo step.",
            enabled: enabled_use_profile,
            run: use_profile,
        },
        CommandSpec {
            id: "image.reduce",
            label: "Reduce to 16 MP",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: reduce_schema,
            params_doc: "{canvas, id, resize, edge, pos} -> {id, scale}; for a card `id` that refuses a photo of more than 16 megapixels: adds a Resize card (id `resize`, at `pos`) between the photo and that card, scaled so the photo has at most 16 megapixels, connected by the new edge `edge`. Resize, Crop, Color grade, Filter, Tint, Key and Replace color take up to 50 megapixels themselves. Nothing runs, and the photo isn't changed. One undo step.",
            enabled: enabled_reduce,
            run: reduce,
        },
    ]
}

#[cfg(test)]
mod tests;
