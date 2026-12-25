//! Private canvases (#121): `canvas.set_private {canvas, private}` keeps a canvas to this
//! session when the project is shared live, or shares it again. A private canvas never goes
//! into the shared document, nor do assets only it uses; making a shared canvas private takes
//! it away from everyone else. The flag is saved with the project, so it stays private when
//! shared again.
//!
//! The versions of a Technique published from a canvas hold copies of its cards, so they go with
//! it, both ways. What would share a private canvas without anyone asking for just that doesn't:
//! a restored version leaves canvases as private as they are, and while the project is shared
//! live ([`SharedLive`]) an undo or redo that would is refused ([`would_share`]).
use crate::canvas_cmds::SharedLive;
use crate::commands::{CommandSpec, Context, Effect, params};
use nodecraft_graph::{Change, Changeset, Project};
use nodecraft_types::{CanvasId, Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetPrivate {
    canvas: CanvasId,
    private: bool,
}

fn set_private(c: &Context<'_>, v: &Value) -> Result<Effect, Error> {
    let p: SetPrivate = params(v)?;
    let canvas = c.document.canvases().get(&p.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "no canvas has that id"))?;
    let itself = (canvas.is_private() != p.private).then_some(p.canvas);
    let versions: Vec<CanvasId> = published_from(c.document, p.canvas).into_iter().filter(|(_, private)| *private != p.private).map(|(id, _)| id).collect();
    let result = json!({"canvas": p.canvas, "private": p.private, "versions": versions.len()});
    let changes: Vec<Change> = itself.into_iter().chain(versions).map(|canvas| Change::SetCanvasPrivate { canvas, private: p.private }).collect();
    if changes.is_empty() {
        return Ok(Effect::None { result });
    }
    Ok(Effect::Edit { changes: Changeset::new(changes), result, gesture: None })
}

/// The Technique versions published from `canvas`, removed ones among them, and whether each is
/// private.
pub fn published_from(project: &Project, canvas: CanvasId) -> Vec<(CanvasId, bool)> {
    let from = |version: &&nodecraft_graph::Canvas| version.technique_info().is_some_and(|info| info.source == Some(canvas));
    project.canvases().values().filter(from).map(|version| (version.id(), version.is_private())).collect()
}

/// The canvases that are private in `project` and wouldn't be after `changes`.
pub fn would_share(project: &Project, changes: &Changeset) -> Vec<CanvasId> {
    let mut after: BTreeMap<CanvasId, bool> = BTreeMap::new();
    for change in &changes.changes {
        match change {
            Change::SetCanvasPrivate { canvas, private } => after.insert(*canvas, *private),
            Change::AddCanvas { canvas } => after.insert(canvas.id(), canvas.is_private()),
            // What is gone is shown to nobody, whatever it was before.
            Change::RemoveCanvas { id } => after.remove(id),
            _ => None,
        };
    }
    let private = |id: &CanvasId| project.canvases().get(id).is_some_and(nodecraft_graph::Canvas::is_private);
    after.into_iter().filter(|(id, private_after)| !private_after && private(id)).map(|(id, _)| id).collect()
}

/// The person has just said that the next undo or redo may share what it would: the host puts
/// this in the session for that one step.
pub struct MayShare;

/// Refused while the project is shared live if stepping through the history by `changes` would
/// share a private canvas, unless the person was asked ([`MayShare`]).
pub(crate) fn shares_nothing_unasked(c: &Context<'_>, changes: &Changeset) -> Result<(), Error> {
    if c.resources.get::<SharedLive>().is_none() || c.resources.get::<MayShare>().is_some() {
        return Ok(());
    }
    let shares = would_share(c.document, changes);
    let Some(first) = shares.iter().find_map(|id| c.document.canvases().get(id)) else { return Ok(()) };
    Err(Error::new(
        ErrorKind::Conflict,
        format!("this would share your private canvas “{}” with everyone in the live session; a person has to do that in the app", first.title().trim()),
    ))
}

fn enabled(c: &Context<'_>, v: &Value) -> Result<(), Error> {
    if let Effect::Edit { changes, .. } = set_private(c, v)? {
        c.preview_changes(&changes)?;
    }
    Ok(())
}

fn schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": ["canvas", "private"],
        "properties": {"canvas": {"type": "string", "format": "uuid"}, "private": {"type": "boolean"}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "canvas.set_private",
        label: "Make canvas private",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{canvas, private} -> {canvas, private, versions}. A private canvas stays with this session when the project is shared live: nobody in the room sees it or the media only it uses. The Technique versions published from it hold copies of its cards, so they go with it (`versions` counts those that changed). Making a shared canvas private takes it away from the others, who may keep what they already received; making it shared again gives it back. Only a role that edits may change it.",
        enabled,
        run: set_private,
    }]
}

#[cfg(test)]
mod tests;
