//! Kept recovery copies (documents-i2): the unsaved work of sessions that ended uncleanly, which
//! the host keeps until the person saves or deletes it.
//!
//! - `recovery.list`: them, the last changed first.
//! - `recovery.open_copy {id}`: opens one as an untitled project, in place of this one; it stays.
//! - `recovery.delete {id, confirm: true}`: deletes one.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use nodecraft_format::KeptCopy;
use nodecraft_types::Error;
use serde::Deserialize;
use serde_json::{Value as Json, json};

/// What the host's storage is asked for.
pub enum Request {
    List,
    Open { id: String, discard_dirty: bool, background: bool },
    Delete { id: String },
}

const MAX_ID_BYTES: usize = 96;

pub(crate) fn summary(copies: &[KeptCopy]) -> Json {
    let copies: Vec<Json> = copies
        .iter()
        .map(|copy| json!({"id": copy.id, "name": copy.name, "bytes": copy.bytes, "changed_ms": copy.changed_ms}))
        .collect();
    json!({"copies": copies})
}

fn id(id: String) -> Result<String, Error> {
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(invalid("recovery.list names the ids of recovery copies"));
    }
    Ok(id)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

fn list(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    if !value.is_null() {
        params::<Nothing>(value)?;
    }
    // A project that lives only in memory has no recovery folder.
    if !c.file.available {
        return Ok(Effect::None { result: summary(&[]) });
    }
    Ok(Effect::KeptCopy { request: Request::List })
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
    crate::file_cmds::available(c)?;
    crate::file_cmds::replaceable(c, p.discard_dirty)?;
    Ok(Effect::KeptCopy { request: Request::Open { id: id(p.id)?, discard_dirty: p.discard_dirty, background: p.background } })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delete {
    id: String,
    confirm: bool,
}

fn delete(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Delete = params(value)?;
    crate::file_cmds::available(c)?;
    let id = id(p.id)?;
    if !p.confirm {
        return Err(invalid("deleting unsaved work can't be undone; pass confirm: true"));
    }
    Ok(Effect::KeptCopy { request: Request::Delete { id } })
}

fn schema(required: &[&str], properties: Json) -> Json {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": required, "properties": properties})
}
fn id_schema() -> Json {
    json!({"type": "string", "minLength": 1, "maxLength": MAX_ID_BYTES})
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
            "recovery.list",
            "Recovery copies",
            schema(&[], json!({})),
            "{} -> {copies: [{id, name, bytes, changed_ms}]}; the unsaved work kept from sessions that ended unexpectedly, the last changed first. Empty where the host keeps none (the browser). Read-only.",
            list
        ),
        spec!(
            "recovery.open_copy",
            "Open a recovery copy",
            schema(
                &["id"],
                json!({"id": id_schema(), "discard_dirty": {"type": "boolean", "default": false}, "background": {"type": "boolean", "default": false}})
            ),
            "{id, discard_dirty?, background?} -> {opened: true}; opens a recovery copy, as far as it can be read, as an untitled, unsaved project in place of this one. The copy stays until recovery.delete, and no project file is touched. Refused while this project has unsaved changes, unless discard_dirty. With background, answers {opened: false, opening: true} at once; file.status says when it is done.",
            open
        ),
        spec!(
            "recovery.delete",
            "Delete a recovery copy",
            schema(&["id", "confirm"], json!({"id": id_schema(), "confirm": {"type": "boolean"}})),
            "{id, confirm: true} -> {deleted: true}; deletes one recovery copy. Can't be undone. Project files stay.",
            delete
        ),
    ]
}
