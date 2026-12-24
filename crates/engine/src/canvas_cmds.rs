//! The project's canvases as commands: `canvas.create`, `canvas.rename`, `canvas.duplicate` and
//! `canvas.remove`, each one undo step. A Batch Generate sheet is a canvas too: it is made with
//! `sheet.create`, and renamed, copied and removed with these.
//!
//! What a removal refuses, it refuses because undo couldn't put it right: a run, a followed job or
//! a held result would have nowhere to put what was paid for. See
//! docs/decisions/2026-12-22-new-project-and-canvases.md.
use std::collections::{BTreeMap, BTreeSet};

use crate::commands::{CanvasUse, CommandSpec, Context, Effect, invalid, params};
use nodecraft_graph::{Canvas, CanvasKind, Change, Changeset, MAX_CANVASES, Project};
use nodecraft_types::{CanvasId, Error, ErrorKind, TechniqueId};
use serde::Deserialize;
use serde_json::{Value as Json, json};

mod duplicate;

/// Longest title a canvas gets here, in bytes.
pub const MAX_TITLE_BYTES: usize = 256;

/// The project is shared live, as far as its canvases go: the host puts this resource in the
/// session while it is. Removed Technique versions are then left where they are, because someone
/// else in the room may still undo their removal.
pub struct SharedLive;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    canvas: CanvasId,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    canvas: CanvasId,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Duplicate {
    canvas: CanvasId,
    /// The new canvas's id; the ids of what is on it are derived from it.
    copy: CanvasId,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    canvas: CanvasId,
}

/// `title` without surrounding spaces, if a canvas may be called that.
fn titled(title: &str) -> Result<String, Error> {
    let title = title.trim();
    if title.is_empty() || title.len() > MAX_TITLE_BYTES {
        return Err(invalid("a canvas's title must have 1 to 256 bytes once surrounding spaces are dropped"));
    }
    if title.chars().any(char::is_control) {
        return Err(invalid("a canvas's title can't hold control characters such as line breaks or tabs"));
    }
    Ok(title.to_owned())
}

fn found<'a>(c: &'a Context<'_>, canvas: CanvasId) -> Result<&'a Canvas, Error> {
    c.document.canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "no canvas has that id"))
}

fn free(c: &Context<'_>, canvas: CanvasId) -> Result<(), Error> {
    if c.document.canvases().contains_key(&canvas) { Err(Error::new(ErrorKind::Conflict, "that canvas id is taken")) } else { Ok(()) }
}

/// `base`, or `base 2`, `base 3`, ... when a canvas is called that already.
fn unused(document: &Project, base: &str) -> String {
    let taken: BTreeSet<&str> = document.canvases().values().map(Canvas::title).collect();
    if !taken.contains(base) {
        return base.to_owned();
    }
    // One more number than there are canvases, so one of them is free.
    let mut title = format!("{base} 2");
    for n in 3..=taken.len().saturating_add(2) {
        if !taken.contains(title.as_str()) {
            break;
        }
        title = format!("{base} {n}");
    }
    title
}

/// What a new sheet is called when nobody says.
pub fn new_sheet_title(document: &Project) -> String {
    unused(document, "Sheet")
}

/// What a new canvas is called when nobody says.
pub fn new_title(document: &Project) -> String {
    unused(document, crate::starter::CANVAS_TITLE)
}

/// What a copy of `canvas` is called when nobody says.
fn copy_title(document: &Project, canvas: &Canvas) -> String {
    let title = canvas.title().trim();
    let name: String = title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    // Room for " copy" and a number.
    let mut end = name.len().min(MAX_TITLE_BYTES.saturating_sub(16));
    while !name.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    let name = name.get(..end).unwrap_or_default().trim();
    unused(document, &if name.is_empty() { "Copy".to_owned() } else { format!("{name} copy") })
}

/// The cards placed from each Technique version, by the version's canvas.
fn placed(document: &Project) -> BTreeMap<CanvasId, usize> {
    let mut uses = BTreeMap::new();
    for node in document.canvases().values().flat_map(|canvas| canvas.nodes().values()).filter(|node| node.kind == nodecraft_nodes::technique::ID) {
        if let Ok(interface) = nodecraft_nodes::technique::interface(node) {
            let count: &mut usize = uses.entry(interface.canvas).or_default();
            *count = count.saturating_add(1);
        }
    }
    uses
}

/// The stubs of removed Technique versions that nothing needs any more: a later version of the
/// same Technique still holds the number the next one counts on from, and no card names them.
fn spent(document: &Project) -> Vec<CanvasId> {
    let mut latest: BTreeMap<TechniqueId, u32> = BTreeMap::new();
    for info in document.canvases().values().filter_map(Canvas::technique_info) {
        let last = latest.entry(info.id).or_default();
        *last = info.version.max(*last);
    }
    let uses = placed(document);
    let old = |canvas: &&Canvas| {
        canvas.technique_info().is_some_and(|info| info.retired && latest.get(&info.id).is_some_and(|last| info.version < *last))
            && !uses.contains_key(&canvas.id())
    };
    document.canvases().values().filter(old).map(Canvas::id).collect()
}

/// `changes`, which add canvases, with room made for them: a project holds [`MAX_CANVASES`], the
/// stubs of removed Technique versions among them. The spent ones go when the room is needed, in
/// the same undo step, so an undo brings them back before anything that could want them.
pub(crate) fn with_room(c: &Context<'_>, changes: Vec<Change>) -> Result<Changeset, Error> {
    let mut count = c.document.canvases().len();
    for change in &changes {
        match change {
            Change::AddCanvas { .. } => count = count.saturating_add(1),
            Change::RemoveCanvas { .. } => count = count.saturating_sub(1),
            _ => {}
        }
    }
    let over = count.saturating_sub(MAX_CANVASES);
    if over == 0 {
        return Ok(Changeset::new(changes));
    }
    let shared = c.resources.get::<SharedLive>().is_some();
    let spent = if shared { Vec::new() } else { spent(c.document) };
    if spent.len() < over {
        return Err(Error::new(
            ErrorKind::Overflow,
            format!(
                "a project holds at most {MAX_CANVASES} canvases, sheets and Technique versions, and this one is full; remove a canvas or sheet you no longer need"
            ),
        ));
    }
    Ok(Changeset::new(spent.into_iter().take(over).map(|id| Change::RemoveCanvas { id }).chain(changes).collect()))
}

fn edit(c: &Context<'_>, changes: Changeset, result: Json) -> Result<Effect, Error> {
    c.preview_changes(&changes)?;
    Ok(Effect::Edit { changes, result, gesture: None })
}

fn create(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Create = params(value)?;
    free(c, p.canvas)?;
    let title = p.title.as_deref().map_or_else(|| Ok(new_title(c.document)), titled)?;
    let changes = with_room(c, vec![Change::AddCanvas { canvas: Canvas::roomy(p.canvas, title.clone()) }])?;
    edit(c, changes, json!({"canvas": p.canvas, "title": title}))
}

fn rename(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Rename = params(value)?;
    let canvas = found(c, p.canvas)?;
    if canvas.kind() == CanvasKind::Technique {
        return Err(Error::new(ErrorKind::Conflict, "a published Technique version keeps its name; publish a new version to change it"));
    }
    let title = titled(&p.title)?;
    let result = json!({"canvas": p.canvas, "title": title});
    if canvas.title() == title {
        return Ok(Effect::None { result });
    }
    edit(c, Changeset::new(vec![Change::SetCanvasTitle { canvas: p.canvas, title }]), result)
}

fn duplicate(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Duplicate = params(value)?;
    let canvas = found(c, p.canvas)?;
    if canvas.kind() == CanvasKind::Technique {
        return Err(Error::new(ErrorKind::Conflict, "a published Technique version can't be copied as a canvas; place it on a canvas instead"));
    }
    free(c, p.copy)?;
    let title = p.title.as_deref().map_or_else(|| Ok(copy_title(c.document, canvas)), titled)?;
    let result = |results: usize| json!({"canvas": p.copy, "title": title, "nodes": canvas.nodes().len(), "results": results});
    // Checked first: the copy itself is work only a dispatch needs.
    with_room(c, vec![Change::AddCanvas { canvas: Canvas::new(p.copy, "") }])?;
    c.editable()?;
    if c.phase == crate::commands::Phase::Preview {
        return Ok(Effect::None { result: result(0) });
    }
    let copy = duplicate::copy(canvas, p.copy, &title, c.kinds)?;
    undoable(&copy, "copied")?;
    let results = copy.nodes().values().map(|node| node.history.len()).fold(0, usize::saturating_add);
    let changes = with_room(c, vec![Change::AddCanvas { canvas: copy }])?;
    edit(c, changes, result(results))
}

/// Refused when undo couldn't hold `canvas`: putting it back, or taking a copy away and bringing it
/// back, needs one step with all of it.
fn undoable(canvas: &Canvas, what: &str) -> Result<(), Error> {
    if crate::session::fits_history(&[Change::AddCanvas { canvas: canvas.clone() }]) {
        return Ok(());
    }
    Err(Error::new(
        ErrorKind::Overflow,
        format!("this canvas holds too much to be {what} in one step that can be undone; remove some cards or older results first"),
    ))
}

/// Refused while a run goes to `canvas` or results wait for it: what was paid for would have nowhere to go.
fn paid_for(c: &Context<'_>, canvas: CanvasId) -> Result<(), Error> {
    let message = match c.services.run_host_canvas(c.document.id(), canvas) {
        Some(CanvasUse::Running) => "a run is still going on this canvas; stop it or wait until it has finished",
        Some(CanvasUse::Followed) => "a job from an earlier session is still followed for this canvas; wait for its result, or cancel it in the queue panel",
        Some(CanvasUse::Held) => "results are held for this canvas; keep, place or discard them in the queue panel first",
        None => return Ok(()),
    };
    Err(Error::new(ErrorKind::Busy, message))
}

/// The same for every canvas `changes` would take away, whichever command makes them: undoing a copy,
/// redoing a removal and restoring a version can, as `canvas.remove` does.
pub(crate) fn takes_no_paid_canvas(c: &Context<'_>, changes: &Changeset) -> Result<(), Error> {
    for change in &changes.changes {
        let Change::RemoveCanvas { id } = change else { continue };
        // One put back in the same step only changes.
        if changes.changes.iter().any(|change| matches!(change, Change::AddCanvas { canvas } if canvas.id() == *id)) {
            continue;
        }
        paid_for(c, *id).map_err(|error| {
            let title = c.document.canvases().get(id).map_or("", |canvas| canvas.title().trim());
            let which = if title.is_empty() { "a canvas this would take away".to_owned() } else { format!("“{title}”") };
            Error::new(error.kind, format!("{which} has to stay for now: {}", error.message))
        })?;
    }
    Ok(())
}

/// Why `canvas` has to stay for now, if it does.
fn needed(c: &Context<'_>, canvas: &Canvas) -> Result<(), Error> {
    paid_for(c, canvas.id())?;
    match canvas.kind() {
        CanvasKind::Canvas if c.document.canvases().values().filter(|other| other.kind() == CanvasKind::Canvas).count() <= 1 => {
            Err(Error::new(ErrorKind::Conflict, "a project keeps at least one canvas; add another before you remove this one"))
        }
        CanvasKind::Technique => match placed(c.document).get(&canvas.id()) {
            Some(cards) => {
                let cards = if *cards == 1 { "a card uses".to_owned() } else { format!("{cards} cards use") };
                Err(Error::new(ErrorKind::Conflict, format!("{cards} this Technique version; remove or update them first")))
            }
            None if canvas.technique_info().is_some_and(|info| info.retired) => {
                Err(Error::new(ErrorKind::Conflict, "that Technique version is already removed"))
            }
            None => Ok(()),
        },
        CanvasKind::Canvas | CanvasKind::Sheet => Ok(()),
    }
}

fn remove(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Remove = params(value)?;
    let canvas = found(c, p.canvas)?;
    c.editable()?;
    needed(c, canvas)?;
    let result = json!({"canvas": p.canvas, "title": canvas.title(), "nodes": canvas.nodes().len()});
    // Measuring the canvas for undo reads all of it, so availability doesn't.
    if c.phase == crate::commands::Phase::Dispatch {
        undoable(canvas, "removed")?;
    }
    let mut changes = vec![Change::RemoveCanvas { id: p.canvas }];
    if canvas.kind() == CanvasKind::Technique {
        // As `technique.remove`: its number stays taken.
        changes.push(Change::AddCanvas { canvas: canvas.retired_technique()? });
    }
    edit(c, Changeset::new(changes), result)
}

fn schema(required: &[&str], properties: Json) -> Json {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": required, "properties": properties})
}

fn uuid() -> Json {
    json!({"type": "string", "format": "uuid"})
}

fn title_schema() -> Json {
    json!({"type": "string", "minLength": 1, "maxLength": MAX_TITLE_BYTES,
        "description": "1 to 256 bytes of UTF-8 once surrounding spaces are dropped (maxLength bounds characters; the byte limit is checked too), no control characters"})
}

fn enabled(c: &Context<'_>, value: &Json, run: fn(&Context<'_>, &Json) -> Result<Effect, Error>) -> Result<(), Error> {
    if let Effect::Edit { .. } = run(c, value)? {
        c.editable()?;
    }
    Ok(())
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
            enabled: |c, v| enabled(c, v, $run),
            run: $run,
        }
    };
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "canvas.create",
            "New canvas",
            schema(&["canvas"], json!({"canvas": uuid(), "title": title_schema()})),
            "{canvas: fresh id, title?} -> {canvas, title}. Adds an empty canvas to the project, as one undo step; without a title it is called \"Canvas\" with the next free number. A project holds at most 64 canvases, sheets and Technique versions. For a Batch Generate sheet use sheet.create.",
            create
        ),
        spec!(
            "canvas.rename",
            "Rename canvas",
            schema(&["canvas", "title"], json!({"canvas": uuid(), "title": title_schema()})),
            "{canvas, title} -> {canvas, title}. Renames a canvas or a sheet, as one undo step. A published Technique version keeps its name.",
            rename
        ),
        spec!(
            "canvas.duplicate",
            "Duplicate canvas",
            schema(&["canvas", "copy"], json!({"canvas": uuid(), "copy": uuid(), "title": title_schema()})),
            "{canvas, copy: fresh id, title?} -> {canvas, title, nodes, results}. Copies a canvas or a sheet as `copy`, as one undo step: its cards with their settings and results, wires, groups, tags and discussions, each with an id of its own derived from `copy`; what names a card of the canvas names its copy there. Nothing is run or bought, and up-to-date results stay up to date. Not copied: runs, queued jobs and held results, and what a partly failed result remembers about jobs that may have been charged, so running those items again on the copy is a new purchase; nor what the results cost, which only the originals were charged.",
            duplicate
        ),
        spec!(
            "canvas.remove",
            "Remove canvas",
            schema(&["canvas"], json!({"canvas": uuid()})),
            "{canvas} -> {canvas, title, nodes}. Removes a canvas or a sheet with everything on it, as one undo step that brings all of it back. Refused for the project's last canvas, while a run is going there, a job is followed for it or results are held for it, and for a Technique version a card uses; one nothing uses is removed as technique.remove does. Cards on other canvases and published Techniques keep what they have.",
            remove
        ),
    ]
}

#[cfg(test)]
mod tests;
