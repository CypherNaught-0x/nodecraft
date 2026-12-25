//! Paid results a run couldn't keep (#369). When a finished model job's result can't be converted,
//! imported, fitted to its node's ports or recorded, the exact result the provider returned is
//! held here instead of being dropped, with what its step needed. A person (or agent) then
//! retries recording it, puts its outputs on the canvas as source nodes, or discards it; none of
//! these calls the provider again or charges again. A multi-job step's results are held as one,
//! outputs in job order, and can only be placed or discarded (#611). So are a batch's, but where one
//! job made each item they can be retried: they go into a partial result of the card (#1239).
//!
//! A result its provider cut short (part of a long reading, say) is held the same way, so it is
//! kept without passing for a whole one.
//!
//! With a store ([`crate::run_host::RunHost::open_held`], #614) each held result is also saved as
//! one record, removed once it is placed, recorded or discarded, so it survives a restart; one
//! that doesn't fit the store's byte cap, or can't be written, is held in memory only and says so.
//! Without a store, held results are lost when NodeCraft quits. At most [`MAX_HELD`] are held:
//! once that many wait, every new job that costs something is refused before it is sent (see the run
//! host's write-ahead), so a full store never drops a result; free jobs go on until that many free
//! results wait. Jobs already in flight may still add theirs.
//!
//! A job of a step that isn't done yet (a batch, several variations, a technique) has its result
//! saved too, as a spare: a record nobody sees that goes once the step is recorded, and is held
//! at the next launch if NodeCraft stopped first; the host then puts it on its card by itself where
//! it can ([`Held::put_back`]). Its provider handle stays in the run journal
//! until the spare is written. Spares take at most half of the store, those of free work at most
//! a quarter, so that a result with nothing else to fetch it by finds room. One that finds none is
//! saved as soon as there is some, or when the host quits.
use super::lock;
use crate::Session;
use crate::held_cmds::{HELD_SERVICE, MAX_HELD};
use crate::held_store::{HeldItem, HeldJob, HeldPart, HeldRecord, HeldStore, MAX_HELD_STORE_BYTES};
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

mod reuse;
pub(super) use reuse::Wanted;

/// How far right of its node a placed result goes, and how far apart placed results stack on a compact canvas.
const PLACE_OFFSET: (f32, f32) = (360.0, crate::card_layout_cmds::LOW_SOURCE_STEP);

/// Why a spare is held at the next launch.
pub(super) const INTERRUPTED: &str = "NodeCraft stopped before the rest of its step finished";

/// Bytes of notices after which a held step doesn't add those of its other jobs: it may have
/// thousands.
const MAX_JOINED_NOTICES: usize = 1000;

/// Most of a held batch put on its card in one go ([`weight`]), well within what one result may be.
const MAX_AT_ONCE: usize = 64 * 1024 * 1024;

/// What converting `output` takes of [`MAX_AT_ONCE`]: text is allowed far less than media.
fn weight(output: &nodecraft_providers::Output) -> usize {
    match output {
        nodecraft_providers::Output::Text(text) => text.len().saturating_mul(256),
        nodecraft_providers::Output::Bytes { bytes, .. } => bytes.len(),
        nodecraft_providers::Output::Url { .. } => 0,
    }
}

/// Adds `more` to what is `said`, once, while that isn't too long.
fn join(said: &mut Option<String>, more: Option<String>, between: &str) {
    *said = match (said.take(), more) {
        (Some(said), Some(more)) if said.len() < MAX_JOINED_NOTICES && !said.contains(&more) => Some(format!("{said}{between}{more}")),
        (said, more) => said.or(more),
    };
}

/// [`join`] for what each result lacks. Two that say the same lack something each (a file that stayed with
/// the provider, the end of a speech), so how many said it is told beside it.
fn join_lacks(said: &mut Option<String>, more: Option<String>, between: &str) {
    let (Some(text), Some(more)) = (said.as_mut(), more.as_deref()) else { return join(said, more, between) };
    let (more, times) = counted(more);
    let Some(at) = text.find(more) else { return join(said, Some(times_said(more, times)), between) };
    let (before, rest) = text.split_at(at);
    let rest = rest.strip_prefix(more).unwrap_or_default();
    // Not the start of a longer one, which says something else.
    if !(before.is_empty() || before.ends_with(between)) || !(rest.is_empty() || rest.starts_with(between) || rest.starts_with(" (")) {
        if text.len() < MAX_JOINED_NOTICES {
            *text = format!("{text}{between}{}", times_said(more, times));
        }
        return;
    }
    let (first, rest) =
        rest.strip_prefix(" (").and_then(|count| count.split_once(TIMES)).and_then(|(count, rest)| Some((count.parse().ok()?, rest))).unwrap_or((1, rest));
    *text = format!("{before}{}{rest}", times_said(more, u32::saturating_add(first, times)));
}

/// Follows how many results say the same.
const TIMES: &str = " times)";

fn times_said(notice: &str, times: u32) -> String {
    if times > 1 { format!("{notice} ({times}{TIMES}") } else { notice.to_owned() }
}

/// A notice without how many results say it, and that number.
fn counted(notice: &str) -> (&str, u32) {
    let ended = notice.strip_suffix(TIMES).and_then(|notice| notice.rsplit_once(" ("));
    ended.and_then(|(notice, times)| Some((notice, times.parse().ok()?))).unwrap_or((notice, 1))
}

/// What a held result is waiting to have done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldAction {
    Retry,
    Place,
    /// A run of its card has it, and uses it instead of paying for it again.
    Use,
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
    /// Whether its jobs cost something, or may have.
    pub paid: bool,
    /// The next run of its card uses it instead of buying it again, if that asks for the same.
    pub reuse: bool,
    /// The batch items it was made for, counted from 0, where it is part of some.
    pub items: Vec<u32>,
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
    /// Whether its jobs cost something, or may have.
    pub paid: bool,
}

/// A model's result and what recording or placing it needs.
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
    /// `None` when its step needs other jobs' results too: unless it has `items`, it can only be
    /// placed or discarded.
    pub(super) recipe: Option<ResumeRecipe>,
    /// For the results of several items of one batch: what recording each needs, in output order.
    pub(super) items: Vec<HeldItem>,
    /// The step it is one job's part of, while it is a spare.
    pub(super) part: Option<HeldPart>,
    /// The keys the provider got for the jobs it came from.
    pub(super) sent: Vec<String>,
    /// All of those jobs were free.
    pub(super) free: bool,
    /// For what a card inside a technique made: those jobs one by one, in output order, so that a
    /// later run can take them up ([`Held::lend`]). None when which outputs are whose isn't known.
    pub(super) jobs: Vec<HeldJob>,
}

impl HeldResult {
    /// Adds another job's result of the same step after this one's. Held as one, they can be
    /// recorded only when each is an item of the same batch.
    pub(super) fn merge(&mut self, mut other: HeldResult) {
        // Each item keeps its own word on being cut short.
        for result in [&mut *self, &mut other] {
            if result.completed.cut_short.is_some() {
                result.mark_cut_short();
            }
        }
        let (mut items, more) = (self.take_items(), other.take_items());
        let batch = |items: &[HeldItem]| items.first().map(|item| (item.recipe.generation, item.recipe.node));
        if batch(&items).is_some() && batch(&items) == batch(&more) {
            items.extend(more);
            self.items = items;
        }
        self.recipe = None;
        if self.jobs.is_empty() || other.jobs.is_empty() {
            self.jobs.clear();
        } else {
            self.jobs.append(&mut other.jobs);
        }
        self.completed.usage = nodecraft_providers::Usage::default();
        self.completed.outputs.extend(other.completed.outputs);
        // What one job's result lacks is as missing as what another's does.
        join_lacks(&mut self.completed.cut_short, other.completed.cut_short, "; ");
        join_lacks(&mut self.completed.notice, other.completed.notice, ". ");
        // A spare's reason says what it lacks after why it is held, which is the same for all.
        let spare = other.reason.strip_prefix(INTERRUPTED);
        let lacks = spare.unwrap_or(&other.reason).trim_start_matches("; ").to_owned();
        let mut reason = Some(std::mem::take(&mut self.reason)).filter(|reason| !reason.is_empty());
        let lacks = Some(lacks).filter(|lacks| !lacks.is_empty());
        if spare.is_some() {
            join_lacks(&mut reason, lacks, "; ")
        } else {
            join(&mut reason, lacks, "; ")
        }
        self.reason = reason.unwrap_or_default();
        self.sent.extend(other.sent);
        self.free &= other.free;
    }

    /// The batch items it is made of; none for anything else.
    pub(super) fn batch_items(&self) -> Vec<HeldItem> {
        match &self.recipe {
            Some(recipe) if self.items.is_empty() && recipe.item.is_some() => vec![HeldItem {
                recipe: recipe.clone(),
                outputs: u32::try_from(self.completed.outputs.len()).unwrap_or(u32::MAX),
                billable_units: self.completed.usage.billable_units,
                execution_ms: self.completed.usage.execution_ms,
            }],
            _ => self.items.clone(),
        }
    }

    fn take_items(&mut self) -> Vec<HeldItem> {
        let items = self.batch_items();
        self.items = Vec::new();
        items
    }

    /// Whether recording it can be tried.
    fn can_retry(&self) -> bool {
        self.recipe.is_some() || !self.items.is_empty()
    }

    /// Whether nothing but NodeCraft stopping keeps it here. Otherwise its reason says what it lacks,
    /// and a person decides about it.
    fn is_whole(&self) -> bool {
        self.reason == INTERRUPTED
    }

    /// The first of its batch items, as many as are taken in at once, as a result of their own, and
    /// how many they are. Everything for a result that isn't of several items.
    fn first_items(&self) -> (HeldResult, usize) {
        let mut size = 0usize;
        let mut outputs = 0usize;
        let mut taken = 0usize;
        for item in &self.items {
            let end = outputs.saturating_add(usize::try_from(item.outputs).unwrap_or(usize::MAX));
            let of_item = self.completed.outputs.get(outputs..end).unwrap_or_default().iter().map(weight).fold(0, usize::saturating_add);
            if taken > 0 && size.saturating_add(of_item) > MAX_AT_ONCE {
                break;
            }
            (size, outputs, taken) = (size.saturating_add(of_item), end, taken.saturating_add(1));
        }
        if taken == self.items.len() {
            return (self.clone(), taken);
        }
        let mut first = self.clone();
        if first.sent.len() == first.items.len() {
            first.sent.truncate(taken);
        }
        if first.jobs.len() == first.items.len() {
            first.jobs.truncate(taken);
        } else {
            first.jobs.clear();
        }
        first.items.truncate(taken);
        first.completed.outputs.truncate(outputs);
        (first, taken)
    }

    /// Lets go of its first `count` items, which are on their card.
    fn without_items(&self, count: usize) -> HeldResult {
        let mut rest = self.clone();
        let outputs = self.items.iter().take(count).map(|item| usize::try_from(item.outputs).unwrap_or(usize::MAX)).fold(0, usize::saturating_add);
        if rest.sent.len() == rest.items.len() {
            rest.sent.drain(..count.min(rest.sent.len()));
        }
        if rest.jobs.len() == rest.items.len() {
            rest.jobs.drain(..count.min(rest.jobs.len()));
        } else {
            rest.jobs.clear();
        }
        rest.items.drain(..count.min(rest.items.len()));
        rest.completed.outputs.drain(..outputs.min(rest.completed.outputs.len()));
        rest
    }

    /// Its record's bytes. What recording a large batch needs may not fit: the results matter more.
    fn encode(&self) -> Option<Vec<u8>> {
        let mut record = self.record();
        record.to_bytes().ok().or_else(|| {
            record.items.clear();
            record.jobs.clear();
            record.to_bytes().ok()
        })
    }

    /// Moves what its provider didn't deliver into its reason, whatever else that says: the reason
    /// is all that is shown, and all that is saved of it.
    fn say_what_is_missing(&mut self) {
        if self.completed.cut_short.is_some() {
            self.mark_cut_short();
        }
        for missing in [self.completed.cut_short.take(), self.completed.notice.take()].into_iter().flatten() {
            if !self.reason.contains(&missing) {
                self.reason = format!("{}; {missing}", self.reason);
            }
        }
    }

    /// Its provider cut it short: kept with its settings, which a later retry records.
    /// No run takes it up by itself: a person decides about what is incomplete.
    pub(super) fn mark_cut_short(&mut self) {
        if let Some(recipe) = &mut self.recipe {
            recipe.cut_short();
        }
        self.jobs.iter_mut().for_each(|job| job.asked = None);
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
            items: self.items.clone(),
            part: self.part.clone(),
            sent: self.sent.clone(),
            free: self.free,
            jobs: self.jobs.clone(),
        }
    }
}

impl From<HeldRecord> for HeldResult {
    fn from(r: HeldRecord) -> Self {
        let mut result = Self {
            project: r.project,
            canvas: r.canvas,
            node: r.node,
            provider: r.provider,
            model: r.model,
            reason: r.reason,
            completed: r.completed,
            routes: r.routes,
            recipe: r.recipe,
            items: r.items,
            part: r.part,
            sent: r.sent,
            free: r.free,
            jobs: r.jobs,
        };
        result.check_jobs();
        result
    }
}

/// A saved record: its number in the store, its size, and the room it was given.
#[derive(Clone, Copy)]
struct Saved {
    record: u64,
    bytes: u64,
    room: Room,
}

/// How much of the store a record may take.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Room {
    /// Whatever is left: the only copy of something paid for.
    All,
    /// A spare's share: its job cost something, but its provider can be asked for it again.
    Half,
    /// A free job's spare.
    Quarter,
}

impl Room {
    /// For the spare of a job that was `paid` for, with a `handle` to ask its provider by or not.
    pub(super) fn of_spare(paid: bool, handle: bool) -> Self {
        match (paid, handle) {
            (true, false) => Self::All,
            (true, true) => Self::Half,
            (false, _) => Self::Quarter,
        }
    }
}

/// One saved job of a step: its number, its result and its record.
type Part = (u64, HeldResult, Saved);

/// A retry or placement to carry out.
pub(super) struct Pending {
    pub(super) id: u64,
    pub(super) action: HeldAction,
    pub(super) result: Arc<HeldResult>,
    /// How many of a held batch's items `result` is; 0 when it is all there is.
    items: usize,
    /// Nobody asked for it: that it can't be done isn't news.
    pub(super) quiet: bool,
}

struct Entry {
    id: u64,
    result: Arc<HeldResult>,
    pending: Option<HeldAction>,
    /// It was saved when NodeCraft stopped, and hasn't been tried on its card yet: the host does that
    /// by itself, and says nothing if it can't be.
    back: bool,
    /// Its record is being written, or waits to be.
    writing: bool,
    /// Its records: one, or one per job for a step whose spares came back at launch.
    saved: Vec<Saved>,
    /// The spares of the jobs it was put together from, kept until it has a record of its own.
    spares: Vec<SpareKey>,
    /// Its record isn't what it is any more, and is to be written again.
    stale: bool,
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
    Spare(SpareKey, #[cfg(not(target_arch = "wasm32"))] Room),
}

#[cfg(not(target_arch = "wasm32"))]
impl For {
    fn room(self) -> Room {
        match self {
            Self::Entry(_) => Room::All,
            Self::Spare(_, room) => room,
        }
    }
}

/// The held results, shared by the run host and its service.
#[cfg(not(target_arch = "wasm32"))]
type Deferred = (Arc<dyn Runtime>, Weak<Mutex<Held>>);

#[derive(Default)]
pub(super) struct Held {
    next: u64,
    entries: Vec<Entry>,
    spares: BTreeMap<SpareKey, Spare>,
    /// What running jobs have of `entries`.
    loans: BTreeMap<SpareKey, reuse::Loan>,
    store: Option<Arc<dyn HeldStore>>,
    /// The bytes of every saved record, and of records being written.
    stored: u64,
    /// The part of `stored` that has only a share of it.
    spared: u64,
    /// A record was removed since the results that found no room were last tried.
    freed: bool,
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
            held.entries.iter_mut().for_each(|entry| entry.writing = false);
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
    let bytes = result.encode().and_then(|bytes| Some((u64::try_from(bytes.len()).ok()?, bytes)));
    let reserved = {
        let mut held = lock(held);
        if !held.wants(what) || !held.store.as_ref().is_some_and(|current| Arc::ptr_eq(current, store)) {
            return;
        }
        let reserved = bytes.and_then(|(length, bytes)| held.reserve(length, what.room()).map(|(_, saved)| (saved, bytes)));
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
            held.release(saved);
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
    if let For::Entry(id) = what
        && let Some(entry) = locked.entries.iter_mut().find(|entry| entry.id == id)
    {
        entry.writing = true;
    }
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
pub(super) fn spare(held: &Mutex<Held>, key: SpareKey, mut result: HeldResult, room: Room) {
    result.say_what_is_missing();
    let what = For::Spare(
        key,
        #[cfg(not(target_arch = "wasm32"))]
        room,
    );
    {
        let mut held = lock(held);
        if held.spares.contains_key(&key) {
            return;
        }
        held.spares.insert(key, Spare::Writing);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if write_later(held, what, Arc::new(result)) {
        return;
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (result, room);
    lock(held).unsaved(what);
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

/// Tries again to save the held results that aren't on disk. With `quitting`, here and now;
/// otherwise in the background, and only once a record went since the last try.
pub(super) fn save_rest(held: &Mutex<Held>, quitting: bool) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (waiting, store) = {
            let mut held = lock(held);
            let freed = std::mem::take(&mut held.freed);
            let Some(store) = held.store.clone().filter(|_| freed || quitting) else { return };
            let unsaved: Vec<u64> =
                held.entries.iter().filter(|entry| !entry.writing && (entry.stale || !held.is_saved(entry))).map(|entry| entry.id).collect();
            let mut waiting = Vec::with_capacity(unsaved.len());
            for entry in held.entries.iter_mut().filter(|entry| unsaved.contains(&entry.id)) {
                entry.stale = false;
                waiting.push((For::Entry(entry.id), Arc::clone(&entry.result)));
            }
            (waiting, store)
        };
        for (what, result) in waiting {
            if quitting || !write_later(held, what, Arc::clone(&result)) {
                write_record(held, what, &result, &store);
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (held, quitting);
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Op {
    List,
    Retry,
    Place,
    PlaceAll,
    Discard,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    op: Op,
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    project: Option<ProjectId>,
}

/// Holds `result` in `held`, saving it when there is a store and room. Never refuses: the bound is
/// kept by refusing new jobs instead. The record is encoded and written outside the lock, so a
/// large one doesn't stall the runner. A result its provider cut short, or some of whose files
/// stayed with the provider, says so in its reason, whatever else it is held for: the reason is all
/// that is shown, and all that is saved of it.
pub(super) fn hold(held: &Mutex<Held>, result: HeldResult) -> u64 {
    hold_spared(held, result, Vec::new())
}

/// [`hold`]s a result put together from the jobs of `spares`, whose records go once it has its
/// own: whatever happens in between, the result is on disk once at least.
pub(super) fn hold_spared(held: &Mutex<Held>, mut result: HeldResult, spares: Vec<SpareKey>) -> u64 {
    result.say_what_is_missing();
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
    let bytes = lock(held).store().is_some().then(|| result.encode()).flatten();
    let (id, reserved) = {
        let mut held = lock(held);
        let reserved = bytes.as_ref().and_then(|bytes| held.reserve(u64::try_from(bytes.len()).ok()?, Room::All));
        let id = held.push(Arc::new(result), spares);
        if let Some(entry) = held.entries.last_mut() {
            entry.writing = reserved.is_some();
        }
        (id, reserved)
    };
    if let (Some(bytes), Some((store, saved))) = (bytes, reserved) {
        let written = store.write(saved.record, &bytes);
        let mut held = lock(held);
        match written {
            Ok(()) => held.saved(For::Entry(id), store.as_ref(), saved),
            Err(_) => {
                held.release(saved);
                held.unsaved(For::Entry(id));
            }
        }
    }
    id
}

impl Held {
    /// Whether a result is held for a card of this canvas.
    pub(super) fn on_canvas(&self, project: ProjectId, canvas: CanvasId) -> bool {
        self.entries.iter().any(|entry| (entry.result.project, entry.result.canvas) == (project, canvas))
    }

    /// How many results are held for cards of `project`.
    pub(super) fn count_for(&self, project: ProjectId) -> usize {
        self.entries.iter().filter(|entry| entry.result.project == project).count()
    }

    pub(super) fn is_saving(&self) -> bool {
        self.saving > 0
    }
    /// Whether new jobs must wait until a held result is dealt with. Paid results never stop a free
    /// job, whose own result can be made again.
    pub(super) fn is_full(&self, priced: bool) -> bool {
        self.entries.iter().filter(|entry| priced || entry.result.free).count() >= MAX_HELD
    }

    /// Holds `result` as a new entry, without saving it.
    fn push(&mut self, result: Arc<HeldResult>, spares: Vec<SpareKey>) -> u64 {
        self.next = self.next.saturating_add(1);
        self.entries.push(Entry { id: self.next, result, pending: None, back: false, writing: false, saved: Vec::new(), spares, stale: false });
        self.next
    }

    /// The number of the newest result held; it changes with each one.
    pub(super) fn last(&self) -> u64 {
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
        if let Some(store) = self.store() {
            let _ = store.remove(saved.record);
            self.release(saved);
            self.freed = true;
        }
    }

    /// Gives back the room `saved` took.
    fn release(&mut self, saved: Saved) {
        self.stored = self.stored.saturating_sub(saved.bytes);
        if saved.room != Room::All {
            self.spared = self.spared.saturating_sub(saved.bytes);
        }
    }

    /// Whether `entry` is on disk, whole.
    fn is_saved(&self, entry: &Entry) -> bool {
        let spared = !entry.spares.is_empty() && entry.spares.iter().all(|key| matches!(self.spares.get(key), Some(Spare::Saved(_))));
        !entry.saved.is_empty() || spared
    }

    /// Whether a record is still to be written for `what`.
    #[cfg(not(target_arch = "wasm32"))]
    fn wants(&self, what: For) -> bool {
        match what {
            For::Entry(id) => self.entries.iter().any(|entry| entry.id == id),
            For::Spare(key, ..) => self.spares.contains_key(&key),
        }
    }

    fn unsaved(&mut self, what: For) {
        match what {
            For::Entry(id) => self.entries.iter_mut().filter(|entry| entry.id == id).for_each(|entry| {
                entry.writing = false;
                // The record it was to replace is still there.
                entry.stale |= !entry.saved.is_empty();
            }),
            For::Spare(key, ..) => {
                if let Some(spare) = self.spares.get_mut(&key) {
                    *spare = Spare::Unsaved;
                }
            }
        }
    }

    /// Whether the result of the job sent to `provider` under `key` is held.
    pub(super) fn holds(&self, provider: &str, key: &str) -> bool {
        self.entries.iter().any(|e| e.result.provider == provider && e.result.sent.iter().any(|sent| sent == key))
    }

    /// Lets go of result `id`.
    pub(super) fn forget(&mut self, id: u64) {
        if let Some(index) = self.entries.iter().position(|entry| entry.id == id) {
            self.let_go(index);
        }
    }

    /// Lets go of what is held of the job sent to `provider` under `key` alone: it was recorded.
    pub(super) fn recorded(&mut self, provider: &str, key: &str) {
        while let Some(index) = self.entries.iter().position(|e| e.result.provider == provider && e.result.sent.iter().map(String::as_str).eq([key])) {
            self.let_go(index);
        }
    }

    fn store(&self) -> Option<&Arc<dyn HeldStore>> {
        crate::run_journal::on_disk(self.store.as_ref())
    }

    /// Reserves a record number and `size` bytes of the store for a new record, if it fits: in
    /// the store, and in its share of it.
    fn reserve(&mut self, size: u64, room: Room) -> Option<(Arc<dyn HeldStore>, Saved)> {
        let store = Arc::clone(self.store()?);
        let capacity = store.capacity().min(MAX_HELD_STORE_BYTES);
        let share = match room {
            Room::All => capacity,
            Room::Half => capacity / 2,
            Room::Quarter => capacity / 4,
        };
        let spared = if room == Room::All { 0 } else { self.spared.checked_add(size)? };
        if self.stored.checked_add(size)? > capacity || spared > share {
            return None;
        }
        let record = self.last_record.checked_add(1)?;
        self.last_record = record;
        self.stored = self.stored.saturating_add(size);
        if room != Room::All {
            self.spared = spared;
        }
        Some((store, Saved { record, bytes: size, room }))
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
        let mut steps: BTreeMap<(String, NodeId, bool), Vec<Part>> = BTreeMap::new();
        for (record, size) in listing.records {
            let full = self.entries.len().saturating_add(steps.len()) >= MAX_HELD;
            if (full && steps.is_empty()) || restored.saturating_add(size) > MAX_HELD_STORE_BYTES {
                continue;
            }
            match store.read(record).and_then(|bytes| HeldRecord::from_bytes(&bytes)) {
                Ok(result) => {
                    let result = HeldResult::from(result);
                    let saved = Saved { record, bytes: size, room: Room::All };
                    // A result that can be recorded alone (a variation's) is held alone. A batch's
                    // items go together, however many they are, but for those that lack something:
                    // the whole ones needn't wait for a person's decision about them.
                    let alone = result.recipe.as_ref().is_some_and(|recipe| recipe.item.is_none());
                    let lacking = result.recipe.is_some() && !result.is_whole();
                    let step = result.part.as_ref().filter(|_| !alone).map(|part| ((part.run.clone(), part.step, lacking), part.job));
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
            entry.back = entry.result.part.is_some() && entry.result.can_retry() && entry.result.is_whole();
        }
    }

    /// Has the results of `project` that were waiting for the rest of their step when NodeCraft
    /// stopped put on their cards (#1239), each once: one that can't be stays held.
    pub(super) fn put_back(&mut self, project: ProjectId) {
        for entry in self.entries.iter_mut().filter(|entry| entry.back && entry.pending.is_none() && entry.result.project == project) {
            entry.pending = Some(HeldAction::Retry);
        }
    }

    /// Asks for every result of `project` to be placed; how many are, and how many are other
    /// projects'.
    fn place_all(&mut self, project: ProjectId) -> (usize, usize) {
        let (mut placing, mut elsewhere) = (0usize, 0usize);
        for entry in &mut self.entries {
            if entry.result.project != project {
                elsewhere = elsewhere.saturating_add(1);
            } else if entry.pending.is_none() {
                entry.pending = Some(HeldAction::Place);
                placing = placing.saturating_add(1);
            }
        }
        (placing, elsewhere)
    }

    /// Records that `saved` was written for `what`; if that was let go meanwhile, the record goes
    /// too. An entry with a record of its own needs its jobs' spares no longer.
    fn saved(&mut self, what: For, store: &dyn HeldStore, saved: Saved) {
        let mut replaced = Vec::new();
        let spares = match what {
            For::Entry(id) => self.entries.iter_mut().find(|entry| entry.id == id).map(|entry| {
                replaced = std::mem::replace(&mut entry.saved, vec![saved]);
                entry.writing = false;
                self.freed |= entry.stale;
                std::mem::take(&mut entry.spares)
            }),
            For::Spare(key, ..) => self.spares.get_mut(&key).map(|spare| {
                *spare = Spare::Saved(saved);
                Vec::new()
            }),
        };
        for old in replaced {
            self.remove_record(old);
        }
        match spares {
            Some(spares) => self.drop_spares(&spares),
            None => {
                let _ = store.remove(saved.record);
                self.release(saved);
                self.freed = true;
            }
        }
    }

    /// What the queue panel shows of `e`.
    fn view(&self, e: &Entry) -> HeldView {
        let r = &e.result;
        HeldView {
            id: e.id,
            canvas: r.canvas,
            node: r.node,
            provider: r.provider.clone(),
            model: r.model.clone(),
            reason: r.reason.clone(),
            outputs: r.completed.outputs.len(),
            retry: r.can_retry(),
            pending: e.pending,
            saved: self.is_saved(e),
            paid: !r.free,
            reuse: r.is_reusable(),
            items: r.for_items(),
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
            paid: !e.result.free,
        };
        self.entries.iter().map(outputs).collect()
    }

    fn listing(&self) -> Value {
        json!({"held": self.views().iter().map(view_json).collect::<Vec<_>>(), "max": MAX_HELD})
    }

    /// The results waiting to be retried or placed, copied so they stay held until that works.
    pub(super) fn pending(&self) -> Vec<Pending> {
        let pending = |entry: &Entry| {
            let action = entry.pending.filter(|action| *action != HeldAction::Use)?;
            let (result, items) = match action {
                HeldAction::Retry if entry.result.items.len() > 1 => {
                    let (first, items) = entry.result.first_items();
                    (Arc::new(first), items)
                }
                _ => (Arc::clone(&entry.result), 0),
            };
            Some(Pending { id: entry.id, action, result, items, quiet: entry.back })
        };
        self.entries.iter().filter_map(pending).collect()
    }

    /// Ends a retry or placement: drops the result when it worked, keeps it otherwise. When only
    /// some of a batch's items were tried, the rest follows. Whether it is all done.
    pub(super) fn settle(&mut self, tried: &Pending, outcome: Result<(), &str>) -> bool {
        let Some(index) = self.entries.iter().position(|e| e.id == tried.id) else { return true };
        let Some(entry) = self.entries.get_mut(index) else { return true };
        if let Err(reason) = outcome {
            entry.pending = None;
            // Said where it is listed, rather than as something that went wrong just now.
            if std::mem::take(&mut entry.back) {
                let mut result = HeldResult::clone(&entry.result);
                result.reason = format!("{}, and {reason}", result.reason);
                entry.result = Arc::new(result);
            }
            return true;
        }
        if tried.items == 0 || tried.items >= entry.result.items.len() {
            self.let_go(index);
            return true;
        }
        let whole = entry.result.items.len();
        entry.result = Arc::new(entry.result.without_items(tried.items));
        // Kept in one record they stay there until all are done: found again after a crash, those
        // that are on the card already go nowhere.
        let done: Vec<Saved> = if entry.saved.len() == whole { entry.saved.drain(..tried.items.min(whole)).collect() } else { Vec::new() };
        for saved in done {
            self.remove_record(saved);
        }
        false
    }

    /// Answers a `run.held*` command's service request.
    pub(super) fn serve(&mut self, request: &Value) -> Result<Value, Error> {
        let request: Request = serde_json::from_value(request.clone()).map_err(|e| invalid(&format!("invalid held-results request: {e}")))?;
        match request.op {
            Op::List => return Ok(self.listing()),
            Op::PlaceAll => {
                let project = request.project.ok_or_else(|| invalid("`project` names the open project"))?;
                let (placing, elsewhere) = self.place_all(project);
                return Ok(json!({"placing": placing, "in_other_projects": elsewhere}));
            }
            _ => {}
        }
        let id = request.id.ok_or_else(|| invalid("`id` names the held result"))?;
        let index = self.entries.iter().position(|e| e.id == id).ok_or_else(|| Error::new(ErrorKind::NotFound, format!("no held result {id}")))?;
        let entry = self.entries.get_mut(index).ok_or_else(|| Error::new(ErrorKind::NotFound, format!("no held result {id}")))?;
        if entry.pending == Some(HeldAction::Use) {
            return Err(Error::new(ErrorKind::Conflict, "a run of its card is using this held result"));
        }
        if entry.pending.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "this held result is already being retried or placed"));
        }
        match request.op {
            Op::Retry if !entry.result.can_retry() => {
                Err(Error::new(ErrorKind::Unsupported, "its step needs other jobs' results too, so it can only be put on the canvas or discarded"))
            }
            Op::Retry => {
                entry.back = false;
                entry.pending = Some(HeldAction::Retry);
                Ok(json!({"id": id, "pending": "retry"}))
            }
            Op::Place => {
                entry.back = false;
                entry.pending = Some(HeldAction::Place);
                Ok(json!({"id": id, "pending": "place"}))
            }
            Op::Discard => {
                self.let_go(index);
                Ok(json!({"id": id, "discarded": true}))
            }
            Op::List | Op::PlaceAll => Ok(self.listing()),
        }
    }
}

fn view_json(v: &HeldView) -> Value {
    let pending = v.pending.map(|p| match p {
        HeldAction::Retry => "retry",
        HeldAction::Place => "place",
        HeldAction::Use => "use",
    });
    json!({"id": v.id, "canvas": v.canvas, "node": v.node, "provider": v.provider, "model": v.model, "reason": v.reason,
        "outputs": v.outputs, "retry": v.retry, "pending": pending, "saved": v.saved, "paid": v.paid,
        "reuse": v.reuse, "items": v.items})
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
    let down = crate::card_layout_cmds::source_step(canvas, PLACE_OFFSET.1);
    // Under what was placed there before, so that several results don't hide each other.
    let column = |y: &Position| (y.x - (origin.x + PLACE_OFFSET.0)).abs() < 1.0 && y.y >= origin.y - 1.0;
    let taken = canvas.nodes().values().filter(|node| node.kind.starts_with("source.") && column(&node.pos)).map(|node| node.pos.y);
    let top = taken.map(|y| y + down).fold(origin.y, f32::max);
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
        node.pos = Position { x: origin.x + PLACE_OFFSET.0, y: top + row * down };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spares_get_a_share_of_the_store_and_held_results_the_rest() {
        let mut held = Held { store: Some(Arc::new(crate::held_store::MemoryHeld::default())), ..Held::default() };
        let quarter = MAX_HELD_STORE_BYTES / 4;
        let mut take = |size, room| held.reserve(size, room).map(|(_, saved)| saved);
        let free = take(quarter, Room::of_spare(false, true)).unwrap();
        assert!(take(1, Room::of_spare(false, false)).is_none(), "free work has had its share");
        let paid = take(quarter, Room::of_spare(true, true)).unwrap();
        assert!(take(1, Room::of_spare(true, true)).is_none());
        assert!(take(quarter, Room::of_spare(true, false)).is_some(), "nothing else leads to this one");
        assert!(take(quarter, Room::All).is_some());
        assert!(take(1, Room::All).is_none() && take(u64::MAX, Room::Quarter).is_none(), "the store is full");
        held.release(free);
        held.release(paid);
        assert_eq!((held.stored, held.spared), (2 * quarter, 0));
        assert!(held.reserve(quarter, Room::Quarter).is_some());
    }

    pub(super) struct Inline;
    impl Runtime for Inline {
        fn spawn(&self, task: nodecraft_exec::driver::TaskFuture<()>) {
            futures::executor::block_on(task);
        }
        fn sleep(&self, _: u64) -> nodecraft_exec::driver::TaskFuture<()> {
            Box::pin(async {})
        }
        fn now_ms(&self) -> u64 {
            0
        }
    }

    /// Job `job`'s text, a part of a step's result.
    pub(super) fn part(job: u64, cut_short: Option<&str>, notice: Option<&str>) -> HeldResult {
        let id = |byte| [byte; 16];
        let completed = Completed::new(vec![nodecraft_providers::Output::Text(format!("text {job}"))]);
        HeldResult {
            project: ProjectId::from_bytes(id(1)),
            canvas: CanvasId::from_bytes(id(2)),
            node: NodeId::from_bytes(id(3)),
            provider: "p".into(),
            model: "m".into(),
            reason: INTERRUPTED.into(),
            completed: Completed { cut_short: cut_short.map(str::to_owned), notice: notice.map(str::to_owned), ..completed },
            routes: Vec::new(),
            recipe: None,
            items: Vec::new(),
            part: Some(HeldPart { run: "r".into(), step: NodeId::from_bytes(id(3)), job }),
            sent: vec![format!("nodecraft:{job}")],
            free: false,
            jobs: Vec::new(),
        }
    }

    /// One paid job is enough for the result of a step to be paid for.
    #[test]
    fn a_result_of_free_and_paid_jobs_is_paid_for() {
        let held = new(Arc::new(Inline));
        for free in [[true, true], [true, false], [false, true]] {
            let [mut whole, other] = [1, 2].map(|job| part(job, None, None));
            (whole.free, whole.part) = (free[0], None);
            whole.merge(HeldResult { free: free[1], ..other });
            hold(&held, whole);
        }
        assert_eq!(lock(&held).views().iter().map(|view| view.paid).collect::<Vec<_>>(), [false, true, true]);
        assert_eq!(lock(&held).listing()["held"][0]["paid"], false);
    }

    /// A step of several jobs, some of whose results lack something: held or put back together at
    /// the next launch, it says all of it, and how often where several lack the same.
    #[test]
    fn a_result_of_several_jobs_says_what_each_of_them_lacks() {
        let parts = || {
            [
                part(1, None, None),
                part(2, Some("the speech stops early"), None),
                part(3, None, Some("1 file was left behind")),
                part(4, Some("the speech stops early"), None),
                part(5, None, Some("1 file was left behind")),
                part(6, None, Some("1 file was left behind")),
            ]
        };
        let lacks = "; the speech stops early (2 times); 1 file was left behind (3 times)";
        let whole = parts().into_iter().map(|part| HeldResult { reason: String::new(), part: None, ..part }).reduce(|mut whole, part| {
            whole.merge(part);
            whole
        });
        let held = new(Arc::new(Inline));
        hold(&held, HeldResult { reason: "its step failed".into(), ..whole.unwrap() });
        let reasons = |held: &Mutex<Held>| lock(held).views().into_iter().map(|view| (view.outputs, view.reason)).collect::<Vec<_>>();
        assert_eq!(reasons(&held), [(6, format!("its step failed{lacks}"))]);

        // NodeCraft stops before the step is done: the spares are all that is left.
        let store = crate::held_store::MemoryHeld::default();
        let stopped = new(Arc::new(Inline));
        lock(&stopped).open(Box::new(store.clone())).unwrap();
        for (job, part) in (1..).zip(parts()) {
            spare(&stopped, (1, JobId(job)), part, Room::All);
        }
        let next = new(Arc::new(Inline));
        lock(&next).open(Box::new(store)).unwrap();
        assert_eq!(reasons(&next), [(6, format!("{INTERRUPTED}{lacks}"))]);
    }

    #[test]
    fn only_the_very_same_words_are_counted() {
        let mut said = None;
        for lack in [
            "1 file was left: clip.mp4",
            "1 file was left: clip.mp4 and 2 more",
            "1 file was left: clip.mp4",
            "1 file was left: clip.mp4 (2 times)",
            "no sound",
        ] {
            join_lacks(&mut said, Some(lack.to_owned()), ". ");
        }
        assert_eq!(said.as_deref(), Some("1 file was left: clip.mp4 (4 times). 1 file was left: clip.mp4 and 2 more. no sound"));
        join_lacks(&mut said, None, ". ");
        // Not told for ever, however many results there are.
        for n in 0..500 {
            join_lacks(&mut said, Some(format!("something else, number {n}")), ". ");
        }
        assert!(said.is_some_and(|said| said.len() < 2 * MAX_JOINED_NOTICES));
    }

    /// A variation's result that its provider cut short, all that is left after a crash: recorded
    /// at the next launch, its settings still say so, so no image is exported with their recipe.
    #[test]
    fn a_spare_cut_short_keeps_that_in_its_settings() {
        let id = NodeId::from_bytes([3; 16]);
        let settings = nodecraft_graph::JobSettings {
            provider: "p".into(),
            instance: None,
            model: "m".into(),
            catalog: None,
            params: BTreeMap::new(),
            inputs: Vec::new(),
            item: None,
            billable_units: None,
            execution_ms: None,
            cut_short: false,
            drawn: None,
        };
        let recipe = ResumeRecipe {
            node: id,
            generation: nodecraft_types::GenerationId::from_bytes([4; 16]),
            input_hash: None,
            settings: Some(settings),
            ports: Vec::new(),
            later: Vec::new(),
            item: None,
            technique: Some(false),
            others: None,
            variations: None,
        };
        let store = crate::held_store::MemoryHeld::default();
        let stopped = new(Arc::new(Inline));
        lock(&stopped).open(Box::new(store.clone())).unwrap();
        for (job, cut_short) in [(1, Some("it stops early")), (2, None)] {
            spare(&stopped, (1, JobId(job)), HeldResult { recipe: Some(recipe.clone()), ..part(job, cut_short, None) }, Room::All);
        }
        let next = new(Arc::new(Inline));
        lock(&next).open(Box::new(store)).unwrap();
        let marks: Vec<_> = lock(&next)
            .entries
            .iter()
            .map(|entry| {
                (entry.result.sent.clone(), entry.result.recipe.as_ref().and_then(|recipe| recipe.settings.as_ref()).map(|settings| settings.cut_short))
            })
            .collect();
        assert_eq!(marks, [(vec!["nodecraft:1".to_owned()], Some(true)), (vec!["nodecraft:2".to_owned()], Some(false))]);
    }

    fn batch_item(job: u32, text: String, cut_short: Option<&str>) -> HeldResult {
        let recipe = ResumeRecipe {
            node: NodeId::from_bytes([3; 16]),
            generation: nodecraft_types::GenerationId::from_bytes([4; 16]),
            input_hash: Some(nodecraft_types::Blake3::from_bytes([5; 32])),
            settings: None,
            ports: Vec::new(),
            later: Vec::new(),
            item: Some(nodecraft_exec::run::RecipeItem { index: job, items: nodecraft_types::Blake3::from_bytes([6; 32]) }),
            technique: Some(false),
            others: None,
            variations: None,
        };
        let mut result = HeldResult { recipe: Some(recipe), ..part(u64::from(job), cut_short, None) };
        result.completed.outputs = vec![nodecraft_providers::Output::Text(text)];
        result
    }

    /// The spares of `items` as the next launch finds them.
    fn next_launch(items: Vec<HeldResult>) -> (Arc<Mutex<Held>>, crate::held_store::MemoryHeld) {
        let store = crate::held_store::MemoryHeld::default();
        let stopped = new(Arc::new(Inline));
        lock(&stopped).open(Box::new(store.clone())).unwrap();
        for (job, item) in (1..).zip(items) {
            spare(&stopped, (1, JobId(job)), item, Room::All);
        }
        let next = new(Arc::new(Inline));
        lock(&next).open(Box::new(store.clone())).unwrap();
        (next, store)
    }

    /// Batch items go to their card by themselves, but not one that lacks something (#1239).
    #[test]
    fn whole_batch_items_go_back_by_themselves_and_others_wait() {
        let (held, _) = next_launch(vec![batch_item(1, "a".into(), None), batch_item(2, "b".into(), Some("it stops early")), batch_item(3, "c".into(), None)]);
        let mut held = lock(&held);
        let project = held.entries[0].result.project;
        held.put_back(ProjectId::from_bytes([99; 16]));
        assert!(held.pending().is_empty(), "another project is open");
        held.put_back(project);
        let pending = held.pending();
        let [whole] = &pending[..] else { panic!("{}", pending.len()) };
        assert_eq!(whole.result.items.iter().map(|item| item.recipe.item.as_ref().map(|item| item.index)).collect::<Vec<_>>(), [Some(1), Some(3)]);
        assert!(whole.quiet);
        // It can't go there: said where it is listed, and not tried again.
        assert!(held.settle(whole, Err("its card is gone")));
        held.put_back(project);
        assert!(held.pending().is_empty());
        assert_eq!(held.views().iter().map(|view| (view.outputs, view.retry)).collect::<Vec<_>>(), [(2, true), (1, true)]);
        assert!(held.views()[0].reason.ends_with("finished, and its card is gone"), "{}", held.views()[0].reason);
    }

    /// A batch too large for one go is taken in over several, each part's record going as it lands.
    #[test]
    fn a_large_batch_is_put_back_in_parts() {
        let long = "x".repeat(150 * 1024);
        let (held, store) = next_launch((1..=3).map(|job| batch_item(job, format!("{job}{long}"), None)).collect());
        let mut held = lock(&held);
        let project = held.entries[0].result.project;
        held.put_back(project);
        for left in [2, 1, 0] {
            let pending = held.pending();
            let [part] = &pending[..] else { panic!("{}", pending.len()) };
            let [item] = &part.result.batch_items()[..] else { panic!("one at a time") };
            assert_eq!((part.result.completed.outputs.len(), item.recipe.item.as_ref().map(|item| item.index)), (1, Some(3 - left)));
            assert_eq!(held.settle(part, Ok(())), left == 0);
            assert_eq!(store.list().unwrap().records.len(), usize::try_from(left).unwrap());
        }
        assert!(held.entries.is_empty());
    }
}
