//! Earlier saves of the open project's file (documents-i1): what the file held before each of its
//! last saves, kept by the host (`docs/decisions/2026-12-22-earlier-saves.md`).
//!
//! - `file.versions`: them, newest first.
//! - `file.restore_version {id}`: opens one as an untitled copy, in place of this project.
//! - `file.forget_versions {confirm: true}`: deletes them.
//!
//! Not to be confused with `version.*`, the versions a person names, which live in the project.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use nodecraft_format::{EarlierSave, StorageLocation};
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value as Json, json};

/// What the host's storage is asked for, about the file `location` names.
pub enum Request {
    List { location: StorageLocation },
    Open { location: StorageLocation, id: String, discard_dirty: bool, background: bool },
    Forget { location: StorageLocation },
}

const MAX_ID_BYTES: usize = 64;

fn file(c: &Context<'_>) -> Result<StorageLocation, Error> {
    crate::file_cmds::available(c)?;
    c.file.location.clone().ok_or_else(|| Error::new(ErrorKind::NotFound, "this project has no file yet, so it has no earlier saves"))
}

pub(crate) fn summary(saves: &[EarlierSave]) -> Json {
    let saves: Vec<Json> = saves
        .iter()
        .map(|save| json!({"id": save.id, "saved_ms": save.saved_ms, "cards": save.cards, "canvases": save.canvases, "bytes": save.bytes}))
        .collect();
    json!({"versions": saves})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

fn list(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    if !value.is_null() {
        params::<Nothing>(value)?;
    }
    if c.file.location.is_none() {
        return Ok(Effect::None { result: summary(&[]) });
    }
    Ok(Effect::EarlierSave { request: Request::List { location: file(c)? } })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    id: String,
    #[serde(default)]
    discard_dirty: bool,
    #[serde(default)]
    background: bool,
}

fn open(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Open = params(value)?;
    c.access.copies()?;
    let location = file(c)?;
    crate::file_cmds::replaceable(c, p.discard_dirty)?;
    if p.id.is_empty() || p.id.len() > MAX_ID_BYTES {
        return Err(invalid("file.versions names the ids of earlier saves"));
    }
    Ok(Effect::EarlierSave { request: Request::Open { location, id: p.id, discard_dirty: p.discard_dirty, background: p.background } })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Forget {
    confirm: bool,
}

fn forget(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Forget = params(value)?;
    let location = file(c)?;
    if !p.confirm {
        return Err(invalid("deleting earlier saves can't be undone; pass confirm: true"));
    }
    Ok(Effect::EarlierSave { request: Request::Forget { location } })
}

fn schema(required: &[&str], properties: Json) -> Json {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": required, "properties": properties})
}

macro_rules! spec {
    ($id:literal, $label:literal, $schema:expr, $doc:literal, $run:ident) => {
        CommandSpec {
            id: $id,
            label: $label,
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || $schema,
            params_doc: $doc,
            enabled: |c, v| $run(c, v).map(|_| ()),
            run: $run,
        }
    };
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "file.versions",
            "List earlier saves",
            schema(&[], json!({})),
            "{} -> {versions: [{id, saved_ms, cards, canvases, bytes}]}; what this project's file held before each of its last saves, newest first: the last ten, then one a day for a month, within a size budget. Empty for a project without a file, and where the host keeps none (the browser). Read-only.",
            list
        ),
        spec!(
            "file.restore_version",
            "Open an earlier save as a copy",
            schema(
                &["id"],
                json!({"id": {"type": "string", "minLength": 1, "maxLength": MAX_ID_BYTES}, "discard_dirty": {"type": "boolean", "default": false}, "background": {"type": "boolean", "default": false}})
            ),
            "{id, discard_dirty?, background?} -> {opened: true}; opens an earlier save as an untitled, unsaved project in place of this one, whose file is not touched. Refused while this project has unsaved changes, unless discard_dirty. With background, answers {opened: false, opening: true} at once; file.status says when it is done.",
            open
        ),
        spec!(
            "file.forget_versions",
            "Delete earlier saves",
            schema(&["confirm"], json!({"confirm": {"type": "boolean"}})),
            "{confirm: true} -> {deleted: count}; deletes every earlier save of this project's file. Can't be undone. The file itself and the named versions in it stay.",
            forget
        ),
    ]
}
