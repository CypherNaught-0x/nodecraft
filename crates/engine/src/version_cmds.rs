//! The `version.*` commands: named versions of the project, kept inside it
//! (`docs/decisions/2026-12-22-named-versions.md`).
//!
//! - `version.list`: the versions, newest first.
//! - `version.save {id, name, note?}`: keeps the project as it is now.
//! - `version.compare {id, with?}`: what changed since, card by card.
//! - `version.restore {id, keep_current?}`: puts the project back as it was, as one undoable
//!   edit, keeping it as it is now as a version first.
//! - `version.open {id}`: opens a version as an untitled copy, in place of this project.
//! - `version.rename {id, name, note?}`, `version.delete {id}`.
//!
//! Saving, restoring, renaming and deleting are document edits, so they undo, and they are saved
//! with the project like any other. A version belongs to whoever kept it: a project shared live
//! shows the others none of them.
use crate::commands::{CommandSpec, Context, Effect, Phase, invalid, params};
use crate::impact::Since;
use nodecraft_format::versions;
use nodecraft_graph::{Canvas, Change, Changeset, MAX_CHANGES, MAX_VERSION_NAME_BYTES, MAX_VERSION_NOTE_BYTES, MAX_VERSIONS, Project, Version};
use nodecraft_types::{CanvasId, Error, ErrorKind, VersionId};
use serde::Deserialize;
use serde_json::{Value as Json, json};

/// What a `version.*` command asks the session for.
pub enum Request {
    /// Add `version`, whose state is `state`, in one undoable edit with `changes`.
    Keep(Box<Keep>),
    /// Turn the document into the state `version` kept.
    Restore { version: Box<Version>, keep: Option<u64> },
    /// What changed from `version` to `with`, or to the document as it is.
    Compare { version: Box<Version>, with: Option<Box<Version>> },
    /// Open the state `version` kept as an untitled project.
    Open { version: Box<Version>, discard_dirty: bool, background: bool },
}

pub struct Keep {
    pub version: Version,
    pub state: Vec<u8>,
}

/// `project` as the version `id`: the record, and the bytes of its state.
pub(crate) fn keep(project: &Project, id: VersionId, name: String, note: String, created_ms: u64) -> Result<Keep, Error> {
    let captured = versions::capture(project)?;
    let cards = project.canvases().values().fold(0usize, |sum, canvas| sum.saturating_add(canvas.nodes().len()));
    let version = Version {
        id,
        name,
        note,
        created_ms,
        canvases: u32::try_from(project.canvases().len()).unwrap_or(u32::MAX),
        cards: u32::try_from(cards).unwrap_or(u32::MAX),
        state: nodecraft_types::Blake3::from_bytes(*blake3::hash(&captured.state).as_bytes()),
        media: captured.media,
    };
    version.validate()?;
    Ok(Keep { version, state: captured.state })
}

/// The edit that turns `current` into the state `target` holds, its versions left alone, after
/// keeping `current` as `kept`. A canvas there is now stays as private as it is: who may see it
/// is decided today, not when the version was kept. While the project is shared live (`live`), one
/// that isn't there now comes back private, since it may have been when it was removed; so does a
/// Technique version whose canvas is private. The canvases the version kept as shared that come
/// back private are named beside the edit.
pub(crate) fn restoring(current: &Project, target: Project, kept: Option<&Version>, live: bool) -> Result<(Changeset, Vec<CanvasId>), Error> {
    let mut changes: Vec<Change> = kept.map(|version| Change::PutVersion { version: version.clone() }).into_iter().collect();
    let mut target = target.with_versions_of(current);
    let now = |id: &CanvasId| current.canvases().get(id).map(Canvas::is_private);
    let from_private = |canvas: &Canvas| canvas.technique_info().and_then(|info| info.source).as_ref().and_then(now).unwrap_or(false);
    let private = |canvas: &Canvas| now(&canvas.id()).unwrap_or_else(|| live || canvas.is_private() || from_private(canvas));
    let differ = target.canvases().values().map(|canvas| (canvas, private(canvas))).filter(|(canvas, private)| canvas.is_private() != *private);
    let flags: Vec<Change> = differ.map(|(canvas, private)| Change::SetCanvasPrivate { canvas: canvas.id(), private }).collect();
    let hidden = flags.iter().filter_map(|change| if let Change::SetCanvasPrivate { canvas, private: true } = change { Some(*canvas) } else { None });
    let hidden: Vec<CanvasId> = hidden.filter(|id| !current.canvases().contains_key(id)).collect();
    if !flags.is_empty() {
        Changeset::new(flags).apply(&mut target)?;
    }
    let difference = nodecraft_graph::diff::diff(current, &target)?;
    if difference.iter().all(|set| set.changes.is_empty()) {
        return Err(Error::new(
            ErrorKind::Conflict,
            "the project is already as this version kept it, but for which canvases are private; restoring leaves that as it is",
        ));
    }
    for set in difference {
        changes.extend(set.changes);
    }
    if changes.len() > MAX_CHANGES {
        return Err(too_different());
    }
    Ok((Changeset::new(changes), hidden))
}

pub(crate) fn too_different() -> Error {
    Error::new(ErrorKind::Unsupported, "this version differs too much from the project to put back in one step; open it as a copy instead")
}

/// The name the project as it is now is kept under before `version` replaces it.
pub(crate) fn before_restoring(version: &Version) -> String {
    let mut name = version.name.clone();
    let (start, end) = ("Before restoring “", "”");
    let mut room = MAX_VERSION_NAME_BYTES.saturating_sub(start.len() + end.len() + "…".len()).min(name.len());
    while !name.is_char_boundary(room) {
        room = room.saturating_sub(1);
    }
    if room < name.len() {
        name.truncate(room);
        name.push('…');
    }
    format!("{start}{name}{end}")
}

/// Milliseconds since 1970 by this computer's clock; browsers have none in `std`, so their shell
/// says.
fn now_ms() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|since| u64::try_from(since.as_millis()).ok()).unwrap_or(0)
    }
    #[cfg(target_arch = "wasm32")]
    0
}

fn find(c: &Context<'_>, id: VersionId) -> Result<Version, Error> {
    c.document.versions().get(&id).cloned().ok_or_else(|| Error::new(ErrorKind::NotFound, "there is no version with that id; version.list names them"))
}

/// Refused unless this session may change more than discussions.
fn editable(c: &Context<'_>) -> Result<(), Error> {
    c.editable()?;
    c.access.permits(&Changeset::new(vec![Change::RemoveVersion { id: VersionId::from_bytes([0; 16]) }]))
}

fn room(c: &Context<'_>) -> Result<(), Error> {
    if c.document.versions().len() >= MAX_VERSIONS {
        return Err(Error::new(ErrorKind::Conflict, format!("this project already keeps {MAX_VERSIONS} versions; delete one first")));
    }
    Ok(())
}

pub(crate) fn summary(version: &Version) -> Json {
    json!({"id": version.id, "name": version.name, "note": version.note, "created_ms": version.created_ms,
        "canvases": version.canvases, "cards": version.cards, "files": version.media.len()})
}

/// `project`'s versions, newest first.
pub fn newest_first(project: &Project) -> Vec<&Version> {
    let mut versions: Vec<&Version> = project.versions().values().collect();
    versions.sort_by_key(|version| (std::cmp::Reverse(version.created_ms), version.id));
    versions
}

fn none(value: &Json) -> Result<(), Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    if value.is_null() { Ok(()) } else { params::<Empty>(value).map(|_| ()) }
}

fn list(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    none(value)?;
    let versions: Vec<Json> = newest_first(c.document).into_iter().map(summary).collect();
    Ok(Effect::None { result: json!({"versions": versions, "limit": MAX_VERSIONS}) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    id: VersionId,
    name: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    at_ms: Option<u64>,
}

fn save(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Save = params(value)?;
    editable(c)?;
    room(c)?;
    if c.document.versions().contains_key(&p.id) {
        return Err(Error::new(ErrorKind::Conflict, "a version with that id is already kept"));
    }
    let name = p.name.trim().to_owned();
    if c.phase == Phase::Preview {
        // Only what can be wrong with the request: copying the project down is dispatch's.
        let id = nodecraft_types::Blake3::from_bytes([0; 32]);
        Version { id: p.id, name, note: p.note, created_ms: 0, canvases: 0, cards: 0, state: id, media: Default::default() }.validate()?;
        return Ok(Effect::None { result: Json::Null });
    }
    Ok(Effect::Version { request: Request::Keep(Box::new(keep(c.document, p.id, name, p.note, p.at_ms.unwrap_or_else(now_ms))?)) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    id: VersionId,
    name: String,
    #[serde(default)]
    note: Option<String>,
}

fn rename(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Rename = params(value)?;
    editable(c)?;
    let old = find(c, p.id)?;
    let version = Version { name: p.name.trim().to_owned(), note: p.note.unwrap_or_else(|| old.note.clone()), ..old.clone() };
    version.validate()?;
    if version == old {
        return Err(invalid("the version already has that name"));
    }
    let result = summary(&version);
    Ok(Effect::Edit { changes: Changeset::new(vec![Change::PutVersion { version }]), result, gesture: None })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct One {
    id: VersionId,
}

fn delete(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: One = params(value)?;
    editable(c)?;
    find(c, p.id)?;
    Ok(Effect::Edit { changes: Changeset::new(vec![Change::RemoveVersion { id: p.id }]), result: json!({"id": p.id, "deleted": true}), gesture: None })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Compare {
    id: VersionId,
    #[serde(default)]
    with: Option<VersionId>,
}

fn compare(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Compare = params(value)?;
    let version = Box::new(find(c, p.id)?);
    let with = p.with.map(|id| find(c, id)).transpose()?.map(Box::new);
    Ok(Effect::Version { request: Request::Compare { version, with } })
}

pub(crate) fn compared(c: &Context<'_>, version: &Version, with: Option<&Version>) -> Result<Json, Error> {
    let old = versions::read(version, c.assets)?;
    let since = match with {
        Some(with) => Since::of(&old, &versions::read(with, c.assets)?, c.kinds),
        None => Since::of(&old, c.document, c.kinds),
    };
    Ok(since.json())
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    id: VersionId,
    #[serde(default = "yes")]
    keep_current: bool,
    #[serde(default)]
    at_ms: Option<u64>,
}

fn restore(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Restore = params(value)?;
    editable(c)?;
    let version = Box::new(find(c, p.id)?);
    if p.keep_current {
        room(c).map_err(|_| {
            Error::new(
                ErrorKind::Conflict,
                format!(
                    "restoring first keeps the project as it is now, and it already keeps {MAX_VERSIONS} versions; delete one, or restore with keep_current: false"
                ),
            )
        })?;
    }
    Ok(Effect::Version { request: Request::Restore { version, keep: p.keep_current.then(|| p.at_ms.unwrap_or_else(now_ms)) } })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    id: VersionId,
    #[serde(default)]
    discard_dirty: bool,
    #[serde(default)]
    background: bool,
}

fn open(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Open = params(value)?;
    c.access.copies()?;
    let version = Box::new(find(c, p.id)?);
    crate::file_cmds::replaceable(c, p.discard_dirty)?;
    Ok(Effect::Version { request: Request::Open { version, discard_dirty: p.discard_dirty, background: p.background } })
}

fn schema(required: &[&str], properties: Json) -> Json {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": required, "properties": properties})
}
fn uuid() -> Json {
    json!({"type": "string", "format": "uuid"})
}
fn name() -> Json {
    json!({"type": "string", "minLength": 1, "maxLength": MAX_VERSION_NAME_BYTES})
}
fn note() -> Json {
    json!({"type": "string", "maxLength": MAX_VERSION_NOTE_BYTES})
}
fn at() -> Json {
    json!({"type": "integer", "minimum": 0, "description": "When, in milliseconds since 1970; this computer's clock without it"})
}
fn flag(default: bool) -> Json {
    json!({"type": "boolean", "default": default})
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
            "version.list",
            "List project versions",
            schema(&[], json!({})),
            "{} -> {versions: [{id, name, note, created_ms, canvases, cards, files}], limit}; the named versions this project keeps, newest first. Read-only.",
            list
        ),
        spec!(
            "version.save",
            "Save a version",
            schema(&["id", "name"], json!({"id": uuid(), "name": name(), "note": note(), "at_ms": at()})),
            "{id: new VersionId, name, note?, at_ms?} -> {id, name, note, created_ms, canvases, cards, files}; keeps the project as it is now as a named version, in the project itself. Media files are not copied: the version names the ones it needs, and the project keeps them while it keeps the version. Undoable, and written to the file at the next save. At most 64 versions. A project shared live doesn't share its versions.",
            save
        ),
        spec!(
            "version.compare",
            "Compare with a version",
            schema(&["id"], json!({"id": uuid(), "with": uuid()})),
            "{id, with?: VersionId} -> {same, added, removed, changed, moved: {count, names}, lines: [text]}; what changed between version `id` and the project as it is now, or version `with`. `lines` says it in plain words; names stop at 8. Read-only.",
            compare
        ),
        spec!(
            "version.restore",
            "Restore a version",
            schema(&["id"], json!({"id": uuid(), "keep_current": flag(true), "at_ms": at()})),
            "{id, keep_current?: true, at_ms?} -> {restored: id, kept: VersionId | null, private: [CanvasId]}; puts every canvas, card and skill back as the version kept them, in one undoable edit. The project as it is now is first kept as a version of its own (`kept`) unless keep_current is false or a version already holds it. The versions themselves stay. A canvas stays as private as it is now; while the project is shared live, one that isn't in it now comes back private (`private` names those), and a person can share it in the app. Refused when nothing differs, or when too much does for one edit (open it as a copy then).",
            restore
        ),
        spec!(
            "version.open",
            "Open a version as a copy",
            schema(&["id"], json!({"id": uuid(), "discard_dirty": flag(false), "background": flag(false)})),
            "{id, discard_dirty?, background?} -> {opened: true}; opens a version as an untitled, unsaved project in place of this one, whose file is not touched. The copy keeps no versions, and keeps the project's identity, so both share its spending total as Save As copies do. Refused while this project has unsaved changes, unless discard_dirty. With background, answers {opened: false, opening: true} at once; file.status says when it is done.",
            open
        ),
        spec!(
            "version.rename",
            "Rename a version",
            schema(&["id", "name"], json!({"id": uuid(), "name": name(), "note": note()})),
            "{id, name, note?} -> {id, name, note, …}; gives a version another name, and another note when one is given. Undoable.",
            rename
        ),
        spec!(
            "version.delete",
            "Delete a version",
            schema(&["id"], json!({"id": uuid()})),
            "{id} -> {id, deleted: true}; deletes a version. Undoable until the project is closed; media only it needed leaves the file at the next save.",
            delete
        ),
    ]
}
