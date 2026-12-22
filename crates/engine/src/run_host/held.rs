//! Paid results a run couldn't keep (#369). When a finished model job's result can't be converted,
//! imported, fitted to its node's ports or recorded, the exact result the provider returned is
//! held here instead of being dropped, with what its step needed. A person (or agent) then
//! retries recording it, puts its outputs on the canvas as source nodes, or discards it; none of
//! these calls the provider again or charges again. A fanned or multi-job step's results are held
//! as one, outputs in job order, and can only be placed or discarded (#611).
//!
//! With a store ([`crate::run_host::RunHost::open_held`], #614) each held result is also saved as
//! one record, removed once it is placed, recorded or discarded, so it survives a restart; one
//! that doesn't fit the store's byte cap, or can't be written, is held in memory only and says so.
//! Without a store, held results are lost when NodeCraft quits. At most [`MAX_HELD`] are held:
//! once that many wait, every new job is refused before it is sent (see the run host's
//! write-ahead), so a full store never drops a result. Jobs already in flight may still add theirs.
//!
//! A job of a step that isn't done yet (a batch, several variations, a technique) has its result
//! saved too, as a spare: a record nobody sees that goes once the step is recorded, and is held
//! at the next launch if NodeCraft stopped first. Its provider handle stays in the run journal
//! until the spare is written.
use super::lock;
use crate::Session;
use crate::held_cmds::{HELD_SERVICE, MAX_HELD};
use crate::held_store::{HeldPart, HeldRecord, HeldStore, MAX_HELD_STORE_BYTES};
use crate::history_cmds::source_kind;
use nodecraft_exec::driver::Runtime;
use nodecraft_exec::run::ResumeRecipe;
use nodecraft_exec::scheduler::JobId;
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

/// Why a spare is held at the next launch.
pub(super) const INTERRUPTED: &str = "NodeCraft stopped before the rest of its step finished";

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

/// A held result with its outputs, for a headless host, whose caller keeps them itself
/// ([`crate::run_host::RunHost::held_outputs`]).
#[derive(Clone, Debug, PartialEq)]
pub struct HeldOutputs {
    pub id: u64,
    pub canvas: CanvasId,
    pub node: NodeId,
    pub provider: String,
    pub model: String,
    /// Why they aren't on their card.
    pub reason: String,
    /// What the provider returned, in job order.
    pub outputs: Vec<nodecraft_providers::Output>,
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
    /// The step it is one job's part of, while it is a spare.
    pub(super) part: Option<HeldPart>,
    /// The keys the provider got for the jobs it came from.
    pub(super) sent: Vec<String>,
}

impl HeldResult {
    /// Adds another job's result of the same step after this one's: held as one, it can only be
    /// placed or discarded.
    pub(super) fn merge(&mut self, other: HeldResult) {
        self.recipe = None;
        self.completed.usage = nodecraft_providers::Usage::default();
        self.completed.outputs.extend(other.completed.outputs);
        self.sent.extend(other.sent);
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
            part: self.part.clone(),
            sent: self.sent.clone(),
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
            part: r.part,
            sent: r.sent,
        }
    }
}

/// A saved record: its number in the store, and its size.
#[derive(Clone, Copy)]
struct Saved {
    record: u64,
    bytes: u64,
}

/// One saved job of a step: its number, its result and its record.
type Part = (u64, HeldResult, Saved);

struct Entry {
    id: u64,
    result: Arc<HeldResult>,
    pending: Option<HeldAction>,
    /// Its records: one, or one per job for a step whose spares came back at launch.
    saved: Vec<Saved>,
    /// The spares of the jobs it was put together from, kept until it has a record of its own.
    spares: Vec<SpareKey>,
}

/// A job, by its run's number and its own.
pub(super) type SpareKey = (u64, JobId);

/// Where a spare's record is.
enum Spare {
    /// Waiting to be written, or being written.
    Writing,
    Saved(Saved),
    /// It couldn't be written, or there is no store: it is in memory only.
    Unsaved,
}

/// What a record is written for.
#[derive(Clone, Copy)]
enum For {
    Entry(u64),
    Spare(SpareKey),
}

/// The held results, shared by the run host and its service.
#[cfg(not(target_arch = "wasm32"))]
type Deferred = (Arc<dyn Runtime>, Weak<Mutex<Held>>);

#[derive(Default)]
pub(super) struct Held {
    next: u64,
    entries: Vec<Entry>,
    spares: BTreeMap<SpareKey, Spare>,
    store: Option<Arc<dyn HeldStore>>,
    /// The bytes of every saved record, and of records being written.
    stored: u64,
    /// The highest record number in the store, used or set aside.
    last_record: u64,
    #[cfg(not(target_arch = "wasm32"))]
    deferred: Option<Deferred>,
    saving: usize,
    #[cfg(not(target_arch = "wasm32"))]
    queue: VecDeque<(For, Arc<HeldResult>, Arc<dyn HeldStore>)>,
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
            held.queue.clear();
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
            match held.queue.pop_front() {
                Some(next) => Some(next),
                None => {
                    held.writer_active = false;
                    saving.done = true;
                    None
                }
            }
        };
        let Some((what, result, store)) = next else { return };
        write_record(&saving.owner, what, &result, &store);
        let mut held = lock(&saving.owner);
        held.saving = held.saving.saturating_sub(1);
    }
}

/// Writes `result`'s record for `what`, unless it was let go meanwhile. The record is encoded and
/// written outside the lock.
#[cfg(not(target_arch = "wasm32"))]
fn write_record(held: &Mutex<Held>, what: For, result: &HeldResult, store: &Arc<dyn HeldStore>) {
    let bytes = result.record().to_bytes().ok().and_then(|bytes| Some((u64::try_from(bytes.len()).ok()?, bytes)));
    let reserved = {
        let mut held = lock(held);
        if !held.wants(what) || !held.store.as_ref().is_some_and(|current| Arc::ptr_eq(current, store)) {
            return;
        }
        let reserved = bytes.and_then(|(length, bytes)| held.reserve(length).map(|(_, saved)| (saved, bytes)));
        if reserved.is_none() {
            held.unsaved(what);
        }
        reserved
    };
    let Some((saved, bytes)) = reserved else { return };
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
        Ok(()) => held.saved(what, store.as_ref(), saved),
        Err(_) => {
            held.stored = held.stored.saturating_sub(saved.bytes);
            held.unsaved(what);
        }
    }
}

/// Has `result`'s record written on the host's runtime, after those already waiting. False when
/// there is nowhere to write it or nothing to write it with.
#[cfg(not(target_arch = "wasm32"))]
fn write_later(held: &Mutex<Held>, what: For, result: Arc<HeldResult>) -> bool {
    let mut locked = lock(held);
    let job = locked.deferred.as_ref().and_then(|(runtime, owner)| Some((Arc::clone(runtime), owner.upgrade()?, Arc::clone(locked.store.as_ref()?))));
    let Some((runtime, owner, store)) = job else { return false };
    locked.saving = locked.saving.saturating_add(1);
    locked.queue.push_back((what, result, store));
    let start = !locked.writer_active;
    locked.writer_active = true;
    drop(locked);
    if start {
        let saving = Saving { owner, done: false };
        runtime.spawn(Box::pin(async move {
            save_queued(saving);
        }));
    }
    true
}

/// Saves `result`, a finished job's of a step that isn't done yet, so a quit or a crash before
/// the step ends doesn't lose it. Never listed; [`Held::drop_spares`] lets it go.
pub(super) fn spare(held: &Mutex<Held>, key: SpareKey, result: HeldResult) {
    {
        let mut held = lock(held);
        if held.spares.contains_key(&key) {
            return;
        }
        held.spares.insert(key, Spare::Writing);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if write_later(held, For::Spare(key), Arc::new(result)) {
        return;
    }
    #[cfg(target_arch = "wasm32")]
    drop(result);
    lock(held).unsaved(For::Spare(key));
}

/// Writes here and now every record still waiting: the host is quitting, and its runtime with it.
pub(super) fn flush(held: &Mutex<Held>) {
    #[cfg(not(target_arch = "wasm32"))]
    loop {
        let next = lock(held).queue.pop_front();
        let Some((what, result, store)) = next else { return };
        write_record(held, what, &result, &store);
        let mut held = lock(held);
        held.saving = held.saving.saturating_sub(1);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = held;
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
/// large one doesn't stall the runner.
pub(super) fn hold(held: &Mutex<Held>, result: HeldResult) -> u64 {
    hold_spared(held, result, Vec::new())
}

/// [`hold`]s a result put together from the jobs of `spares`, whose records go once it has its
/// own: whatever happens in between, the result is on disk once at least.
pub(super) fn hold_spared(held: &Mutex<Held>, result: HeldResult, spares: Vec<SpareKey>) -> u64 {
    if result
        .completed
        .outputs
        .iter()
        .any(|output| matches!(output,nodecraft_providers::Output::Bytes{bytes,..} if bytes.len()>nodecraft_format::MAX_ASSET_BYTES))
    {
        let result = Arc::new(result);
        let id = lock(held).push(Arc::clone(&result), spares);
        #[cfg(not(target_arch = "wasm32"))]
        write_later(held, For::Entry(id), result);
        return id;
    }
    let bytes = lock(held).store.is_some().then(|| result.record().to_bytes().ok()).flatten();
    let (id, reserved) = {
        let mut held = lock(held);
        let reserved = bytes.as_ref().and_then(|bytes| held.reserve(u64::try_from(bytes.len()).ok()?));
        (held.push(Arc::new(result), spares), reserved)
    };
    if let (Some(bytes), Some((store, saved))) = (bytes, reserved) {
        let written = store.write(saved.record, &bytes);
        let mut held = lock(held);
        match written {
            Ok(()) => held.saved(For::Entry(id), store.as_ref(), saved),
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
    fn push(&mut self, result: Arc<HeldResult>, spares: Vec<SpareKey>) -> u64 {
        self.next = self.next.saturating_add(1);
        self.entries.push(Entry { id: self.next, result, pending: None, saved: Vec::new(), spares });
        self.next
    }

    /// Whether `key` has a spare, written or not.
    pub(super) fn has_spare(&self, key: SpareKey) -> bool {
        self.spares.contains_key(&key)
    }

    /// Whether `key`'s spare isn't on disk (yet, or at all): its provider's handle is then the
    /// only thing a restart could fetch the result with.
    pub(super) fn needs_handle(&self, key: SpareKey) -> bool {
        matches!(self.spares.get(&key), Some(Spare::Writing | Spare::Unsaved))
    }

    /// Lets go of the spares of `keys`, with their records: their step was recorded, or is held
    /// under a record of its own.
    pub(super) fn drop_spares(&mut self, keys: &[SpareKey]) {
        for key in keys {
            // One still being written is removed once it is ([`Self::saved`]).
            if let Some(Spare::Saved(saved)) = self.spares.remove(key) {
                self.remove_record(saved);
            }
        }
    }

    fn remove_record(&mut self, saved: Saved) {
        if let Some(store) = &self.store {
            let _ = store.remove(saved.record);
            self.stored = self.stored.saturating_sub(saved.bytes);
        }
    }

    /// Whether a record is still to be written for `what`.
    #[cfg(not(target_arch = "wasm32"))]
    fn wants(&self, what: For) -> bool {
        match what {
            For::Entry(id) => self.entries.iter().any(|entry| entry.id == id),
            For::Spare(key) => self.spares.contains_key(&key),
        }
    }

    fn unsaved(&mut self, what: For) {
        if let For::Spare(key) = what
            && let Some(spare) = self.spares.get_mut(&key)
        {
            *spare = Spare::Unsaved;
        }
    }

    /// Whether the result of the job sent to `provider` under `key` is held.
    pub(super) fn holds(&self, provider: &str, key: &str) -> bool {
        self.entries.iter().any(|e| e.result.provider == provider && e.result.sent.iter().any(|sent| sent == key))
    }

    /// Lets go of what is held of the job sent to `provider` under `key` alone: it was recorded.
    pub(super) fn recorded(&mut self, provider: &str, key: &str) {
        while let Some(index) = self.entries.iter().position(|e| e.result.provider == provider && e.result.sent.iter().map(String::as_str).eq([key])) {
            self.let_go(index);
        }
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
        for saved in entry.saved {
            self.remove_record(saved);
        }
        self.drop_spares(&entry.spares);
    }

    /// Keeps held results in `store` from now on, holding again the results it has saved (as new
    /// entries, after any held already; the spares of one step as one, in job order), up to [`MAX_HELD`] and the store's byte cap; the rest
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
        // A step's spares, put back together below.
        let mut steps: BTreeMap<(String, NodeId), Vec<Part>> = BTreeMap::new();
        for (record, size) in listing.records {
            let full = self.entries.len().saturating_add(steps.len()) >= MAX_HELD;
            if (full && steps.is_empty()) || restored.saturating_add(size) > MAX_HELD_STORE_BYTES {
                continue;
            }
            match store.read(record).and_then(|bytes| HeldRecord::from_bytes(&bytes)) {
                Ok(result) => {
                    let result = HeldResult::from(result);
                    let saved = Saved { record, bytes: size };
                    // A result that can be recorded alone (a variation's) is held alone.
                    let step = result.part.as_ref().filter(|_| result.recipe.is_none()).map(|part| ((part.run.clone(), part.step), part.job));
                    if full && !step.as_ref().is_some_and(|(step, _)| steps.contains_key(step)) {
                        continue;
                    }
                    restored = restored.saturating_add(size);
                    waiting = waiting.saturating_sub(1);
                    match step {
                        Some((step, job)) => steps.entry(step).or_default().push((job, result, saved)),
                        None => self.restore(result, vec![saved]),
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
        for (_, mut parts) in steps {
            parts.sort_by_key(|(job, ..)| *job);
            let mut whole: Option<(HeldResult, Vec<Saved>)> = None;
            for (_, result, saved) in parts {
                match &mut whole {
                    None => whole = Some((result, vec![saved])),
                    Some((whole, records)) => {
                        whole.merge(result);
                        records.push(saved);
                    }
                }
            }
            if let Some((result, records)) = whole {
                self.restore(result, records);
            }
        }
        if waiting > 0 {
            problems.push(format!("{waiting} more are saved and come back at a later launch, once fewer than {MAX_HELD} are held"));
        }
        match problems.as_slice() {
            [] => Ok(()),
            _ => Err(Error::new(ErrorKind::InvalidInput, format!("some held results couldn't be restored: {}", problems.join("; ")))),
        }
    }

    fn restore(&mut self, result: HeldResult, saved: Vec<Saved>) {
        let id = self.push(Arc::new(result), Vec::new());
        if let Some(entry) = self.entries.last_mut().filter(|entry| entry.id == id) {
            entry.saved = saved;
        }
    }

    /// Records that `saved` was written for `what`; if that was let go meanwhile, the record goes
    /// too. An entry with a record of its own needs its jobs' spares no longer.
    fn saved(&mut self, what: For, store: &dyn HeldStore, saved: Saved) {
        let spares = match what {
            For::Entry(id) => self.entries.iter_mut().find(|entry| entry.id == id).map(|entry| {
                entry.saved = vec![saved];
                std::mem::take(&mut entry.spares)
            }),
            For::Spare(key) => self.spares.get_mut(&key).map(|spare| {
                *spare = Spare::Saved(saved);
                Vec::new()
            }),
        };
        match spares {
            Some(spares) => self.drop_spares(&spares),
            None => {
                let _ = store.remove(saved.record);
                self.stored = self.stored.saturating_sub(saved.bytes);
            }
        }
    }

    /// What the queue panel shows of `e`.
    fn view(&self, e: &Entry) -> HeldView {
        let r = &e.result;
        let spared = !e.spares.is_empty() && e.spares.iter().all(|key| matches!(self.spares.get(key), Some(Spare::Saved(_))));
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
            saved: !e.saved.is_empty() || spared,
        }
    }

    pub(super) fn views(&self) -> Vec<HeldView> {
        self.entries.iter().map(|e| self.view(e)).collect()
    }

    pub(super) fn outputs(&self) -> Vec<HeldOutputs> {
        let outputs = |e: &Entry| HeldOutputs {
            id: e.id,
            canvas: e.result.canvas,
            node: e.result.node,
            provider: e.result.provider.clone(),
            model: e.result.model.clone(),
            reason: e.result.reason.clone(),
            outputs: e.result.completed.outputs.clone(),
        };
        self.entries.iter().map(outputs).collect()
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
