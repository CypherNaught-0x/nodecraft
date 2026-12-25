//! `history.export` (#557): writes one media result's bytes to a file the caller names. The
//! command never opens a dialog; frontends ask where first, then dispatch it with the path.
use crate::commands::{CommandSpec, Context, Effect, params};
use nodecraft_types::{CanvasId, Error, ErrorKind, GenerationId, NodeId, Value};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportParams {
    canvas: CanvasId,
    id: NodeId,
    generation: GenerationId,
    /// The output port to export; the node's first output when omitted.
    #[serde(default)]
    port: Option<String>,
    /// Which item of a list output to export.
    #[serde(default)]
    item: Option<usize>,
    path: PathBuf,
    /// Replace a file already at `path`; without it the export refuses to.
    #[serde(default)]
    overwrite: bool,
    /// The UI opts in; headless callers retain the synchronous result by default.
    #[serde(default)]
    background: bool,
    /// Store how the image was made with it.
    #[serde(default)]
    recipe: bool,
}

fn export(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: ExportParams = params(value)?;
    crate::export::check(&p.path)?;
    let leaf = crate::export_leaves::result_value(c, p.canvas, p.id, p.generation, p.port.as_deref(), p.item, &mut Default::default())?;
    let value = leaf.value;
    // A Soul ID's descriptor is a handle only its account can use, not a file to hand on (#180).
    if crate::soul_ids::bound_value(value) {
        return Err(Error::new(ErrorKind::Unsupported, crate::soul_ids::ACCOUNT_BOUND));
    }
    let Value::Media(asset) = value else {
        return Err(Error::new(ErrorKind::Unsupported, "only image, video, audio, 3D and document results export to a file; copy text instead"));
    };
    // Availability/admission must not authenticate an indexed body on the UI thread. The
    // writer verifies the exact reference before creating output.
    if c.assets.descriptor(&asset.hash).is_none() {
        return Err(Error::new(ErrorKind::NotFound, "the result's retained asset is unavailable"));
    }
    let recipe = p.recipe.then(|| crate::recipe::of(c, p.canvas, p.id, p.generation, leaf.fan, asset)).flatten();
    Ok(Effect::Export { what: crate::export::Exported::Asset(asset.clone(), recipe), path: p.path, overwrite: p.overwrite, background: p.background })
}

fn enabled(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    export(c, value).map(|_| ())
}

fn schema() -> Json {
    let uuid = json!({"type": "string", "format": "uuid"});
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "id", "generation", "path"],
        "properties": {"canvas": uuid, "id": uuid, "generation": uuid, "port": {"type": "string", "maxLength": 256},
            "item": {"type": "integer", "minimum": 0, "maximum":crate::export_leaves::MAX_VISITED-1},
            "path": {"type": "string", "minLength": 1, "maxLength": crate::export::MAX_PATH_BYTES},
            "overwrite": {"type": "boolean"}, "background": {"type":"boolean"}, "recipe": {"type": "boolean"}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "history.export",
            label: "Export result…",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{canvas, id: NodeId, generation, port?: output name, item?: flattened export-leaf index (all non-list values count), path: absolute file path, overwrite?: bool, background?: bool, recipe?: bool} -> {bytes, recipe?, old_recipe?} or {pending: id}; with `recipe` an image keeps how it was made: a PNG inside the file, another format in `<file name>.recipe.json` beside it (export.recipe_preview shows exactly what). The result's `recipe` says what became of it: state embedded, sidecar (file), not_recorded (reason) or not_saved (reason); the image is exported either way. An overwrite that leaves no new recipe file beside the image removes the replaced image's own: old_recipe is then removed, or kept when that failed. When no image was replaced, a recipe file already under its name is never touched: old_recipe is left, and that file may describe another image. background requires an export runner and verifies/copies off the UI thread. export.status retains the terminal result; export.cancel accepts cancellation before finishing atomic publication. Defaults are synchronous and no replacement. A Soul ID (a trained style of family soul-2) is refused: it works only on the Higgsfield account that trained it, so it is never written out as a portable file. Desktop only.",
            enabled,
            run: export,
        },
        CommandSpec {
            id: "export.status",
            label: "Export status",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || json!({"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","additionalProperties":false,"required":[],"properties":{}}),
            params_doc: "{} -> {export: null | {id, phase, cancellable, result}}; path-free status of the latest background export; optional archive has the media counted and copied into a ZIP or backup so far; optional progress has completed/total/written/failed counts, and for a deck's images recipes_left, how many recipe files were already there under a new file's name. result.state is exported (bytes, for an image recipe? and old_recipe?, and for a deck slides, missing, font_fallbacks, missing_characters and old_recipe?, with files (each with its own old_recipe?) and failed for deck.export_images, and for a results ZIP counts, entries, manifest? and folder?), results (per-file report and manifest name), batch (outcome: the export.local_run/export.node_run per-entry result with counts), cancelled or failed (error).",
            enabled: |_, value| {
                let _: Empty = params(value)?;
                Ok(())
            },
            run: |c, value| {
                let _: Empty = params(value)?;
                Ok(Effect::None { result: json!({"export":c.exports.status()}) })
            },
        },
        CommandSpec {
            id: "export.cancel",
            label: "Cancel export",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || json!({"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","additionalProperties":false,"required":["id"],"properties":{"id":{"type":"integer","minimum":1}}}),
            params_doc: "{id: pending export id} -> {cancelling:true}; single-file cancellation leaves no destination file and preserves any existing target; a workflow batch keeps completed files and records them in its manifest. Finishing atomic publication cannot be cancelled.",
            enabled: |c, value| {
                let p: Cancel = params(value)?;
                c.exports.cancellable(p.id)
            },
            run: |_, value| {
                let p: Cancel = params(value)?;
                Ok(Effect::CancelExport { id: p.id })
            },
        },
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    id: u64,
}

#[cfg(test)]
mod tests;
