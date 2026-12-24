//! Making media the canvas holds fit to work on: using the colour profile an image embeds.
//! Each command is one undo step and leaves the original file as it is.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use nodecraft_graph::{Change, Changeset, Node};
use nodecraft_types::{AssetRef, CanvasId, ColorProfile, ColorSpace, Error, ErrorKind, NodeId, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};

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

fn use_profile_schema() -> Json {
    let uuid = json!({"type": "string", "format": "uuid"});
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "id"], "properties": {"canvas": uuid, "id": uuid, "apply": {"type": "boolean", "default": true}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "image.use_profile",
        label: "Use embedded color profile",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: use_profile_schema,
        params_doc: "{canvas, id, apply?: true} -> {profile, changed}; reads an image card's colours with the profile its file embeds (Display P3, Adobe RGB and other RGB profiles made of primaries and curves), converted to sRGB wherever the image is shown or worked on. Images added now already do; ones added by an older version keep their colours until this is used. `apply: false` reads them as sRGB again. The file isn't changed, and results made from the image become out of date. One undo step.",
        enabled: enabled_use_profile,
        run: use_profile,
    }]
}

#[cfg(test)]
mod tests;
