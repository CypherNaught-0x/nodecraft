//! The `library.*` commands (#96): keep a project's published technique versions in the library
//! shared by every project, and place one from it in any project
//! (`docs/decisions/2026-10-20-technique-library.md`). Listing, adding and removing ask the host's
//! `library.store` service ([`crate::library`]); placing reads the library the service last read and
//! edits the document only.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use crate::library::{self, LIBRARY_SERVICE, MAX_ENTRY_BYTES, Shelf};
use crate::technique_cmds::derive;
use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Position, Technique, TechniqueParam, TechniquePort};
use nodecraft_nodes::technique;
use nodecraft_types::{CanvasId, EdgeId, Error, ErrorKind, NodeId, ParamValues, TechniqueId};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

/// The canvas extent positions may use (as `node.create`).
const MAX_COORDINATE: f32 = 10_000_000.0;

fn service(request: Json) -> Effect {
    Effect::Service { capability: LIBRARY_SERVICE, request }
}

fn list(_: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    if !value.as_object().is_some_and(serde_json::Map::is_empty) && !value.is_null() {
        return Err(invalid("library.list takes no parameters"));
    }
    Ok(service(json!({"op": "list"})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddParams {
    /// The canvas holding the project's version.
    canvas: CanvasId,
}

fn add(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: AddParams = params(value)?;
    let canvas = c.document.canvases().get(&p.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    let entry = library::entry(canvas)?;
    let encoded = serde_json::to_string(&entry).map_err(|_| Error::new(ErrorKind::Internal, "the version couldn't be described"))?;
    if encoded.len() > MAX_ENTRY_BYTES {
        return Err(invalid("that version is too large for the library"));
    }
    Ok(service(json!({"op": "add", "canvas": encoded})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionParams {
    technique: TechniqueId,
    version: u32,
}

fn remove(_: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: VersionParams = params(value)?;
    Ok(service(json!({"op": "remove", "technique": p.technique, "version": p.version})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaceParams {
    canvas: CanvasId,
    technique: TechniqueId,
    version: u32,
    id: NodeId,
    pos: Position,
    /// The id the version's canvas takes if the project doesn't have that version yet.
    copy: CanvasId,
}

/// `version` with new ids: the canvas takes `id`, and its nodes and wires ids derived from it,
/// since ids are unique across a project's canvases.
fn copied(version: &Canvas, id: CanvasId) -> Result<Canvas, Error> {
    let info = version.technique_info().ok_or_else(|| invalid("that canvas isn't a published technique"))?;
    let seed = NodeId::from_bytes(*id.as_bytes());
    let ids: BTreeMap<NodeId, NodeId> =
        version.nodes().keys().enumerate().map(|(n, old)| (*old, NodeId::from_bytes(derive(seed, "library node", n)))).collect();
    let new = |old: NodeId| ids.get(&old).copied().ok_or_else(|| invalid("the library's version names a node it doesn't hold"));
    let mut nodes = Vec::with_capacity(ids.len());
    for node in version.nodes().values() {
        let mut node = node.clone();
        node.id = new(node.id)?;
        nodes.push(node);
    }
    crate::deck_cmds::remap_sources(&mut nodes, &ids)?;
    let mut edges = Vec::with_capacity(version.edges().len());
    for (n, edge) in version.edges().values().enumerate() {
        edges.push(Edge {
            id: EdgeId::from_bytes(derive(seed, "library edge", n)),
            from: Endpoint { node: new(edge.from.node)?, port: edge.from.port.clone() },
            to: Endpoint { node: new(edge.to.node)?, port: edge.to.port.clone() },
            order: edge.order,
        });
    }
    let rebase =
        |ports: &[TechniquePort]| ports.iter().map(|port| Ok(TechniquePort { node: new(port.node)?, ..port.clone() })).collect::<Result<Vec<_>, Error>>();
    let params = info.params.iter().map(|param| Ok(TechniqueParam { node: new(param.node)?, ..param.clone() })).collect::<Result<Vec<_>, Error>>()?;
    let info = Technique { inputs: rebase(&info.inputs)?, outputs: rebase(&info.outputs)?, params, source: None, ..info.clone() };
    Canvas::technique(id, version.title(), info, nodes, edges)
}

fn place(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: PlaceParams = params(value)?;
    if !(p.pos.x.is_finite() && p.pos.y.is_finite() && p.pos.x.abs() <= MAX_COORDINATE && p.pos.y.abs() <= MAX_COORDINATE) {
        return Err(invalid("position is outside the canvas"));
    }
    let canvases = c.document.canvases();
    if !canvases.contains_key(&p.canvas) {
        return Err(Error::new(ErrorKind::NotFound, "canvas does not exist"));
    }
    let mut changes = Vec::new();
    let owned = canvases
        .values()
        .find_map(|canvas| canvas.technique_info().filter(|info| info.id == p.technique && info.version == p.version).map(|info| (canvas, info)));
    let kept = match owned {
        Some((_, info)) if info.retired => {
            let message =
                format!("version {} of “{}” was removed from this project, which keeps its number; undo that to place it again", info.version, info.name);
            return Err(Error::new(ErrorKind::Conflict, message));
        }
        _ => c.resources.require::<Shelf>()?.with(|library| Ok(library.get(p.technique, p.version).cloned()))?,
    };
    let version = match (owned, kept) {
        // Going back to before a version was published frees its number, so the two can be of something
        // else. A project has each number once, so one of them can't be placed here.
        (Some((canvas, info)), Some(kept)) if library::content(canvas) != library::content(&kept) => {
            let message = format!(
                "this project has another version {} of “{}” than the library, and can't hold both. Place the project's own, or place the library's in another project.",
                info.version, info.name
            );
            return Err(Error::new(ErrorKind::Conflict, message));
        }
        // It is the same version, so the project uses its own.
        (Some((canvas, _)), _) => canvas.clone(),
        (None, None) => return Err(Error::new(ErrorKind::NotFound, "that version isn't in the library")),
        (None, Some(kept)) => {
            if canvases.contains_key(&p.copy) {
                return Err(Error::new(ErrorKind::Conflict, "that canvas id is taken"));
            }
            let copy = copied(&kept, p.copy)?;
            let taken: BTreeSet<NodeId> = canvases.values().flat_map(|canvas| canvas.nodes().keys().copied()).chain([p.id]).collect();
            let wires: BTreeSet<EdgeId> = canvases.values().flat_map(|canvas| canvas.edges().keys().copied()).collect();
            if copy.nodes().keys().any(|id| taken.contains(id)) || copy.edges().keys().any(|id| wires.contains(id)) {
                return Err(Error::new(ErrorKind::Conflict, "a copied node or wire id is already taken; use another copy id"));
            }
            changes.push(Change::AddCanvas { canvas: copy.clone() });
            copy
        }
    };
    let info = version.technique_info().ok_or_else(|| Error::new(ErrorKind::Internal, "the placed version isn't a technique"))?;
    let interface = technique::interface_of(&version, c.kinds)?;
    let mut node = c.kinds.get(technique::ID)?.instantiate_instance(p.id, interface.config()?, &ParamValues::new())?;
    node.pos = p.pos;
    node.title = info.name.clone();
    let result = json!({"id": p.id, "technique": info.id, "version": info.version, "canvas": version.id(), "copied": !changes.is_empty(),
        "account_bound": crate::soul_ids::canvas_handles(&version).uses});
    changes.push(Change::AddNode { canvas: p.canvas, node });
    let changes = crate::canvas_cmds::with_room(c, changes)?;
    c.preview_changes(&changes)?;
    Ok(Effect::Edit { changes, result, gesture: None })
}

// ---- registration ----

/// Available where the host keeps a library.
fn available(c: &Context<'_>) -> Result<(), Error> {
    if c.services.contains(LIBRARY_SERVICE) { Ok(()) } else { Err(Error::new(ErrorKind::Unsupported, "the technique library isn't available here")) }
}

fn enabled(c: &Context<'_>, value: &Json, run: fn(&Context<'_>, &Json) -> Result<Effect, Error>) -> Result<(), Error> {
    available(c)?;
    run(c, value).map(|_| ())
}

fn enabled_edit(c: &Context<'_>, value: &Json, run: fn(&Context<'_>, &Json) -> Result<Effect, Error>) -> Result<(), Error> {
    enabled(c, value, run)?;
    c.editable()
}

fn uuid() -> Json {
    json!({"type": "string", "format": "uuid"})
}
fn number() -> Json {
    json!({"type": "integer", "minimum": 1, "maximum": u32::MAX})
}
fn coordinate() -> Json {
    json!({"type": "number", "minimum": -MAX_COORDINATE, "maximum": MAX_COORDINATE})
}
fn schema(required: &[&str], properties: Json) -> Json {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": required, "properties": properties})
}

macro_rules! spec {
    ($id:literal, $label:literal, $schema:expr, $doc:literal, $run:ident, $enabled:ident) => {
        CommandSpec {
            id: $id,
            label: $label,
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || $schema,
            params_doc: $doc,
            enabled: |c, v| $enabled(c, v, $run),
            run: $run,
        }
    };
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "library.list",
            "List the technique library",
            schema(&[], json!({})),
            "{} -> {techniques: [{technique, version, name, description, category, tags, inputs, outputs, nodes, account_bound, content}]}; the versions kept in the library every project shares, by technique and version. `content` is a hash of what a version says and does: two versions with one number but another `content` are not the same. `account_bound` counts its Higgsfield SOUL 2 cards that name a Soul ID: they keep it, but it runs only on the account that trained it.",
            list,
            enabled
        ),
        spec!(
            "library.add",
            "Add a technique to the library",
            schema(&["canvas"], json!({"canvas": uuid()})),
            "{canvas: CanvasId of a published version} -> {added, technique} (`technique` is a `library.list` entry, with `account_bound`: how many of its cards name a provider-bound Soul ID); keeps a copy of that version in the library, with its inputs' examples but no other results. `added` is false when the library already has that version. Another version with the number of one that is there is refused; publishing it again gives it the next. A version holding media, or running other techniques, can't be added yet.",
            add,
            enabled
        ),
        spec!(
            "library.remove",
            "Remove a technique from the library",
            schema(&["technique", "version"], json!({"technique": uuid(), "version": number()})),
            "{technique: TechniqueId, version} -> {removed}; takes that version out of the library. Projects that placed it keep their own copy.",
            remove,
            enabled
        ),
        spec!(
            "library.place",
            "Place a technique from the library",
            schema(
                &["canvas", "technique", "version", "id", "pos", "copy"],
                json!({"canvas": uuid(), "technique": uuid(), "version": number(), "id": uuid(), "copy": uuid(),
                    "pos": {"type": "object", "required": ["x", "y"], "additionalProperties": false, "properties": {"x": coordinate(), "y": coordinate()}}})
            ),
            "{canvas, technique: TechniqueId, version, id: new NodeId, pos: {x, y}, copy: new CanvasId} -> {id, technique, version, canvas, copied, account_bound}; one technique node running that version, as one undo step. A project without that version gets a copy of it from the library as canvas `copy` (`copied` true); one that has it uses its own, and one that has another version of that number is refused. Read library.list first: placing uses the library as last read.",
            place,
            enabled_edit
        ),
    ]
}

#[cfg(test)]
mod tests;
