//! Paid results a run couldn't keep (#369). When a finished model job's result can't be converted,
//! imported, fitted to its node's ports or recorded, the exact result the provider returned is
//! held here instead of being dropped, with what its step needed. A person (or agent) then
//! retries recording it, puts its outputs on the canvas as source nodes, or discards it; none of
//! these calls the provider again or charges again. A fanned or multi-job step's results are held
//! as one, outputs in job order, and can only be placed or discarded (#611).
//!
//! A result its provider cut short (part of a long reading, say) is held the same way, so it is
//! kept without passing for a whole one.
//!
//! With a store ([`crate::run_host::RunHost::open_held`], #614) each held result is also saved as
//! one record, removed once it is placed, recorded or discarded, so it survives a restart; one
//! that doesn't fit the store's byte cap, or can't be written, is held in memory only and says so.
//! Without a store, held results are lost when NodeCraft quits. At most [`MAX_HELD`] are held:
//! once that many wait, every new job is refused before it is sent (see the run host's
//! write-ahead), so a full store never drops a result. Jobs already in flight may still add theirs.
use super::lock;
use crate::Session;
use crate::held_cmds::{HELD_SERVICE, MAX_HELD};
use crate::held_store::{HeldRecord, HeldStore, MAX_HELD_STORE_BYTES};
use crate::history_cmds::source_kind;
use nodecraft_exec::driver::Runtime;
use nodecraft_exec::run::ResumeRecipe;
use nodecraft_graph::{Node, Position};
use nodecraft_nodes::GenerateOutput;
use nodecraft_providers::Completed;
use nodecraft_types::{CanvasId, Error, ErrorKind, Modality, NodeId, ParamValues, ProjectId};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Weak;
use std::sync::{Arc, Mutex};

/// How far right of its node a placed result goes, and how far apart placed results stack.
const PLACE_OFFSET: (f32, f32) = (360.0, 220.0);

/// What a held result is waiting to have done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldAction {
    Retry,
    Place,
}

/// A held result, as the queue panel shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldView {
    pub id: u64,
    pub canvas: CanvasId,
    pub node: NodeId,
    pub provider: String,
    pub model: String,
    /// Why it couldn't be kept.
    pub reason: String,
    /// How many outputs the provider returned.
    pub outputs: usize,
    /// Whether recording it can be retried: its step needed only its result.
    pub retry: bool,
    /// What it is waiting to have done, if asked.
    pub pending: Option<HeldAction>,
    /// Whether it is saved, so it survives a restart (#614).
    pub saved: bool,
}

/// A paid result and what recording or placing it needs.
#[derive(Clone)]
pub(super) struct HeldResult {
    pub(super) project: ProjectId,
    pub(super) canvas: CanvasId,
    pub(super) node: NodeId,
    pub(super) provider: String,
    pub(super) model: String,
    pub(super) reason: String,
    pub(super) completed: Completed,
    pub(super) routes: Vec<GenerateOutput>,
    /// `None` when its step needs other jobs' results too: it can only be placed or discarded.
    pub(super) recipe: Option<ResumeRecipe>,
}

impl HeldResult {
    /// Its provider cut it short: kept with its settings, which a later retry records.
    pub(super) fn mark_cut_short(&mut self) {
        if let Some(recipe) = &mut self.recipe {
            recipe.cut_short();
        }
    }

    fn record(&self) -> HeldRecord {
        HeldRecord {
            project: self.project,
            canvas: self.canvas,
            node: self.node,
            provider: self.provider.clone(),
            model: self.model.clone(),
            reason: self.reason.clone(),
            completed: self.completed.clone(),
            routes: self.routes.clone(),
            recipe: self.recipe.clone(),
        }
    }
}

impl From<HeldRecord> for HeldResult {
    fn from(r: HeldRecord) -> Self {
        Self {
            project: r.project,
            canvas: r.canvas,
            node: r.node,
            provider: r.provider,
            model: r.model,
            reason: r.reason,
            completed: r.completed,
            routes: r.routes,
            recipe: r.recipe,
        }
    }
}

/// A saved record: its number in the store, and its size.
#[derive(Clone, Copy)]
struct Saved {
    record: u64,
    bytes: u64,
}

struct Entry {
    id: u64,
    result: Arc<HeldResult>,
    pending: Option<HeldAction>,
    saved: Option<Saved>,
}

/// The held results, shared by the run host and its service.
#[cfg(not(target_arch = "wasm32"))]
type Deferred = (Arc<dyn Runtime>, Weak<Mutex<Held>>);

#[derive(Default)]
pub(super) struct Held {
    next: u64,
    entries: Vec<Entry>,
    store: Option<Arc<dyn HeldStore>>,
    /// The bytes of every saved record, and of records being written.
    stored: u64,
    /// The highest record number in the store, used or set aside.
    last_record: u64,
    #[cfg(not(target_arch = "wasm32"))]
    deferred: Option<Deferred>,
    saving: usize,
    #[cfg(not(target_arch = "wasm32"))]
    large_queue: VecDeque<(u64, Arc<HeldResult>, Arc<dyn HeldStore>)>,
    #[cfg(not(target_arch = "wasm32"))]
    writer_active: bool,
}

pub(super) fn new(runtime: Arc<dyn Runtime>) -> Arc<Mutex<Held>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Arc::new_cyclic(|owner| Mutex::new(Held { deferred: Some((runtime, owner.clone())), ..Held::default() }))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = runtime;
        Arc::default()
    }
}
#[cfg(not(target_arch = "wasm32"))]
struct Saving {
    owner: Arc<Mutex<Held>>,
    done: bool,
}
#[cfg(not(target_arch = "wasm32"))]
impl Drop for Saving {
    fn drop(&mut self) {
        if !self.done {
            let mut held = lock(&self.owner);
            held.large_queue.clear();
            held.saving = 0;
            held.writer_active = false;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn save_queued(mut saving: Saving) {
    loop {
        let next = {
            let mut held = lock(&saving.owner);
            match held.large_queue.pop_front() {
                Some(next) => Some(next),
                None => {
                    held.writer_active = false;
                    saving.done = true;
                    None
                }
            }
        };
        let Some((id, result, store)) = next else { return };
        save_large(&saving.owner, id, &result, &store);
        let mut held = lock(&saving.owner);
        held.saving = held.saving.saturating_sub(1);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn save_large(held: &Arc<Mutex<Held>>, id: u64, result: &HeldResult, store: &Arc<dyn HeldStore>) {
    let Some(bytes) = result.record().to_bytes().ok() else { return };
    let Ok(length) = u64::try_from(bytes.len()) else { return };
    let reserved = {
        let mut held = lock(held);
        if !held.entries.iter().any(|entry| entry.id == id) || !held.store.as_ref().is_some_and(|current| Arc::ptr_eq(current, store)) {
            return;
        }
        held.reserve(length).map(|(_, saved)| saved)
    };
    let Some(saved) = reserved else { return };
    let written = store.write(saved.record, &bytes);
    let mut held = lock(held);
    if !held.store.as_ref().is_some_and(|current| Arc::ptr_eq(current, store)) {
        drop(held);
        if written.is_ok() {
            let _ = store.remove(saved.record);
        }
        return;
    }
    match written {
        Ok(()) => held.saved(id, store.as_ref(), saved),
        Err(_) => held.stored = held.stored.saturating_sub(saved.bytes),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Op {
    List,
    Retry,
    Place,
    Discard,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    op: Op,
    #[serde(default)]
    id: Option<u64>,
}

/// Holds `result` in `held`, saving it when there is a store and room. Never refuses: the bound is
/// kept by refusing new jobs instead. The record is encoded and written outside the lock, so a
/// large one doesn't stall the runner. A result its provider cut short, or some of whose files
/// stayed with the provider, says so in its reason, whatever else it is held for: the reason is all
/// that is shown, and all that is saved of it.
pub(super) fn hold(held: &Mutex<Held>, mut result: HeldResult) -> u64 {
    if result.completed.cut_short.is_some() {
        result.mark_cut_short();
    }
    for missing in [result.completed.cut_short.take(), result.completed.notice.take()].into_iter().flatten() {
        result.reason = format!("{}; {missing}", result.reason);
    }
    if result
        .completed
        .outputs
        .iter()
        .any(|output| matches!(output,nodecraft_providers::Output::Bytes{bytes,..} if bytes.len()>nodecraft_format::MAX_ASSET_BYTES))
    {
        let result = Arc::new(result);
        let mut held = lock(held);
        let id = held.push_shared(Arc::clone(&result));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let job = held.deferred.as_ref().and_then(|(runtime, owner)| Some((Arc::clone(runtime), owner.upgrade()?, Arc::clone(held.store.as_ref()?))));
            if let Some((runtime, owner, store)) = job {
                held.saving = held.saving.saturating_add(1);
                held.large_queue.push_back((id, result, store));
                let start = !held.writer_active;
                held.writer_active = true;
                drop(held);
                if start {
                    let saving = Saving { owner, done: false };
                    runtime.spawn(Box::pin(async move {
                        save_queued(saving);
                    }));
                }
            }
        }
        return id;
    }
    let bytes = lock(held).store.is_some().then(|| result.record().to_bytes().ok()).flatten();
    let (id, reserved) = {
        let mut held = lock(held);
        let reserved = bytes.as_ref().and_then(|bytes| held.reserve(u64::try_from(bytes.len()).ok()?));
        (held.push(result), reserved)
    };
    if let (Some(bytes), Some((store, saved))) = (bytes, reserved) {
        let written = store.write(saved.record, &bytes);
        let mut held = lock(held);
        match written {
            Ok(()) => held.saved(id, store.as_ref(), saved),
            Err(_) => held.stored = held.stored.saturating_sub(saved.bytes),
        }
    }
    id
}

impl Held {
    pub(super) fn is_saving(&self) -> bool {
        self.saving > 0
    }
    /// Whether new jobs must wait until a held result is dealt with.
    pub(super) fn is_full(&self) -> bool {
        self.entries.len() >= MAX_HELD
    }

    /// Holds `result` as a new entry, without saving it.
    fn push(&mut self, result: HeldResult) -> u64 {
        self.push_shared(Arc::new(result))
    }
    fn push_shared(&mut self, result: Arc<HeldResult>) -> u64 {
        self.next = self.next.saturating_add(1);
        self.entries.push(Entry { id: self.next, result, pending: None, saved: None });
        self.next
    }

    /// Reserves a record number and `size` bytes of the store for a new record, if it fits.
    fn reserve(&mut self, size: u64) -> Option<(Arc<dyn HeldStore>, Saved)> {
        let store = self.store.clone()?;
        if self.stored.checked_add(size)? > MAX_HELD_STORE_BYTES {
            return None;
        }
        let record = self.last_record.checked_add(1)?;
        self.last_record = record;
        self.stored = self.stored.saturating_add(size);
        Some((store, Saved { record, bytes: size }))
    }

    /// Removes entry `index` and its saved record. A record that can't be removed comes back
    /// after a restart, still held: placing or discarding it then never charges again.
    fn let_go(&mut self, index: usize) {
        if index >= self.entries.len() {
            return;
        }
        let entry = self.entries.remove(index);
        if let (Some(store), Some(saved)) = (&self.store, entry.saved) {
            let _ = store.remove(saved.record);
            self.stored = self.stored.saturating_sub(saved.bytes);
        }
    }

    /// Keeps held results in `store` from now on, holding again the results it has saved (as new
    /// entries, after any held already), up to [`MAX_HELD`] and the store's byte cap; the rest
    /// stay saved, and count against the cap, until a later launch. Records that can't be read
    /// are set aside, and ones from a newer NodeCraft left alone; the error says so, and the store
    /// is used anyway. A store that can't be listed isn't used, and a host opens only one.
    pub(super) fn open(&mut self, store: Box<dyn HeldStore>) -> Result<(), Error> {
        if self.store.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "held results are already kept in a store"));
        }
        let listing = store.list().map_err(|e| Error::new(e.kind, format!("held results won't be kept across restarts: {}", e.message)))?;
        self.last_record = self.last_record.max(listing.highest);
        self.stored = self.stored.saturating_add(listing.bytes);
        let mut problems: Vec<String> = Vec::new();
        let mut restored = 0u64;
        let mut waiting = listing.records.len();
        for (record, size) in listing.records {
            if self.is_full() || restored.saturating_add(size) > MAX_HELD_STORE_BYTES {
                continue;
            }
            match store.read(record).and_then(|bytes| HeldRecord::from_bytes(&bytes)) {
                Ok(result) => {
                    restored = restored.saturating_add(size);
                    waiting = waiting.saturating_sub(1);
                    let id = self.push(result.into());
                    if let Some(entry) = self.entries.last_mut().filter(|entry| entry.id == id) {
                        entry.saved = Some(Saved { record, bytes: size });
                    }
                }
                Err(error) if error.kind == ErrorKind::Unsupported => {
                    waiting = waiting.saturating_sub(1);
                    problems.push(format!("{} (left in place)", error.message));
                }
                Err(error) => {
                    waiting = waiting.saturating_sub(1);
                    self.stored = self.stored.saturating_sub(size);
                    problems.push(match store.set_aside(record) {
                        Ok(()) => format!("{} (set aside)", error.message),
                        Err(aside) => format!("{}; {}", error.message, aside.message),
                    });
                }
            }
        }
        self.store = Some(Arc::from(store));
        if waiting > 0 {
            problems.push(format!("{waiting} more are saved and come back at a later launch, once fewer than {MAX_HELD} are held"));
        }
        match problems.as_slice() {
            [] => Ok(()),
            _ => Err(Error::new(ErrorKind::InvalidInput, format!("some held results couldn't be restored: {}", problems.join("; ")))),
        }
    }

    /// Records that `saved` was written for entry `id`; if the entry was let go meanwhile, the
    /// record goes too.
    fn saved(&mut self, id: u64, store: &dyn HeldStore, saved: Saved) {
        match self.entries.iter_mut().find(|entry| entry.id == id) {
            Some(entry) => entry.saved = Some(saved),
            None => {
                let _ = store.remove(saved.record);
                self.stored = self.stored.saturating_sub(saved.bytes);
            }
        }
    }

    pub(super) fn views(&self) -> Vec<HeldView> {
        self.entries.iter().map(view).collect()
    }

    fn listing(&self) -> Value {
        json!({"held": self.views().iter().map(view_json).collect::<Vec<_>>(), "max": MAX_HELD})
    }

    /// The results waiting to be retried or placed, copied so they stay held until that works.
    pub(super) fn pending(&self) -> Vec<(u64, HeldAction, Arc<HeldResult>)> {
        self.entries.iter().filter_map(|e| e.pending.map(|action| (e.id, action, e.result.clone()))).collect()
    }

    /// Ends a retry or placement: drops the result when it worked, keeps it otherwise.
    pub(super) fn settle(&mut self, id: u64, worked: bool) {
        if worked {
            if let Some(index) = self.entries.iter().position(|e| e.id == id) {
                self.let_go(index);
            }
        } else if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            entry.pending = None;
        }
    }

    /// Answers a `run.held*` command's service request.
    pub(super) fn serve(&mut self, request: &Value) -> Result<Value, Error> {
        let request: Request = serde_json::from_value(request.clone()).map_err(|e| invalid(&format!("invalid held-results request: {e}")))?;
        if let Op::List = request.op {
            return Ok(self.listing());
        }
        let id = request.id.ok_or_else(|| invalid("`id` names the held result"))?;
        let index = self.entries.iter().position(|e| e.id == id).ok_or_else(|| Error::new(ErrorKind::NotFound, format!("no held result {id}")))?;
        let entry = self.entries.get_mut(index).ok_or_else(|| Error::new(ErrorKind::NotFound, format!("no held result {id}")))?;
        if entry.pending.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "this held result is already being retried or placed"));
        }
        match request.op {
            Op::Retry if entry.result.recipe.is_none() => {
                Err(Error::new(ErrorKind::Unsupported, "its step needs other jobs' results too, so it can only be put on the canvas or discarded"))
            }
            Op::Retry => {
                entry.pending = Some(HeldAction::Retry);
                Ok(json!({"id": id, "pending": "retry"}))
            }
            Op::Place => {
                entry.pending = Some(HeldAction::Place);
                Ok(json!({"id": id, "pending": "place"}))
            }
            Op::Discard => {
                self.let_go(index);
                Ok(json!({"id": id, "discarded": true}))
            }
            Op::List => Ok(self.listing()),
        }
    }
}

fn view(e: &Entry) -> HeldView {
    let r = &e.result;
    HeldView {
        id: e.id,
        canvas: r.canvas,
        node: r.node,
        provider: r.provider.clone(),
        model: r.model.clone(),
        reason: r.reason.clone(),
        outputs: r.completed.outputs.len(),
        retry: r.recipe.is_some(),
        pending: e.pending,
        saved: e.saved.is_some(),
    }
}

fn view_json(v: &HeldView) -> Value {
    let pending = v.pending.map(|p| match p {
        HeldAction::Retry => "retry",
        HeldAction::Place => "place",
    });
    json!({"id": v.id, "canvas": v.canvas, "node": v.node, "provider": v.provider, "model": v.model, "reason": v.reason,
        "outputs": v.outputs, "retry": v.retry, "pending": pending, "saved": v.saved})
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

/// Registers [`HELD_SERVICE`] over `held`.
pub(super) fn register(held: &Arc<Mutex<Held>>, services: &mut crate::commands::Services) -> Result<(), Error> {
    let held = Arc::clone(held);
    services.register(HELD_SERVICE, move |request| lock(&held).serve(request))
}

/// One route per modality, so any output converts, each to the port named for its modality.
pub(super) fn every_modality() -> Vec<GenerateOutput> {
    [Modality::Text, Modality::Image, Modality::Video, Modality::Audio, Modality::Mesh, Modality::Document, Modality::Style]
        .into_iter()
        .map(|modality| GenerateOutput { port: modality_port(modality).to_owned(), modality, style_family: None })
        .collect()
}

fn modality_port(modality: Modality) -> &'static str {
    match modality {
        Modality::Text => "text",
        Modality::Image => "image",
        Modality::Video => "video",
        Modality::Audio => "audio",
        Modality::Mesh => "mesh",
        Modality::Document => "document",
        Modality::Style => "style",
    }
}

/// Puts a held result's outputs on its canvas, in order, as source nodes stacked to the right of
/// its node: one `canvas.paste`, so one undo step.
pub(super) fn place_prepared(session: &mut Session, result: &HeldResult, prepared: Option<Result<super::assets::Prepared, String>>) -> Result<(), String> {
    if session.document().id() != result.project {
        return Err("its project isn't open".into());
    }
    let canvas = session.document().canvases().get(&result.canvas).ok_or("its canvas is gone")?;
    let origin = canvas.nodes().get(&result.node).map_or(Position::default(), |n| n.pos);
    let routes = every_modality();
    let mut prepared = super::assets::ready(&routes, &result.completed, prepared)?;
    let outputs = prepared.take_outputs();
    let mut nodes: Vec<Node> = Vec::new();
    nodes.try_reserve_exact(outputs.len()).map_err(|_| "too many outputs to place")?;
    for (index, (port, value)) in outputs.into_iter().enumerate() {
        let modality = routes.iter().find(|r| r.port == port).map(|r| r.modality).ok_or("an output has no modality")?;
        let (kind, parameter) = source_kind(modality).map_err(|e| e.message)?;
        let supplied: ParamValues = [(parameter.to_owned(), value)].into_iter().collect();
        let id = fresh_node(session, &nodes)?;
        let mut node = session.kinds().get(kind).and_then(|k| k.instantiate_instance(id, BTreeMap::new(), &supplied)).map_err(|e| e.message)?;
        let row = u16::try_from(index).map_or(f32::from(u16::MAX), f32::from);
        node.pos = Position { x: origin.x + PLACE_OFFSET.0, y: origin.y + row * PLACE_OFFSET.1 };
        nodes.push(node);
    }
    prepared.adopt(session)?;
    let params = json!({"canvas": result.canvas, "nodes": nodes});
    session.dispatch("canvas.paste", &params).map(|_| ()).map_err(|e| e.message)
}

/// A node id no canvas uses and none of `taken` has.
fn fresh_node(session: &Session, taken: &[Node]) -> Result<NodeId, String> {
    for _ in 0..8 {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| "node id entropy is unavailable")?;
        let id = NodeId::from_bytes(bytes);
        let used = session.document().canvases().values().any(|c| c.nodes().contains_key(&id)) || taken.iter().any(|n| n.id == id);
        if !used {
            return Ok(id);
        }
    }
    Err("couldn't allocate a node id".into())
}
