//! The fonts a Timeline card holds for its captions, kept as a Layer Editor's are (#548): a
//! caption naming one draws with it, and one naming a font the card doesn't hold draws with the
//! bundled Lato. Each change is one undo step; `timeline.list` lists them.
use crate::commands::{CommandSpec, Context, Effect, params};
use crate::layer_cmds::fonts as shared;
use crate::timeline_cmds::{always, editor, object, props};
use nodecraft_types::{AssetRef, CanvasId, Error, NodeId};
use serde::Deserialize;
use serde_json::{Value as Json, json};

pub use shared::{held, listed};

/// Imports a font file and adds it to the Timeline card `id`, returning the name captions use
/// for it. A file that isn't a font, or is named Lato, is refused before anything is stored.
pub fn import(session: &mut crate::Session, canvas: CanvasId, id: NodeId, bytes: &[u8]) -> Result<String, Error> {
    shared::import_into(session, canvas, id, bytes, "timeline.font_add", None)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddParams {
    canvas: CanvasId,
    id: NodeId,
    font: AssetRef,
}

fn add(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: AddParams = params(value)?;
    shared::add_to(c, p.canvas, editor(c, p.canvas, p.id)?, &p.font, "a Timeline card")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveParams {
    canvas: CanvasId,
    id: NodeId,
    name: String,
}

fn remove(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: RemoveParams = params(value)?;
    shared::remove_from(p.canvas, editor(c, p.canvas, p.id)?, &p.name)
}

fn add_schema() -> Json {
    object(&["font"], props(json!({"font": shared::font_schema()})))
}

fn remove_schema() -> Json {
    object(&["name"], props(json!({"name": {"type": "string", "minLength": 1, "maxLength": nodecraft_actions::layers::MAX_NAME_BYTES}})))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "timeline.font_add",
            label: "Add caption font",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: add_schema,
            params_doc: "{canvas, id: Timeline NodeId, font: imported asset} -> {changed, name}; adds a TrueType (.ttf) or OpenType (.otf) font to a Timeline card for its captions, as one undo step. Its name is the family it declares (with its style when that isn't Regular), which a caption's font field names; a font of the same name is replaced. At most 16 fonts, 16 MiB each; collections (.ttc) and bitmap-only fonts are refused.",
            enabled: always,
            run: add,
        },
        CommandSpec {
            id: "timeline.font_remove",
            label: "Remove caption font",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: remove_schema,
            params_doc: "{canvas, id, name} -> {changed}; removes the font of that name from a Timeline card, as one undo step. Captions naming it draw with Lato until a font of that name is added again.",
            enabled: always,
            run: remove,
        },
    ]
}

#[cfg(test)]
mod tests;
