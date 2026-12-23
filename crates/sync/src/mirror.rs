//! A project mirrored into a shared CRDT document. Every part is one map entry, a JSON string
//! under a key naming it, so two people changing different parts both keep their change, and
//! two changing one part end with the same one of them everywhere. A card is split further,
//! into its position, each of its parameters and the rest, so one person can move a card while
//! another edits its prompt.
//!
//! People in one room may run different versions. What a newer one adds is kept by an older one:
//! a field it doesn't know stays in an entry it rewrites, and an entry it can't read stays as it
//! is, with everything that depends on it, and is counted ([`Materialized::newer`]). A change an
//! older version would damage raises [`SCHEMA`] instead, and the older one then only reads.
use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use nodecraft_graph::assemble::{self, Assembled, CanvasPart, Part, Parts};
use nodecraft_graph::{Canvas, CanvasKind, CardLayout, Comment, Edge, Field, Node, Position, Project, Skill, Tag};
use nodecraft_types::{CanvasId, CommentId, Error, ErrorKind, ProjectId, Value};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{Any, Doc, Map, MapRef, Out, ReadTxn, StateVector, Transact, TransactionMut, Update, WriteTxn};

const META: &str = "meta";
const CANVASES: &str = "canvases";
const NODES: &str = "nodes";
const POSITIONS: &str = "positions";
const PARAMS: &str = "params";
const EDGES: &str = "edges";
const FIELDS: &str = "fields";
const TAGS: &str = "tags";
const COMMENTS: &str = "comments";
const SKILLS: &str = "skills";
const ID: &str = "id";
/// The [`SCHEMA`] of the newest version that wrote the document; none in one from before it was
/// said, which is 1.
const WRITTEN_AS: &str = "schema";
const TITLE: &str = "title";

/// The version of the entries this build writes. Raise it when a build before the change would
/// damage a document that holds it, by what it writes or repairs; a new field, or a part an older
/// build can't read, needs no raise.
pub const SCHEMA: u32 = 1;

/// A canvas's own entry: an editable canvas's header, or a technique canvas whole.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CanvasEntry {
    Header {
        title: String,
        kind: CanvasKind,
        /// Not written while it is the default; a version from before it leaves it out.
        #[serde(default, skip_serializing_if = "CardLayout::is_compact", deserialize_with = "CardLayout::read")]
        card_layout: CardLayout,
    },
    Frozen(Box<Canvas>),
}

/// One entry: which map, which key.
type Key = (&'static str, String);

/// What the shared document holds now, as a valid project.
#[derive(Debug)]
pub struct Materialized {
    pub project: Project,
    /// Parts the document held that the project couldn't (two wires into one single input, a
    /// cycle, a card on a canvas someone removed): taken out of the document too, so this
    /// update goes to the other peers.
    pub repairs: Option<Vec<u8>>,
    pub dropped: usize,
    /// Parts a newer version wrote that this one can't read. The project is without them; the
    /// document keeps them.
    pub newer: usize,
}

/// One discussion a commenter changed: as it was, and as they made it.
#[derive(Clone, Debug, PartialEq)]
pub struct CommentChange {
    pub canvas: CanvasId,
    pub id: CommentId,
    pub base: Option<Comment>,
    pub made: Option<Comment>,
}

/// A [`Mirror`] put away: what it holds, and the project it last agreed with. A session that
/// comes back to its room later, or after a restart, goes on from it ([`Mirror::resume`]), so
/// only what was changed here since goes out, and not an older copy of what others changed.
#[derive(Clone, PartialEq, Eq)]
pub struct Agreed {
    /// The shared document, as one update.
    pub document: Vec<u8>,
    /// The project, as an update that makes a document of its own.
    pub project: Vec<u8>,
}

/// It holds a whole project, so it isn't printed.
impl std::fmt::Debug for Agreed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Agreed({} + {} bytes)", self.document.len(), self.project.len())
    }
}

/// One peer's copy of the shared document, and the project it last agreed with.
pub struct Mirror {
    doc: Doc,
    shadow: Option<Project>,
    damaged: bool,
}

impl Mirror {
    /// Shares `project`: a new document holding all of it, and that document as one update.
    pub fn share(project: &Project) -> Result<(Self, Vec<u8>), Error> {
        let mut mirror = Self { doc: Doc::new(), shadow: None, damaged: false };
        let update = mirror.write(|txn| {
            let meta = txn.get_or_insert_map(META);
            meta.insert(txn, ID, Any::from(project.id().to_string()));
            meta.insert(txn, WRITTEN_AS, Any::from(SCHEMA.to_string()));
            let writes = changed(&empty(project.id())?, project)?;
            apply(txn, writes);
            Ok(())
        })?;
        mirror.shadow = Some(project.clone());
        Ok((mirror, update))
    }

    /// Joins a shared document: empty until the first update arrives.
    pub fn join() -> Self {
        Self { doc: Doc::new(), shadow: None, damaged: false }
    }

    /// This copy put away for [`Self::resume`]; `None` before it holds a project.
    pub fn agreed(&self) -> Result<Option<Agreed>, Error> {
        let Some(shadow) = &self.shadow else { return Ok(None) };
        let document = self.update_for(&StateVector::default().encode_v1())?;
        Ok(Some(Agreed { document, project: Self::share(shadow)?.1 }))
    }

    /// The copy that was put away as `agreed`: the next publish compares with the project it
    /// agreed with then.
    pub fn resume(agreed: &Agreed) -> Result<Self, Error> {
        let mut base = Self::join();
        base.receive(&agreed.project)?;
        let base = base.materialize()?.ok_or_else(|| invalid("what was kept of the shared project isn't whole"))?;
        let mut mirror = Self::join();
        mirror.receive(&agreed.document)?;
        if mirror.project_id()? != Some(base.project.id()) {
            return Err(invalid("what was kept of the shared project doesn't fit together"));
        }
        mirror.shadow = Some(base.project);
        Ok(mirror)
    }

    /// The shared project's id, once the update that names it has arrived.
    pub fn project_id(&self) -> Result<Option<ProjectId>, Error> {
        self.check()?;
        let txn = self.read()?;
        let mut bad = Vec::new();
        Ok(entries(&txn, META, &mut bad).into_iter().find(|(key, _)| key == ID).and_then(|(_, id)| id.parse().ok()))
    }

    /// Whether a newer version wrote the document in a way this one would damage: it may be read,
    /// not written.
    pub fn needs_newer(&self) -> Result<bool, Error> {
        self.check()?;
        Ok(needs_newer(&self.read()?))
    }

    /// What this copy holds, for the other side to send only what it lacks.
    pub fn state_vector(&self) -> Result<Vec<u8>, Error> {
        self.check()?;
        Ok(self.read()?.state_vector().encode_v1())
    }

    /// What this copy holds that one at `state_vector` doesn't, as one update.
    pub fn update_for(&self, state_vector: &[u8]) -> Result<Vec<u8>, Error> {
        self.check()?;
        let sv = StateVector::decode_v1(state_vector).map_err(|_| invalid("the state vector isn't readable"))?;
        Ok(self.read()?.encode_diff_v1(&sv))
    }

    /// Merges an update from another peer.
    pub fn receive(&mut self, update: &[u8]) -> Result<(), Error> {
        self.check()?;
        let update = Update::decode_v1(update).map_err(|_| invalid("the update isn't readable"))?;
        let doc = &self.doc;
        let applied = catch_unwind(AssertUnwindSafe(|| -> Result<(), Error> {
            let mut txn = doc.try_transact_mut().map_err(|_| busy())?;
            txn.apply_update(update).map_err(|_| invalid("the update doesn't fit the shared document"))
        }));
        match applied {
            Ok(result) => result,
            Err(_) => {
                self.damaged = true;
                Err(damaged())
            }
        }
    }

    /// Writes what changed in `project` since the last publish or adoption, and returns it as
    /// an update for the other peers (`None` when nothing did). Refused for a document that
    /// [needs a newer version](Self::needs_newer).
    pub fn publish(&mut self, project: &Project) -> Result<Option<Vec<u8>>, Error> {
        if self.needs_newer()? {
            return Err(Error::new(ErrorKind::Unsupported, "this shared project needs a newer NodeCraft to change"));
        }
        let shadow = self.shadow.as_ref().ok_or_else(|| Error::new(ErrorKind::Conflict, "the shared document hasn't arrived yet"))?;
        if shadow.id() != project.id() {
            return Err(Error::new(ErrorKind::Conflict, "this is a different project from the one shared"));
        }
        let writes = changed(shadow, project)?;
        if writes.is_empty() {
            return Ok(None);
        }
        let update = self.write(|txn| {
            let meta = txn.get_or_insert_map(META);
            let written: Option<u32> = meta.get(txn, WRITTEN_AS).and_then(|as_of| text_of(&as_of).and_then(|as_of| as_of.parse().ok()));
            if written.unwrap_or(1) < SCHEMA {
                meta.insert(txn, WRITTEN_AS, Any::from(SCHEMA.to_string()));
            }
            apply(txn, writes);
            Ok(())
        })?;
        self.shadow = Some(project.clone());
        Ok(Some(update))
    }

    /// Whether `project` holds changes made since the last publish or adoption, which
    /// [`Self::publish`] would write.
    pub fn differs(&self, project: &Project) -> Result<bool, Error> {
        self.shadow.as_ref().map_or(Ok(false), |shadow| Ok(!changed(shadow, project)?.is_empty()))
    }

    /// The discussions that changed in `project` since the last publish or adoption, for a
    /// commenter to send the relay: each as it was and as it is now (`None`: it didn't exist,
    /// or was deleted). The shared document isn't written: the relay writes each change, and it
    /// comes back as an update.
    pub fn comments_since(&mut self, project: &Project) -> Result<Vec<CommentChange>, Error> {
        self.check()?;
        let shadow = self.shadow.as_ref().ok_or_else(|| Error::new(ErrorKind::Conflict, "the shared document hasn't arrived yet"))?;
        if shadow.id() != project.id() {
            return Err(Error::new(ErrorKind::Conflict, "this is a different project from the one shared"));
        }
        let mut out = Vec::new();
        each_changed(Some(shadow.canvases()), Some(project.canvases()), |a, b| {
            let id = a.or(b).map(Canvas::id).ok_or_else(|| invalid("a canvas without an id"))?;
            each_changed(open(a).map(Canvas::comments), open(b).map(Canvas::comments), |x, y| {
                if let Some(comment) = x.or(y) {
                    out.push(CommentChange { canvas: id, id: comment.id, base: x.cloned(), made: y.cloned() });
                }
                Ok(())
            })
        })?;
        self.shadow = Some(project.clone());
        Ok(out)
    }

    /// Records that the local document now is `project`: what later publishes compare with.
    pub fn adopt(&mut self, project: &Project) {
        self.shadow = Some(project.clone());
    }

    /// The project the shared document holds now, or `None` while it is still arriving (no
    /// project yet, or an update waiting for one it builds on).
    pub fn materialize(&mut self) -> Result<Option<Materialized>, Error> {
        self.check()?;
        let read = {
            let txn = self.read()?;
            if txn.has_missing_updates() {
                return Ok(None);
            }
            read(&txn)?
        };
        let Some(Read { id, parts, bad, newer }) = read else { return Ok(None) };
        // A part that doesn't fit only because this version can't read what it belongs to is left
        // as it is, for those that can.
        let kept = newer.dependents(&parts);
        let Assembled { project, mut dropped, mut repaired } = assemble::assemble(id, parts)?;
        dropped.retain(|part| !kept.contains(part));
        repaired.retain(|part| !kept.contains(part));
        let mut writes: BTreeMap<Key, Option<String>> = bad.into_iter().map(|key| (key, None)).collect();
        let params = if dropped.iter().any(|part| matches!(part, Part::Node(..))) { params_by_card(&self.doc)? } else { BTreeMap::new() };
        for part in &dropped {
            for key in part_keys(&params, part) {
                writes.insert(key, None);
            }
        }
        for part in &repaired {
            writes.extend(part_entries(&project, part)?);
        }
        let writes = effective(&self.doc, writes)?;
        let repairs = if writes.is_empty() || self.needs_newer()? {
            None
        } else {
            Some(self.write(|txn| {
                apply(txn, writes);
                Ok(())
            })?)
        };
        Ok(Some(Materialized { project, repairs, dropped: dropped.len(), newer: newer.count }))
    }

    fn check(&self) -> Result<(), Error> {
        if self.damaged { Err(damaged()) } else { Ok(()) }
    }

    fn read(&self) -> Result<yrs::Transaction<'_>, Error> {
        self.doc.try_transact().map_err(|_| busy())
    }

    /// Runs `edit` in one transaction and returns what it changed as an update.
    fn write(&mut self, edit: impl FnOnce(&mut TransactionMut<'_>) -> Result<(), Error>) -> Result<Vec<u8>, Error> {
        let doc = &self.doc;
        let written = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<u8>, Error> {
            let mut txn = doc.try_transact_mut().map_err(|_| busy())?;
            edit(&mut txn)?;
            Ok(txn.encode_update_v1())
        }));
        written.unwrap_or_else(|_| {
            self.damaged = true;
            Err(damaged())
        })
    }
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}
fn busy() -> Error {
    Error::new(ErrorKind::Busy, "the shared document is in use")
}
fn damaged() -> Error {
    Error::new(ErrorKind::Internal, "the shared document is damaged: leave the session and join it again")
}

/// An untitled project with nothing in it: what sharing writes the whole project against.
fn empty(id: ProjectId) -> Result<Project, Error> {
    Project::new(id, "")
}

fn json(value: &impl Serialize) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|_| Error::new(ErrorKind::Internal, "a part can't be written for sharing"))
}

fn apply(txn: &mut TransactionMut<'_>, writes: BTreeMap<Key, Option<String>>) {
    let mut maps: BTreeMap<&'static str, MapRef> = BTreeMap::new();
    for ((name, key), value) in writes {
        let map = maps.entry(name).or_insert_with(|| txn.get_or_insert_map(name)).clone();
        match value {
            Some(value) => {
                let value = with_unknown(txn, name, &key, value);
                map.insert(txn, key, Any::String(Arc::from(value)));
            }
            None => {
                map.remove(txn, &key);
            }
        }
    }
}

fn text_of(value: &Out) -> Option<&str> {
    match value {
        Out::Any(Any::String(text)) => Some(text),
        _ => None,
    }
}

/// See [`Mirror::needs_newer`]. A version that isn't a number is one this build doesn't know.
pub(crate) fn needs_newer<T: ReadTxn>(txn: &T) -> bool {
    let Some(written) = txn.get_map(META).and_then(|meta| meta.get(txn, WRITTEN_AS)) else { return false };
    text_of(&written).is_some_and(|written| written.parse::<u32>().map_or(true, |written| written > SCHEMA))
}

/// `value`, about to be written under `key`, with what the entry there holds that this version
/// doesn't know: fields it never read, and the field, tag or card the part belongs to when it
/// can't read that.
fn with_unknown<T: ReadTxn>(txn: &T, name: &'static str, key: &str, value: String) -> String {
    let there = txn.get_map(name).and_then(|map| map.get(txn, key));
    let Some(there) = there.as_ref().and_then(text_of).filter(|there| *there != value) else { return value };
    let Some(known) = reread(name, there) else { return value };
    let (Ok(there), Ok(mut new)) = (serde_json::from_str::<Json>(there), serde_json::from_str::<Json>(&value)) else { return value };
    let mut changed = carry(&there, &known, &mut new);
    let belongs: &[(&str, &'static str)] = match name {
        NODES => &[("field", FIELDS), ("tag", TAGS)],
        COMMENTS => &[("node", NODES)],
        _ => &[],
    };
    for (to, map) in belongs {
        if new.get(to).is_none_or(Json::is_null)
            && let (Some(id), Some((canvas, _))) = (there.get(to).and_then(Json::as_str), key.split_once('/'))
            && unreadable(txn, map, &format!("{canvas}/{id}"))
            && let Some(new) = new.as_object_mut()
        {
            new.insert((*to).to_owned(), Json::from(id));
            changed = true;
        }
    }
    if changed { serde_json::to_string(&new).unwrap_or(value) } else { value }
}

/// `text` as this version reads and writes it again; `None` for an entry with nothing in it to
/// lose, or that it can't read.
fn reread(name: &str, text: &str) -> Option<Json> {
    fn again<P: Serialize + serde::de::DeserializeOwned>(text: &str) -> Option<Json> {
        serde_json::to_value(serde_json::from_str::<P>(text).ok()?).ok()
    }
    match name {
        CANVASES => again::<CanvasEntry>(text),
        NODES => again::<Node>(text),
        EDGES => again::<Edge>(text),
        FIELDS => again::<Field>(text),
        TAGS => again::<Tag>(text),
        COMMENTS => again::<Comment>(text),
        SKILLS => again::<Skill>(text),
        _ => None,
    }
}

/// Whether the entry is one a newer version wrote that this one can't read.
fn unreadable<T: ReadTxn>(txn: &T, name: &str, key: &str) -> bool {
    let there = txn.get_map(name).and_then(|map| map.get(txn, key));
    there.as_ref().and_then(text_of).is_some_and(|text| reread(name, text).is_none() && from_newer(name, key, text))
}

/// Whether `text`, which this version can't read, may be a part as a newer one writes it, rather
/// than garbage: a JSON object naming the part its key names.
fn from_newer(name: &str, key: &str, text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Json>(text) else { return false };
    let id = key.rsplit('/').next();
    match name {
        PARAMS => true,
        POSITIONS | CANVASES => value.is_object(),
        _ => value.get(ID).and_then(Json::as_str).is_some_and(|named| Some(named) == id),
    }
}

/// Puts into `new` what `there` holds and `known`, the same as this version knows it, doesn't.
/// Parts of a list are told apart by their ids. Whether it put in any.
fn carry(there: &Json, known: &Json, new: &mut Json) -> bool {
    let mut changed = false;
    match (there, known, new) {
        (Json::Object(there), Json::Object(known), Json::Object(new)) => {
            for (key, value) in there {
                match (known.get(key), new.get_mut(key)) {
                    (None, None) => {
                        new.insert(key.clone(), value.clone());
                        changed = true;
                    }
                    (Some(known), Some(new)) => changed |= carry(value, known, new),
                    _ => {}
                }
            }
        }
        (Json::Array(there), Json::Array(known), Json::Array(new)) if there.len() == known.len() => {
            let id = |value: &Json| value.get(ID).and_then(Json::as_str).map(str::to_owned);
            let by_id: BTreeMap<String, (&Json, &Json)> = there.iter().zip(known).filter_map(|(there, known)| Some((id(known)?, (there, known)))).collect();
            let same = |at: usize, new: &Json| there.get(at).zip(known.get(at)).filter(|(_, known)| *known == new);
            for (at, new) in new.iter_mut().enumerate() {
                let was = match id(new) {
                    Some(id) => by_id.get(&id).copied(),
                    None => same(at, new),
                };
                if let Some((there, known)) = was {
                    changed |= carry(there, known, new);
                }
            }
        }
        _ => {}
    }
    changed
}

/// One discussion as a shared document holds it, for the relay to check a commenter's change.
pub(crate) fn comment_in<T: ReadTxn>(txn: &T, canvas: CanvasId, id: CommentId) -> Option<Comment> {
    let map = txn.get_map(COMMENTS)?;
    match map.get(txn, &in_canvas(canvas, id))? {
        Out::Any(Any::String(text)) => serde_json::from_str::<Comment>(&text).ok().filter(|comment| comment.id == id),
        _ => None,
    }
}

/// Whether a shared document has `canvas`, and its discussions are entries of their own.
pub(crate) fn open_canvas_in<T: ReadTxn>(txn: &T, canvas: CanvasId) -> bool {
    let Some(map) = txn.get_map(CANVASES) else { return false };
    matches!(
        map.get(txn, &canvas.to_string()),
        Some(Out::Any(Any::String(text))) if matches!(serde_json::from_str::<CanvasEntry>(&text), Ok(CanvasEntry::Header { .. }))
    )
}

/// Whether this version may write a discussion under that id: not into a document that
/// [needs a newer one](needs_newer), nor over a discussion it can't read.
pub(crate) fn may_write_comment<T: ReadTxn>(txn: &T, canvas: CanvasId, id: CommentId) -> bool {
    !needs_newer(txn) && !unreadable(txn, COMMENTS, &in_canvas(canvas, id))
}

/// Writes one discussion into a shared document (`None` removes it).
pub(crate) fn write_comment(txn: &mut TransactionMut<'_>, canvas: CanvasId, id: CommentId, comment: Option<&Comment>) -> Result<(), Error> {
    let value = comment.map(json).transpose()?;
    apply(txn, BTreeMap::from([((COMMENTS, in_canvas(canvas, id)), value)]));
    Ok(())
}

fn in_canvas(canvas: CanvasId, id: impl std::fmt::Display) -> String {
    format!("{canvas}/{id}")
}

/// The entries one part writes.
fn node_entries(canvas: CanvasId, node: &Node) -> Result<BTreeMap<Key, String>, Error> {
    let at = in_canvas(canvas, node.id);
    let mut entries = BTreeMap::new();
    let mut core = serde_json::to_value(node).map_err(|_| Error::new(ErrorKind::Internal, "a card can't be written for sharing"))?;
    if let Json::Object(fields) = &mut core {
        fields.remove("pos");
        fields.remove("params");
    }
    entries.insert((NODES, at.clone()), json(&core)?);
    entries.insert((POSITIONS, at.clone()), json(&node.pos)?);
    for (name, value) in &node.params {
        entries.insert((PARAMS, format!("{at}/{name}")), json(value)?);
    }
    Ok(entries)
}

/// The entries that differ between `old` and `new`, as writes (`None` removes one).
fn diff_entries(old: BTreeMap<Key, String>, new: BTreeMap<Key, String>, writes: &mut BTreeMap<Key, Option<String>>) {
    for key in old.keys() {
        if !new.contains_key(key) {
            writes.insert(key.clone(), None);
        }
    }
    for (key, value) in new {
        if old.get(&key) != Some(&value) {
            writes.insert(key, Some(value));
        }
    }
}

/// Calls `each` for every id whose entity differs between two maps.
fn each_changed<K: Ord + Copy, V: PartialEq>(
    old: Option<&BTreeMap<K, V>>,
    new: Option<&BTreeMap<K, V>>,
    mut each: impl FnMut(Option<&V>, Option<&V>) -> Result<(), Error>,
) -> Result<(), Error> {
    let keys: BTreeSet<K> = old.into_iter().flat_map(|m| m.keys().copied()).chain(new.into_iter().flat_map(|m| m.keys().copied())).collect();
    for key in keys {
        let (a, b) = (old.and_then(|m| m.get(&key)), new.and_then(|m| m.get(&key)));
        if a != b {
            each(a, b)?;
        }
    }
    Ok(())
}

fn canvas_entry(canvas: &Canvas) -> CanvasEntry {
    if canvas.kind() == CanvasKind::Technique {
        CanvasEntry::Frozen(Box::new(canvas.clone()))
    } else {
        CanvasEntry::Header { title: canvas.title().to_owned(), kind: canvas.kind(), card_layout: canvas.card_layout() }
    }
}

/// The canvas, if its parts have entries of their own (a frozen canvas is all in one).
fn open(canvas: Option<&Canvas>) -> Option<&Canvas> {
    canvas.filter(|c| c.kind() != CanvasKind::Technique)
}

/// The writes that turn the entries of `old` into those of `new`.
fn changed(old: &Project, new: &Project) -> Result<BTreeMap<Key, Option<String>>, Error> {
    let mut writes = BTreeMap::new();
    if old.title() != new.title() {
        writes.insert((META, TITLE.to_owned()), Some(json(&new.title())?));
    }
    each_changed(Some(old.skills()), Some(new.skills()), |a, b| {
        let key = (SKILLS, a.or(b).map(|s| s.id.to_string()).unwrap_or_default());
        writes.insert(key, b.map(json).transpose()?);
        Ok(())
    })?;
    each_changed(Some(old.canvases()), Some(new.canvases()), |a, b| {
        let id = a.or(b).map(Canvas::id).ok_or_else(|| invalid("a canvas without an id"))?;
        let (a_entry, b_entry) = (a.map(canvas_entry).map(|e| json(&e)).transpose()?, b.map(canvas_entry).map(|e| json(&e)).transpose()?);
        if a_entry != b_entry {
            writes.insert((CANVASES, id.to_string()), b_entry);
        }
        // A frozen canvas is all in its own entry.
        let (a, b) = (open(a), open(b));
        each_changed(a.map(Canvas::nodes), b.map(Canvas::nodes), |x, y| {
            let old = x.map(|n| node_entries(id, n)).transpose()?.unwrap_or_default();
            let new = y.map(|n| node_entries(id, n)).transpose()?.unwrap_or_default();
            diff_entries(old, new, &mut writes);
            Ok(())
        })?;
        let mut simple = |map: &'static str, key: Option<String>, value: Option<String>| {
            if let Some(key) = key {
                writes.insert((map, key), value);
            }
        };
        each_changed(a.map(Canvas::edges), b.map(Canvas::edges), |x, y| {
            simple(EDGES, x.or(y).map(|e: &Edge| in_canvas(id, e.id)), y.map(json).transpose()?);
            Ok(())
        })?;
        each_changed(a.map(Canvas::fields), b.map(Canvas::fields), |x, y| {
            simple(FIELDS, x.or(y).map(|f: &Field| in_canvas(id, f.id)), y.map(json).transpose()?);
            Ok(())
        })?;
        each_changed(a.map(Canvas::tags), b.map(Canvas::tags), |x, y| {
            simple(TAGS, x.or(y).map(|t: &Tag| in_canvas(id, t.id)), y.map(json).transpose()?);
            Ok(())
        })?;
        each_changed(a.map(Canvas::comments), b.map(Canvas::comments), |x, y| {
            simple(COMMENTS, x.or(y).map(|c: &Comment| in_canvas(id, c.id)), y.map(json).transpose()?);
            Ok(())
        })?;
        Ok(())
    })?;
    Ok(writes)
}

/// What a document read gave: the project's parts, those a newer version wrote, and entries
/// nothing can read.
struct Read {
    id: ProjectId,
    parts: Parts,
    bad: Vec<Key>,
    newer: Newer,
}

/// The parts this version can't read, by their keys.
#[derive(Default)]
struct Newer {
    canvases: BTreeSet<CanvasId>,
    nodes: BTreeSet<String>,
    /// Fields and tags.
    groups: BTreeSet<String>,
    count: usize,
}

impl Newer {
    /// Files an entry this version can't read: kept if a newer one may have written it, else
    /// `bad`.
    fn file(&mut self, name: &'static str, key: String, text: &str, bad: &mut Vec<Key>) {
        if !from_newer(name, &key, text) {
            bad.push((name, key));
            return;
        }
        self.count = self.count.saturating_add(1);
        match name {
            CANVASES => {
                self.canvases.extend(key.parse::<CanvasId>().ok());
            }
            NODES => {
                self.nodes.insert(key);
            }
            FIELDS | TAGS => {
                self.groups.insert(key);
            }
            _ => {}
        }
    }

    /// The readable `parts` that belong to one of these, so may not fit without it.
    fn dependents(&self, parts: &Parts) -> BTreeSet<Part> {
        let mut out = BTreeSet::new();
        if self.canvases.is_empty() && self.nodes.is_empty() && self.groups.is_empty() {
            return out;
        }
        let lost = |canvas: &CanvasId| self.canvases.contains(canvas);
        let card = |canvas: &CanvasId, id: &nodecraft_types::NodeId| self.nodes.contains(&in_canvas(*canvas, id));
        let group = |canvas: &CanvasId, id: Option<String>| id.is_some_and(|id| self.groups.contains(&in_canvas(*canvas, id)));
        for (canvas, node) in &parts.nodes {
            if lost(canvas) || group(canvas, node.field.map(|id| id.to_string())) || group(canvas, node.tag.map(|id| id.to_string())) {
                out.insert(Part::Node(*canvas, node.id));
            }
        }
        for (canvas, edge) in &parts.edges {
            if lost(canvas) || card(canvas, &edge.from.node) || card(canvas, &edge.to.node) {
                out.insert(Part::Edge(*canvas, edge.id));
            }
        }
        for (canvas, comment) in &parts.comments {
            if lost(canvas) || comment.node.is_some_and(|node| card(canvas, &node)) {
                out.insert(Part::Comment(*canvas, comment.id));
            }
        }
        out.extend(parts.fields.iter().filter(|(canvas, _)| lost(canvas)).map(|(canvas, field)| Part::Field(*canvas, field.id)));
        out.extend(parts.tags.iter().filter(|(canvas, _)| lost(canvas)).map(|(canvas, tag)| Part::Tag(*canvas, tag.id)));
        out
    }
}

/// The string entries of one map.
fn entries<T: ReadTxn>(txn: &T, name: &'static str, bad: &mut Vec<Key>) -> Vec<(String, String)> {
    let Some(map) = txn.get_map(name) else { return Vec::new() };
    let mut out = Vec::new();
    for (key, value) in map.iter(txn) {
        match value {
            Out::Any(Any::String(text)) => out.push((key.to_owned(), text.to_string())),
            _ => bad.push((name, key.to_owned())),
        }
    }
    out
}

/// `canvas/id` keys, and what the id is. Only the one spelling an id is written in is read:
/// another (upper case, braces) would be a second entry for the same part.
fn split<I: std::str::FromStr + std::fmt::Display>(key: &str) -> Option<(CanvasId, I)> {
    let (canvas, id) = key.split_once('/')?;
    let (canvas, id): (CanvasId, I) = (canvas.parse().ok()?, id.parse().ok()?);
    (in_canvas(canvas, &id) == key).then_some((canvas, id))
}

fn read<T: ReadTxn>(txn: &T) -> Result<Option<Read>, Error> {
    let mut bad = Vec::new();
    let mut newer = Newer::default();
    let meta: BTreeMap<String, String> = entries(txn, META, &mut bad).into_iter().collect();
    let Some(id) = meta.get(ID).and_then(|id| id.parse::<ProjectId>().ok()) else { return Ok(None) };
    let mut parts = Parts { title: meta.get(TITLE).and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default(), ..Parts::default() };
    for (key, value) in entries(txn, CANVASES, &mut bad) {
        let Some(canvas) = key.parse::<CanvasId>().ok().filter(|canvas| canvas.to_string() == key) else {
            bad.push((CANVASES, key));
            continue;
        };
        match serde_json::from_str::<CanvasEntry>(&value) {
            Ok(CanvasEntry::Header { title, kind, card_layout }) => parts.canvases.push(CanvasPart::Header { id: canvas, title, kind, card_layout }),
            Ok(CanvasEntry::Frozen(frozen)) if frozen.id() == canvas => parts.canvases.push(CanvasPart::Frozen(frozen)),
            Ok(CanvasEntry::Frozen(_)) => bad.push((CANVASES, key)),
            Err(_) => newer.file(CANVASES, key, &value, &mut bad),
        }
    }
    // A position or parameter written while someone removed its card belongs to nothing: which
    // those are shows once the cards are read.
    let mut placed = Vec::new();
    let mut unread = Vec::new();
    let mut positions: BTreeMap<String, Position> = BTreeMap::new();
    for (key, value) in entries(txn, POSITIONS, &mut bad) {
        match serde_json::from_str(&value) {
            Ok(pos) => {
                positions.insert(key.clone(), pos);
            }
            Err(_) => unread.push((POSITIONS, key.clone(), key.clone(), value)),
        }
        placed.push((key.clone(), POSITIONS, key));
    }
    let mut params: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    for (key, value) in entries(txn, PARAMS, &mut bad) {
        let mut pieces = key.splitn(3, '/');
        let (Some(canvas), Some(node), Some(name)) = (pieces.next(), pieces.next(), pieces.next()) else {
            bad.push((PARAMS, key));
            continue;
        };
        let card = format!("{canvas}/{node}");
        match serde_json::from_str::<Value>(&value) {
            Ok(value) => {
                params.entry(card.clone()).or_default().insert(name.to_owned(), value);
            }
            Err(_) => unread.push((PARAMS, card.clone(), key.clone(), value)),
        }
        placed.push((card, PARAMS, key));
    }
    let mut cards = BTreeSet::new();
    for (key, value) in entries(txn, NODES, &mut bad) {
        let Some((canvas, id)) = split::<nodecraft_types::NodeId>(&key) else {
            bad.push((NODES, key));
            continue;
        };
        let node = || {
            let mut core: Json = serde_json::from_str(&value).ok()?;
            let fields = core.as_object_mut()?;
            fields.insert("pos".into(), serde_json::to_value(positions.get(&key).copied().unwrap_or_default()).ok()?);
            fields.insert("params".into(), serde_json::to_value(params.get(&key).cloned().unwrap_or_default()).ok()?);
            serde_json::from_value::<Node>(core).ok()
        };
        match node() {
            Some(node) if node.id == id => {
                cards.insert(key);
                parts.nodes.push((canvas, node));
            }
            Some(_) => bad.push((NODES, key)),
            None => newer.file(NODES, key, &value, &mut bad),
        }
    }
    let belongs = |card: &String, newer: &Newer| cards.contains(card) || newer.nodes.contains(card);
    bad.extend(placed.into_iter().filter(|(card, _, _)| !belongs(card, &newer)).map(|(_, map, key)| (map, key)));
    for (map, card, key, value) in unread {
        if belongs(&card, &newer) {
            newer.file(map, key, &value, &mut bad);
        }
    }
    simple(txn, EDGES, &mut bad, &mut newer, &mut parts.edges, |e: &Edge| e.id)?;
    simple(txn, FIELDS, &mut bad, &mut newer, &mut parts.fields, |f: &Field| f.id)?;
    simple(txn, TAGS, &mut bad, &mut newer, &mut parts.tags, |t: &Tag| t.id)?;
    simple(txn, COMMENTS, &mut bad, &mut newer, &mut parts.comments, |c: &Comment| c.id)?;
    for (key, value) in entries(txn, SKILLS, &mut bad) {
        match serde_json::from_str::<Skill>(&value) {
            Ok(skill) if skill.id.to_string() == key => parts.skills.push(skill),
            Ok(_) => bad.push((SKILLS, key)),
            Err(_) => newer.file(SKILLS, key, &value, &mut bad),
        }
    }
    Ok(Some(Read { id, parts, bad, newer }))
}

/// Reads one map of `canvas/id` entries whose value is the part itself.
fn simple<T: ReadTxn, P: serde::de::DeserializeOwned, I: std::str::FromStr + std::fmt::Display + PartialEq>(
    txn: &T,
    name: &'static str,
    bad: &mut Vec<Key>,
    newer: &mut Newer,
    into: &mut Vec<(CanvasId, P)>,
    id: impl Fn(&P) -> I,
) -> Result<(), Error> {
    for (key, value) in entries(txn, name, bad) {
        let Some((canvas, at)) = split::<I>(&key) else {
            bad.push((name, key));
            continue;
        };
        match serde_json::from_str::<P>(&value) {
            Ok(part) if id(&part) == at => into.push((canvas, part)),
            Ok(_) => bad.push((name, key)),
            Err(_) => newer.file(name, key, &value, bad),
        }
    }
    Ok(())
}

/// Every parameter entry in the document, by its card's `canvas/node` key.
fn params_by_card(doc: &Doc) -> Result<BTreeMap<String, Vec<String>>, Error> {
    let txn = doc.try_transact().map_err(|_| busy())?;
    let mut by_card: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(map) = txn.get_map(PARAMS) {
        for key in map.keys(&txn) {
            let mut pieces = key.splitn(3, '/');
            if let (Some(canvas), Some(node), Some(_)) = (pieces.next(), pieces.next(), pieces.next()) {
                by_card.entry(format!("{canvas}/{node}")).or_default().push(key.to_owned());
            }
        }
    }
    Ok(by_card)
}

/// Every entry a part has in the document now; `params` from [`params_by_card`].
fn part_keys(params: &BTreeMap<String, Vec<String>>, part: &Part) -> Vec<Key> {
    match part {
        Part::Title => vec![(META, TITLE.to_owned())],
        Part::Canvas(canvas) => vec![(CANVASES, canvas.to_string())],
        Part::Node(canvas, node) => {
            let at = in_canvas(*canvas, node);
            let mut keys: Vec<Key> = params.get(&at).into_iter().flatten().map(|key| (PARAMS, key.clone())).collect();
            keys.extend([(NODES, at.clone()), (POSITIONS, at)]);
            keys
        }
        Part::Edge(canvas, id) => vec![(EDGES, in_canvas(*canvas, id))],
        Part::Field(canvas, id) => vec![(FIELDS, in_canvas(*canvas, id))],
        Part::Tag(canvas, id) => vec![(TAGS, in_canvas(*canvas, id))],
        Part::Comment(canvas, id) => vec![(COMMENTS, in_canvas(*canvas, id))],
        Part::Skill(id) => vec![(SKILLS, id.to_string())],
    }
}

/// The writes that would change the document: a value it doesn't hold yet, or a removal of an
/// entry it has. A repair that changes nothing sends nothing, so peers can't trade empty
/// repairs back and forth.
fn effective(doc: &Doc, writes: BTreeMap<Key, Option<String>>) -> Result<BTreeMap<Key, Option<String>>, Error> {
    let txn = doc.try_transact().map_err(|_| busy())?;
    Ok(writes
        .into_iter()
        .filter(|((name, key), value)| match (txn.get_map(*name).and_then(|map| map.get(&txn, key)), value) {
            (None, None) => false,
            (Some(Out::Any(Any::String(now))), Some(value)) => &*now != value.as_str(),
            _ => true,
        })
        .collect())
}

/// The entries a repaired part writes, from the assembled project.
fn part_entries(project: &Project, part: &Part) -> Result<BTreeMap<Key, Option<String>>, Error> {
    let mut writes = BTreeMap::new();
    match part {
        Part::Title => {
            writes.insert((META, TITLE.to_owned()), Some(json(&project.title())?));
        }
        Part::Node(canvas, id) => {
            if let Some(node) = project.canvases().get(canvas).and_then(|c| c.nodes().get(id)) {
                // Only the card's own entry changes (its field or tag went).
                for (key, value) in node_entries(*canvas, node)? {
                    if key.0 == NODES {
                        writes.insert(key, Some(value));
                    }
                }
            }
        }
        Part::Comment(canvas, id) => {
            if let Some(comment) = project.canvases().get(canvas).and_then(|c| c.comments().get(id)) {
                writes.insert((COMMENTS, in_canvas(*canvas, id)), Some(json(comment)?));
            }
        }
        _ => {}
    }
    Ok(writes)
}

#[cfg(test)]
mod tests;
