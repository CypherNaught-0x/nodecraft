use crate::session::project_identity::{self, OpenedDocument};
use crate::{
    file_cmds::{FileOperation, FileOperationKind, FilePhase, FileStatus},
    save_runner::SaveRunner,
    session::guard,
};
use nodecraft_format::{
    ArchivePlan, AssetStore, CheckpointPlan, FileBaseline, ProjectAccess, ProjectStorage, ReadOnlyReason, RecordedAssets, Snapshot, StorageCapability,
    StorageLocation,
    asset_source::{StreamMetrics, TransferCancel},
    space::SpaceInventory,
};
use nodecraft_graph::Project;
use nodecraft_types::{Blake3, Error, ErrorKind};
use std::collections::BTreeSet;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
    mpsc,
};
use std::task::Poll;

/// Edits after which the journal is worth compacting: some seconds of replay.
const COMPACT_EDITS: u64 = 1000;
/// The unsaved changes an opened copy counts as: being a copy is the one.
const COPY_CHANGES: u64 = 1;

struct CheckpointState {
    identity: Blake3,
    assets: RecordedAssets,
    bytes: u64,
    /// The last frame already written with it.
    sequence: u64,
}
impl CheckpointState {
    fn prepare(plan: &CheckpointPlan) -> Result<Self, Error> {
        Ok(Self {
            identity: plan.identity(),
            assets: RecordedAssets::new(plan.asset_lengths())?,
            bytes: plan.byte_len(),
            sequence: plan.next_sequence().saturating_sub(1),
        })
    }
}
/// The storage, or where it went: a `Send` storage can be lent to a background save.
pub(crate) enum Store {
    Local(Box<dyn ProjectStorage>),
    Sendable(Box<dyn ProjectStorage + Send>),
    #[cfg(not(target_arch = "wasm32"))]
    /// Lent to a save that hasn't handed it back. Settled before any other storage call, so it
    /// stays only if the save's worker dropped it without running.
    Lent,
}
impl Store {
    fn get(&mut self) -> Result<&mut dyn ProjectStorage, Error> {
        match self {
            Self::Local(storage) => Ok(storage.as_mut()),
            Self::Sendable(storage) => Ok(storage.as_mut()),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Lent => Err(Error::new(ErrorKind::Internal, "project storage was lost when a save stopped; restart NodeCraft to recover your work")),
        }
    }
}
/// A first checkpoint written by [`Persistence::open_in`], for [`Persistence::assemble`] (#367).
pub(crate) struct Opening {
    capability: StorageCapability,
    epoch: u64,
    adopted: CheckpointState,
    metrics: StreamMetrics,
}
/// Where a save goes, and whether it may replace that file though something else changed it.
pub(crate) struct SaveTarget {
    pub location: Option<StorageLocation>,
    pub overwrite: bool,
}
/// What a save published: the destination's access, and the new checkpoint unless writing it
/// failed after the destination was already replaced.
struct Published {
    access: ProjectAccess,
    /// What the file now is, by a hash of its bytes.
    file: Blake3,
    adopted: Option<CheckpointState>,
}
/// Which [`FilePhase`] a file operation is in, shared with the thread doing it.
#[derive(Clone)]
struct Progress(Arc<AtomicU8>);
impl Progress {
    fn new(phase: FilePhase) -> Self {
        Self(Arc::new(AtomicU8::new(phase as u8)))
    }
    fn set(&self, phase: FilePhase) {
        self.0.store(phase as u8, Ordering::Release);
    }
    fn get(&self) -> FilePhase {
        [FilePhase::Preparing, FilePhase::Reading, FilePhase::Writing, FilePhase::Checkpointing]
            .into_iter()
            .find(|phase| *phase as u8 == self.0.load(Ordering::Acquire))
            .unwrap_or(FilePhase::Checkpointing)
    }
}
/// Whether so much of a media ledger's `limit` is used, `base` of it by the last checkpoint, that a new
/// checkpoint is worth writing. The project's own media are in every checkpoint, so a ledger they
/// fill counts only once it has grown: by a sixteenth of the limit, or half of what was left.
fn ledger_fills(used: u64, base: u64, limit: u64) -> bool {
    let grown = used.saturating_sub(base);
    let notable = (limit / 16).min(limit.saturating_sub(base) / 2).max(1);
    used.saturating_mul(4) >= limit.saturating_mul(3) && grown >= notable
}
/// What a file operation's thread reports to; inline operations get a fresh one.
#[derive(Clone)]
struct Control {
    cancel: TransferCancel,
    progress: Progress,
}
impl Control {
    fn new(phase: FilePhase) -> Self {
        Self { cancel: TransferCancel::default(), progress: Progress::new(phase) }
    }
    fn cancelled(&self) -> bool {
        self.cancel.check().is_err()
    }
}
/// A save's file work, inline or on the runner. Cancelling stops it only until the
/// destination is published: the checkpoint after that gets a token of its own.
fn write(
    storage: &mut dyn ProjectStorage,
    snapshot: &Snapshot,
    retained: &BTreeSet<Blake3>,
    capability: StorageCapability,
    location: &StorageLocation,
    control: &Control,
    metrics: &StreamMetrics,
) -> Result<Published, Error> {
    let cancel = &control.cancel;
    // Spill history-only roots before replacing any base or output destination (#367: here, on
    // the job's thread and under its cancel, not on the caller's).
    snapshot.assets.verify_retained(retained, cancel, metrics)?;
    let archive = ArchivePlan::prepare(snapshot, capability, cancel, metrics)?;
    let checkpoint = CheckpointPlan::new(archive)?;
    let adopted = CheckpointState::prepare(&checkpoint)?;
    control.progress.set(FilePhase::Writing);
    let _ = guard(|| storage.flush());
    cancel.check()?;
    let access = guard(|| storage.save_plan(location, checkpoint.archive(), cancel, metrics))?;
    control.progress.set(FilePhase::Checkpointing);
    let file = adopted.identity;
    // Save succeeded. A failed recovery replacement must not claim it was unpublished.
    let adopted = guard(|| storage.checkpoint_plan(&checkpoint, &TransferCancel::default(), metrics)).is_ok().then_some(adopted);
    Ok(Published { access, file, adopted })
}
/// What an open read, ready to adopt.
pub(crate) struct Opened {
    document: OpenedDocument,
    adopted: CheckpointState,
    access: ProjectAccess,
}
/// An open that failed, and whether it failed after its replacement checkpoint was published
/// (a host breaking its infallible `commit_open`), so the old document can't journal on.
struct OpenFailure {
    error: Error,
    latch: bool,
}
/// An open's file work, inline or on the runner: freeze and decode the file, then publish its
/// recovery checkpoint, which is the point of no return. Cancelling stops it before that.
fn read(storage: &mut dyn ProjectStorage, location: &StorageLocation, control: &Control, metrics: &StreamMetrics) -> Result<Opened, OpenFailure> {
    let cancel = &control.cancel;
    let prepared = (|| {
        let prepared = guard(|| storage.prepare_open_snapshot(location, cancel, metrics))?;
        let (snapshot, checkpoint, access) = prepared.into_parts();
        let scope = if snapshot.project.id() == project_identity::LEGACY { Some(guard(|| storage.project_identity_scope(location))?) } else { None };
        let document = project_identity::prepare(snapshot, scope)?;
        let checkpoint = if document.migration.is_some() {
            let capability = guard(|| Ok(storage.capability()))?;
            // Rewriting under the new identity is known only now: check it fits first (#367).
            let probe = guard(|| Ok(storage.space_probe(location)))?;
            let journal = guard(|| Ok(storage.journal_bytes()))?;
            nodecraft_format::space::check_rewrite(&document.snapshot, capability, &probe, journal)?;
            CheckpointPlan::new(ArchivePlan::prepare(&document.snapshot, capability, cancel, metrics)?)?
        } else {
            checkpoint
        };
        let adopted = CheckpointState::prepare(&checkpoint)?;
        control.progress.set(FilePhase::Checkpointing);
        cancel.check()?;
        guard(|| storage.checkpoint_plan(&checkpoint, cancel, metrics))?;
        Ok::<_, Error>(Opened { document, adopted, access })
    })();
    let opened = match prepared {
        Ok(opened) => opened,
        Err(error) => {
            guard(|| {
                storage.cancel_open();
                Ok(())
            })
            .map_err(|error| OpenFailure { error, latch: false })?;
            return Err(OpenFailure { error, latch: false });
        }
    };
    // This hook is infallible by protocol; all next-state ownership is already ready.
    guard(|| {
        storage.commit_open();
        Ok(())
    })
    .map_err(|error| OpenFailure { error, latch: true })?;
    Ok(opened)
}
/// What a recovery restored, ready to adopt.
pub(crate) struct Restored {
    document: OpenedDocument,
    adopted: CheckpointState,
}
/// A recovery's file work, inline or on the runner (#367): bring the recovered media into this
/// session's workspace, seal them, and publish the checkpoint, which is the point of no return.
/// Cancelling stops it before that, and nothing it did is adopted: the copies drop with the
/// store they were made in, and the journal still holds the current project. With `unsaved` the
/// checkpoint counts as that many unsaved changes, so that a journal of nothing else is offered
/// after a crash; without, the work is kept somewhere else until it is saved.
#[allow(clippy::too_many_arguments)]
fn restore(
    storage: &mut dyn ProjectStorage,
    snapshot: Snapshot,
    location: Option<&StorageLocation>,
    context: nodecraft_format::AssetContext,
    capability: StorageCapability,
    unsaved: Option<u64>,
    control: &Control,
    metrics: &StreamMetrics,
) -> Result<Restored, Error> {
    let cancel = &control.cancel;
    // A legacy identity is migrated to the file's scope, as an open would. The original drive or
    // folder may be gone after a crash: then the pooled identity is kept rather than blocking
    // recovery.
    let scope = match location {
        Some(location) if snapshot.project.id() == project_identity::LEGACY => guard(|| storage.project_identity_scope(location)).ok(),
        _ => None,
    };
    let OpenedDocument { mut snapshot, migration } = project_identity::prepare(snapshot, scope)?;
    snapshot.assets = snapshot.assets.in_context(context, cancel, metrics)?;
    let archive = ArchivePlan::prepare(&snapshot, capability, cancel, metrics)?;
    let checkpoint = match unsaved {
        Some(changes) => CheckpointPlan::of_unsaved(archive, changes)?,
        None => CheckpointPlan::new(archive)?,
    };
    let adopted = CheckpointState::prepare(&checkpoint)?;
    control.progress.set(FilePhase::Checkpointing);
    cancel.check()?;
    guard(|| storage.checkpoint_plan(&checkpoint, cancel, metrics))?;
    Ok(Restored { document: OpenedDocument { snapshot, migration }, adopted })
}
/// Where a copy opened as an untitled project comes from.
pub(crate) enum CopyFrom {
    /// A state the project itself keeps.
    Snapshot(Box<Snapshot>),
    /// What the host kept of a project file from before a save.
    EarlierSave { location: StorageLocation, id: String },
    /// Unsaved work the host kept from a session that ended uncleanly.
    KeptCopy { id: String },
}
/// A checkpoint replacing the journal's frames, on the runner. Nothing waits for it: whatever needs
/// the storage stops it first.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct Compaction {
    done: mpsc::Receiver<(Box<dyn ProjectStorage + Send>, Result<CheckpointState, Error>)>,
    cancel: TransferCancel,
    /// How many unsaved changes the new checkpoint holds.
    changes: u64,
}
enum Outcome {
    Saved {
        location: StorageLocation,
        epoch: u64,
        state: u64,
        result: Result<Published, Error>,
    },
    Opened {
        location: StorageLocation,
        state: u64,
        result: Result<Opened, OpenFailure>,
    },
    Recovered {
        location: Option<StorageLocation>,
        result: Result<Restored, Error>,
    },
    /// A copy of a kept state: a recovery without a file, but the person opened it.
    Copied {
        result: Result<Restored, Error>,
    },
}
/// A file operation's work: `Send` where it can run on the runner, and on the web (whose asset
/// sources aren't `Send`) anything, since it always runs inline there.
#[cfg(not(target_arch = "wasm32"))]
trait Work: FnOnce(&mut dyn ProjectStorage) -> Outcome + Send + 'static {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: FnOnce(&mut dyn ProjectStorage) -> Outcome + Send + 'static> Work for T {}
#[cfg(target_arch = "wasm32")]
trait Work: FnOnce(&mut dyn ProjectStorage) -> Outcome {}
#[cfg(target_arch = "wasm32")]
impl<T: FnOnce(&mut dyn ProjectStorage) -> Outcome> Work for T {}
struct Done {
    storage: Box<dyn ProjectStorage + Send>,
    outcome: Outcome,
}
struct Pending {
    done: mpsc::Receiver<Done>,
    kind: FileOperationKind,
    control: Control,
}
/// What [`Persistence::settle`] finished: a save (`true` when recovery is ready), an open or a
/// recovery. [`Persistence::save`] and the others that start one say `Poll::Pending` while it is
/// still running on the runner.
pub(crate) enum Settled {
    Saved(bool),
    Opened(Box<OpenedDocument>),
    Recovered(Box<OpenedDocument>),
}
pub(crate) struct Persistence {
    store: Store,
    pending: Option<Pending>,
    compaction: Option<Compaction>,
    /// The unsaved changes that the checkpoint itself holds, before the frames after it.
    held: u64,
    /// Frames the checkpoint was written with.
    first: u64,
    /// After a compaction that failed: not again before this many frames.
    compact_after: u64,
    /// The media the checkpoint itself recorded, by number and bytes: another checkpoint can take
    /// out only what came after it.
    base: (u64, u64),
    capability: StorageCapability,
    location: Option<StorageLocation>,
    saved_state: Option<u64>,
    /// The file this document was opened from or last saved to, by a hash of its bytes; `None`
    /// for one that never was, or that was recovered.
    file: Option<Blake3>,
    epoch: u64,
    checkpoint: Blake3,
    assets: RecordedAssets,
    sequence: u64,
    journal_bytes: u64,
    checkpoint_bytes: u64,
    recovery_required: bool,
    closed: bool,
    /// Why the project's file can't be written, if it can't.
    read_only: Option<ReadOnlyReason>,
    /// What the project's file held when it was last read or written, for the host to keep beside
    /// the recovery journal.
    baseline: Option<FileBaseline>,
    metrics: StreamMetrics,
    /// How the last file operation ended, for `file.status` (#367).
    last: Option<crate::file_cmds::FileOutcome>,
}
impl Persistence {
    pub fn new(mut store: Store, snapshot: Snapshot, origin: Option<StorageLocation>) -> Result<(Self, OpenedDocument), Error> {
        let (opening, document) = Self::open_in(store.get()?, snapshot, origin)?;
        Ok((Self::assemble(store, opening), document))
    }
    /// [`Self::new`]'s disk work, on `storage` alone (#367): prepares the document and its
    /// assets and writes the first checkpoint. Run where the storage is, so a host can do it off
    /// the UI thread and [`Self::assemble`] the result there.
    pub(crate) fn open_in(storage: &mut dyn ProjectStorage, snapshot: Snapshot, origin: Option<StorageLocation>) -> Result<(Opening, OpenedDocument), Error> {
        let scope = if snapshot.project.id() == project_identity::LEGACY {
            origin.as_ref().map(|location| guard(|| storage.project_identity_scope(location))).transpose()?
        } else {
            None
        };
        let mut document = project_identity::prepare(snapshot, scope)?;
        let snapshot = &mut document.snapshot;
        let cancel = TransferCancel::default();
        let metrics = StreamMetrics::default();
        let capability = guard(|| Ok(storage.capability()))?;
        if capability == StorageCapability::StreamingV2 {
            let context = guard(|| Ok(storage.asset_context()))?
                .ok_or_else(|| Error::new(ErrorKind::Unsupported, "streaming storage requires its authentic asset context"))?;
            snapshot.assets = snapshot.assets.in_context(context, &cancel, &metrics)?;
        }
        let archive = ArchivePlan::prepare(snapshot, capability, &cancel, &metrics)?;
        let checkpoint = CheckpointPlan::new(archive)?;
        let adopted = CheckpointState::prepare(&checkpoint)?;
        guard(|| storage.checkpoint_plan(&checkpoint, &cancel, &metrics))?;
        Ok((Opening { capability, epoch: snapshot.epoch, adopted, metrics }, document))
    }
    /// The persistence over `store` once [`Self::open_in`] checkpointed it: no disk work.
    pub(crate) fn assemble(store: Store, opening: Opening) -> Self {
        let Opening { capability, epoch, adopted, metrics } = opening;
        let mut state = Self {
            store,
            pending: None,
            compaction: None,
            held: 0,
            first: 0,
            compact_after: 0,
            base: (0, 0),
            capability,
            location: None,
            saved_state: None,
            file: None,
            epoch,
            checkpoint: adopted.identity,
            assets: RecordedAssets::default(),
            sequence: 0,
            journal_bytes: 0,
            checkpoint_bytes: 0,
            recovery_required: true,
            closed: false,
            read_only: None,
            baseline: None,
            metrics,
            last: None,
        };
        state.adopt(adopted);
        state
    }
    fn adopt(&mut self, checkpoint: CheckpointState) {
        self.checkpoint = checkpoint.identity;
        self.assets = checkpoint.assets;
        self.base = (self.assets.len() as u64, self.assets.byte_len());
        self.sequence = checkpoint.sequence;
        self.first = checkpoint.sequence;
        self.held = 0;
        self.compact_after = 0;
        self.journal_bytes = checkpoint.bytes;
        self.checkpoint_bytes = checkpoint.bytes;
        self.recovery_required = false;
    }
    pub(crate) fn capability(&self) -> StorageCapability {
        self.capability
    }
    pub(crate) fn metrics(&self) -> StreamMetrics {
        self.metrics.clone()
    }
    pub fn file(&self) -> Option<Blake3> {
        self.file
    }
    pub fn status(&self, state: u64) -> FileStatus {
        FileStatus {
            available: !self.closed,
            unavailable_reason: self
                .closed
                .then_some("Recovery was closed for this session. Close this window and reopen NodeCraft, then open the project from File > Open."),
            location: self.location.clone(),
            dirty: self.saved_state != Some(state),
            recovery_required: self.recovery_required,
            read_only: self.read_only.is_some(),
            read_only_reason: self.read_only,
            saving: self.pending.as_ref().is_some_and(|pending| pending.kind == FileOperationKind::Save),
            operation: self.pending.as_ref().map(|pending| FileOperation {
                kind: pending.kind,
                phase: pending.control.progress.get(),
                cancel_requested: pending.control.cancelled(),
            }),
        }
    }
    /// What the recovery copy holds against its limits, for `project.storage`.
    pub(crate) fn recovery_use(&self) -> crate::project_storage::RecoveryUse {
        use crate::project_storage::{Meter, RecoveryUse};
        let (bytes, edits) = match self.capability {
            StorageCapability::SmallV1 => {
                let limit = nodecraft_format::journal::MAX_JOURNAL_BYTES as u64;
                (nodecraft_format::MAX_TOTAL_ASSET_BYTES as u64, Meter { used: self.journal_bytes, limit })
            }
            StorageCapability::StreamingV2 => (
                nodecraft_format::asset_source::MAX_LARGE_TOTAL_ASSET_BYTES,
                Meter { used: self.journal_bytes.saturating_sub(self.checkpoint_bytes), limit: nodecraft_format::MAX_STREAM_TAIL_BYTES },
            ),
        };
        RecoveryUse {
            files: Meter { used: self.assets.len() as u64, limit: nodecraft_format::MAX_ASSETS as u64 },
            bytes: Meter { used: self.assets.byte_len(), limit: bytes },
            edits,
        }
    }
    pub(crate) fn baseline(&self) -> Option<&FileBaseline> {
        self.baseline.as_ref()
    }
    /// The identity of the checkpoint the recovery journal continues from.
    pub(crate) fn checkpoint(&self) -> Blake3 {
        self.checkpoint
    }
    /// How the last save, open or recovery that ran in this session ended (#367).
    pub(crate) fn last(&self) -> Option<crate::file_cmds::FileOutcome> {
        self.last.clone()
    }
    pub fn append(&mut self, admission: crate::session::PersistentAdmission) -> Result<(), Error> {
        if self.closed {
            return Err(Error::new(ErrorKind::Conflict, "session recovery was closed"));
        }
        self.stop_compacting();
        if self.recovery_required {
            return Err(Error::new(ErrorKind::Conflict, "recovery journal needs a checkpoint; save before editing"));
        }
        let sequence = self.sequence.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "recovery sequence overflow"))?;
        let cancel = TransferCancel::default();
        let (frame, next) = admission.into_replay().into_plan(self.checkpoint, sequence, &self.assets, self.capability, &cancel, &self.metrics)?;
        let limit = match self.capability {
            StorageCapability::SmallV1 => nodecraft_format::journal::MAX_JOURNAL_BYTES as u64,
            StorageCapability::StreamingV2 => nodecraft_format::MAX_STREAM_JOURNAL_BYTES,
        };
        let bytes = self
            .journal_bytes
            .checked_add(frame.byte_len())
            .filter(|n| *n <= limit)
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "recovery journal is full; save before editing"))?;
        if self.capability == StorageCapability::StreamingV2
            && bytes.checked_sub(self.checkpoint_bytes).is_none_or(|tail| tail > nodecraft_format::MAX_STREAM_TAIL_BYTES)
        {
            return Err(Error::new(ErrorKind::Conflict, "recovery tail is full; save before editing"));
        }
        // Planning is reversible; the host call can partially write and must latch first.
        self.recovery_required = true;
        guard(|| self.store.get()?.append_plan(&frame, &cancel, &self.metrics))?;
        self.assets = next;
        self.sequence = sequence;
        self.journal_bytes = bytes;
        self.recovery_required = false;
        Ok(())
    }
    /// Saves at `state`. With a `runner` and a `Send` storage, the file work runs there and this
    /// returns `Poll::Pending`; [`Self::settle`] finishes it. Otherwise it runs inline.
    pub fn save(
        &mut self,
        document: &Project,
        assets: &AssetStore,
        retained: &BTreeSet<Blake3>,
        state: u64,
        target: SaveTarget,
        runner: Option<&dyn SaveRunner>,
    ) -> Result<Poll<bool>, Error> {
        let SaveTarget { location, overwrite } = target;
        self.idle()?;
        self.stop_compacting();
        if let Some(reason) = self.read_only
            && location.as_ref().is_none_or(|location| Some(location) == self.location.as_ref())
        {
            return Err(nodecraft_format::read_only::source(reason));
        }
        let location = location.or_else(|| self.location.clone()).ok_or_else(|| Error::new(ErrorKind::Conflict, "save_as needs an explicit location"))?;
        let epoch = self.epoch.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "checkpoint epoch overflow"))?;
        // Before anything is written, history spills included (#367).
        self.preflight_save(document, assets, retained, epoch, &location)?;
        let snapshot = Snapshot { project: document.clone(), assets: assets.clone(), epoch };
        let retained = retained.clone();
        let control = Control::new(FilePhase::Preparing);
        let (capability, metrics) = (self.capability, self.metrics.clone());
        let work = {
            let control = control.clone();
            move |storage: &mut dyn ProjectStorage| {
                let result = guard(|| {
                    storage.allow_overwrite(overwrite);
                    let written = write(storage, &snapshot, &retained, capability, &location, &control, &metrics);
                    storage.allow_overwrite(false);
                    written
                });
                Outcome::Saved { location, epoch, state, result }
            }
        };
        match self.run(FileOperationKind::Save, control, runner, work)? {
            Poll::Pending => Ok(Poll::Pending),
            Poll::Ready(Settled::Saved(ready)) => Ok(Poll::Ready(ready)),
            Poll::Ready(Settled::Opened(_) | Settled::Recovered(_)) => Err(Error::new(ErrorKind::Internal, "a save finished as an open")),
        }
    }
    /// The advisory disk-space check before a save (#367): refuses only when the platform
    /// reports less free space than the save's inventory needs, and stays out of the way when it
    /// can't tell. The inventory adds what the save writes in the private workspace before the
    /// archive: copies of media not yet verified there (history roots included) and the pack
    /// compaction writes. A save that passes can still run out of room; that write error is
    /// handled where it happens, before the destination is replaced.
    fn preflight_save(
        &mut self,
        document: &Project,
        assets: &AssetStore,
        retained: &BTreeSet<Blake3>,
        epoch: u64,
        location: &StorageLocation,
    ) -> Result<(), Error> {
        match self.save_inventory(document, assets, retained, epoch, location)? {
            Some((inventory, probe)) => inventory.check(&probe),
            None => Ok(()),
        }
    }
    /// [`Self::save_inventory`] for the next save, to `location` or the current file.
    pub(crate) fn next_save_inventory(
        &mut self,
        document: &Project,
        assets: &AssetStore,
        retained: &BTreeSet<Blake3>,
        location: Option<StorageLocation>,
    ) -> Result<Option<(SpaceInventory, nodecraft_format::space::SpaceProbe)>, Error> {
        let Some(location) = location.or_else(|| self.location.clone()) else { return Ok(None) };
        let epoch = self.epoch.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "checkpoint epoch overflow"))?;
        self.save_inventory(document, assets, retained, epoch, &location)
    }
    /// What a save of `document` to `location` would write, and the free space reported for it:
    /// the inventory [`Self::preflight_save`] checks. `None` when nothing is checked (not native
    /// storage, no free space reported, or an estimate that can't be made).
    pub(crate) fn save_inventory(
        &mut self,
        document: &Project,
        assets: &AssetStore,
        retained: &BTreeSet<Blake3>,
        epoch: u64,
        location: &StorageLocation,
    ) -> Result<Option<(SpaceInventory, nodecraft_format::space::SpaceProbe)>, Error> {
        // The storage is away while the journal is compacted, and nobody waits for an estimate.
        if self.capability != StorageCapability::StreamingV2 || self.compaction.is_some() {
            return Ok(None);
        }
        let probe = guard(|| Ok(self.store.get()?.space_probe(location)))?;
        if probe.destination_free.is_none() && probe.recovery_free.is_none() {
            return Ok(None);
        }
        // An estimate that can't be made leaves the real error to the save itself.
        let Ok(bytes) = ArchivePlan::estimate_bytes(document, assets, epoch, self.capability) else { return Ok(None) };
        // Unknown housekeeping (the store is busy verifying, say) adds nothing rather than a guess.
        let output = assets.output_space(document, retained).ok().flatten().unwrap_or_default();
        // Saving over an existing file frees it at publication, before the checkpoint.
        let mut inventory = SpaceInventory::save(bytes, probe.existing_bytes)?
            .with_verified_copies(output.verified_copies)
            // The journal file as it is on disk; unknown counts as none (the larger charge).
            .with_journal_replaced(guard(|| Ok(self.store.get()?.journal_bytes()))?.unwrap_or(0))
            .with_cleanup_debt(output.cleanup_debt);
        if let Some(pack) = output.compaction {
            inventory = inventory.with_compaction(pack);
        }
        Ok(Some((inventory, probe)))
    }
    /// [`Self::preflight_save`] for an open: the file's private copy and its checkpoint. An
    /// older-format file's rewrite is checked inside the open, once it is known.
    fn preflight_open(&mut self, location: &StorageLocation) -> Result<(), Error> {
        if self.capability != StorageCapability::StreamingV2 {
            return Ok(());
        }
        let storage = self.store.get()?;
        let probe = guard(|| Ok(storage.space_probe(location)))?;
        let Some(bytes) = probe.existing_bytes else { return Ok(()) };
        let debt = guard(|| Ok(storage.asset_context()))?.and_then(|context| context.cleanup_debt().ok()).unwrap_or(0);
        let journal = guard(|| Ok(storage.journal_bytes()))?.unwrap_or(0);
        SpaceInventory::open(bytes)?.with_journal_replaced(journal).with_cleanup_debt(debt).check(&probe)
    }
    fn idle(&self) -> Result<(), Error> {
        match self.pending.as_ref().map(|pending| pending.kind) {
            None => Ok(()),
            Some(FileOperationKind::Save) => Err(Error::new(ErrorKind::Busy, "a save is already in progress")),
            Some(FileOperationKind::Open) => Err(Error::new(ErrorKind::Busy, "a project is still opening")),
            Some(FileOperationKind::Recover) => Err(Error::new(ErrorKind::Busy, "recovered work is still being restored")),
        }
    }
    /// Runs `work` on `runner` when there is one and the storage is `Send`, else inline. Either
    /// way its outcome goes through [`Self::finish`], so both paths publish the same state.
    fn run(&mut self, kind: FileOperationKind, control: Control, runner: Option<&dyn SaveRunner>, work: impl Work) -> Result<Poll<Settled>, Error> {
        // Browser asset sources aren't `Send`; the web host has no runner and works inline.
        #[cfg(target_arch = "wasm32")]
        let _ = (runner, kind);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(runner) = runner {
            match std::mem::replace(&mut self.store, Store::Lent) {
                Store::Sendable(mut storage) => {
                    let (sender, done) = mpsc::sync_channel(1);
                    let job = crate::save_runner::SaveJob::new(move || {
                        let outcome = work(storage.as_mut());
                        // A closed receiver means the session is gone; the storage drops here.
                        let _ = sender.send(Done { storage, outcome });
                    });
                    let refused = runner.spawn(job).err();
                    self.pending = Some(Pending { done, kind, control });
                    let Some(job) = refused else { return Ok(Poll::Pending) };
                    job.run();
                    return self.settle(true).unwrap_or_else(|| Err(Error::new(ErrorKind::Internal, "the file operation did not finish"))).map(Poll::Ready);
                }
                other => self.store = other,
            }
        }
        let outcome = work(self.store.get()?);
        self.finish(outcome, &control).map(Poll::Ready)
    }
    /// Asks the pending operation to stop; `false` when there is none.
    pub fn cancel(&self) -> bool {
        self.pending.as_ref().map(|pending| pending.control.cancel.cancel()).is_some()
    }
    /// Takes over whether the project's file can be written, and logs why not, without its name.
    fn set_access(&mut self, how: &str, access: ProjectAccess) {
        self.read_only = access.read_only();
        match self.read_only {
            Some(reason) if reason.expected() => log::info!("project {how} read-only: {}", reason.for_log()),
            Some(reason) => log::warn!("project {how} read-only: {}", reason.for_log()),
            None => {}
        }
    }
    fn publish(&mut self, location: StorageLocation, epoch: u64, state: u64, published: Published) -> bool {
        self.location = Some(location);
        self.set_access("saved", published.access);
        self.saved_state = Some(state);
        self.file = Some(published.file);
        self.epoch = epoch;
        self.recovery_required = true;
        if let Some(adopted) = published.adopted {
            self.adopt(adopted);
        }
        !self.recovery_required
    }
    /// Finishes a background save or open: `None` while none is pending or (without `wait`) it
    /// is still running, else its outcome.
    pub fn settle(&mut self, wait: bool) -> Option<Result<Settled, Error>> {
        let pending = self.pending.as_ref()?;
        let done = if wait {
            pending.done.recv().ok()
        } else {
            match pending.done.try_recv() {
                Ok(done) => Some(done),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => None,
            }
        };
        let pending = self.pending.take()?;
        let Some(done) = done else {
            // The runner dropped the job unrun, and the storage with it: nothing more can be
            // journalled. The journal on disk still holds every edit up to this save.
            self.recovery_required = true;
            let what = match pending.kind {
                FileOperationKind::Save => "the save",
                FileOperationKind::Open => "opening the project",
                FileOperationKind::Recover => "recovering the work",
            };
            let error = Error::new(ErrorKind::Internal, format!("{what} stopped before it finished; restart NodeCraft to recover your work"));
            self.last = Some(crate::file_cmds::FileOutcome { kind: pending.kind, error: Some(error.clone()) });
            return Some(Err(error));
        };
        self.store = Store::Sendable(done.storage);
        Some(self.finish(done.outcome, &pending.control))
    }
    /// Publishes a finished operation. One stopped by `file.cancel` reports the cancellation:
    /// nothing was published, so what was there before still is. Any other failure keeps its
    /// own error, even when a cancel was asked for after it.
    fn finish(&mut self, outcome: Outcome, control: &Control) -> Result<Settled, Error> {
        let kind = match &outcome {
            Outcome::Saved { .. } => FileOperationKind::Save,
            Outcome::Opened { .. } | Outcome::Copied { .. } => FileOperationKind::Open,
            Outcome::Recovered { .. } => FileOperationKind::Recover,
        };
        let result = self.finish_outcome(outcome, control);
        if result.is_ok() {
            self.read_baseline();
        }
        self.last = Some(crate::file_cmds::FileOutcome { kind, error: result.as_ref().err().cloned() });
        result
    }
    fn finish_outcome(&mut self, outcome: Outcome, control: &Control) -> Result<Settled, Error> {
        let cancelled = |error: &Error| control.cancelled() && TransferCancel::is_cancellation(error);
        match outcome {
            Outcome::Saved { location, epoch, state, result } => match result {
                Ok(published) => Ok(Settled::Saved(self.publish(location, epoch, state, published))),
                Err(error) if cancelled(&error) => Err(Error::new(ErrorKind::Conflict, "the save was cancelled; the file is unchanged")),
                Err(error) => Err(error),
            },
            Outcome::Opened { location, state, result } => match result {
                Ok(opened) => Ok(Settled::Opened(Box::new(self.opened(location, state, opened)))),
                Err(failure) => {
                    if failure.latch {
                        // The replacement checkpoint is published: the old live document can
                        // no longer journal against it.
                        self.recovery_required = true;
                        return Err(failure.error);
                    }
                    if cancelled(&failure.error) {
                        return Err(Error::new(ErrorKind::Conflict, "opening was cancelled; the current project is unchanged"));
                    }
                    Err(failure.error)
                }
            },
            Outcome::Copied { result } => match result {
                Ok(restored) => {
                    let document = self.recovered(None, restored);
                    self.held = COPY_CHANGES;
                    Ok(Settled::Recovered(Box::new(document)))
                }
                Err(error) if cancelled(&error) => Err(Error::new(ErrorKind::Conflict, "opening was cancelled; the current project is unchanged")),
                Err(error) => Err(error),
            },
            Outcome::Recovered { location, result } => match result {
                Ok(restored) => Ok(Settled::Recovered(Box::new(self.recovered(location, restored)))),
                Err(error) if cancelled(&error) => Err(Error::new(ErrorKind::Conflict, "recovering was cancelled; the current project is unchanged")),
                Err(error) => Err(error),
            },
        }
    }
    /// Unknown, not wrong, when the storage can't say.
    fn read_baseline(&mut self) {
        let store = &mut self.store;
        let baseline = guard(|| Ok(store.get()?.baseline())).ok().flatten();
        self.baseline = self.location.as_ref().and(baseline);
    }
    fn recovered(&mut self, location: Option<StorageLocation>, restored: Restored) -> OpenedDocument {
        self.adopt(restored.adopted);
        self.location = location;
        self.read_only = None;
        self.saved_state = None;
        self.file = None;
        self.epoch = restored.document.snapshot.epoch;
        restored.document
    }
    fn opened(&mut self, location: StorageLocation, state: u64, opened: Opened) -> OpenedDocument {
        // One given a new identity isn't the file's any more until it is saved.
        self.file = opened.document.migration.is_none().then_some(opened.adopted.identity);
        self.adopt(opened.adopted);
        self.location = Some(location);
        self.set_access("opened", opened.access);
        self.saved_state = opened.document.migration.is_none().then_some(state);
        self.epoch = opened.document.snapshot.epoch;
        opened.document
    }
    /// Opens `location` as the document at `state`. With a `runner` and a `Send` storage, the
    /// file work runs there and this returns [`Poll::Pending`]; [`Self::settle`] finishes
    /// it. Otherwise it runs inline.
    pub fn open(&mut self, location: StorageLocation, state: u64, runner: Option<&dyn SaveRunner>) -> Result<Poll<OpenedDocument>, Error> {
        self.idle()?;
        self.stop_compacting();
        self.preflight_open(&location)?;
        let control = Control::new(FilePhase::Reading);
        let metrics = self.metrics.clone();
        let work = {
            let control = control.clone();
            move |storage: &mut dyn ProjectStorage| {
                let result = read(storage, &location, &control, &metrics);
                Outcome::Opened { location, state, result }
            }
        };
        match self.run(FileOperationKind::Open, control, runner, work)? {
            Poll::Pending => Ok(Poll::Pending),
            Poll::Ready(Settled::Opened(snapshot)) => Ok(Poll::Ready(*snapshot)),
            Poll::Ready(Settled::Saved(_) | Settled::Recovered(_)) => Err(Error::new(ErrorKind::Internal, "an open finished as a save")),
        }
    }
    /// Adopts `snapshot` (work recovered from an earlier session's journal) as the session's new
    /// checkpoint, at `location` (the file the earlier session had, if any) and unsaved (#408,
    /// #367). Its media are copied into `context` (this session's workspace) first. With a
    /// `runner` and a `Send` storage the work runs there and this returns [`Poll::Pending`];
    /// [`Self::settle`] finishes it. Otherwise it runs inline. Either way nothing is adopted
    /// until the checkpoint is published, so a failure or a cancel before that keeps the
    /// current project and its journal. The file's baseline is what the earlier session last saw
    /// of it, so a save of the recovered work can tell that the file has changed since.
    pub fn recover(
        &mut self,
        snapshot: Snapshot,
        origin: Option<(StorageLocation, Option<FileBaseline>)>,
        context: nodecraft_format::AssetContext,
        runner: Option<&dyn SaveRunner>,
    ) -> Result<Poll<OpenedDocument>, Error> {
        let (location, baseline) = origin.map_or((None, None), |(location, baseline)| (Some(location), baseline));
        self.idle()?;
        self.stop_compacting();
        self.preflight_recover(&snapshot, &context)?;
        let control = Control::new(FilePhase::Preparing);
        let (capability, metrics) = (self.capability, self.metrics.clone());
        let work = {
            let control = control.clone();
            move |storage: &mut dyn ProjectStorage| {
                let result = guard(|| {
                    let restored = restore(storage, snapshot, location.as_ref(), context, capability, None, &control, &metrics)?;
                    if let Some(location) = &location {
                        storage.expect_baseline(location, baseline);
                    }
                    Ok(restored)
                });
                Outcome::Recovered { location, result }
            }
        };
        match self.run(FileOperationKind::Recover, control, runner, work)? {
            Poll::Pending => Ok(Poll::Pending),
            Poll::Ready(Settled::Recovered(document)) => Ok(Poll::Ready(*document)),
            Poll::Ready(Settled::Saved(_) | Settled::Opened(_)) => Err(Error::new(ErrorKind::Internal, "a recovery finished as another operation")),
        }
    }
    /// Whether the journal has grown enough that replacing its frames with a checkpoint is worth
    /// writing the project once: replaying it after a crash would take long, or it takes much
    /// room, or its media ledger is nearly full of media that a checkpoint might take out.
    pub(crate) fn wants_compaction(&self) -> bool {
        const GIB: u64 = 1024 * 1024 * 1024;
        let edits = self.sequence.saturating_sub(self.first);
        if self.closed || self.recovery_required || self.pending.is_some() || self.compaction.is_some() || edits < self.compact_after.max(1) {
            return false;
        }
        // A project with much media costs as much to checkpoint as many edits do to replay.
        let many = COMPACT_EDITS.saturating_add((self.checkpoint_bytes / GIB).saturating_mul(COMPACT_EDITS));
        let tail = self.journal_bytes.saturating_sub(self.checkpoint_bytes);
        let (large, media) = match self.capability {
            StorageCapability::SmallV1 => (16 * 1024 * 1024, nodecraft_format::MAX_TOTAL_ASSET_BYTES as u64),
            StorageCapability::StreamingV2 => (64 * 1024 * 1024, nodecraft_format::asset_source::MAX_LARGE_TOTAL_ASSET_BYTES),
        };
        let ledger = ledger_fills(self.assets.len() as u64, self.base.0, nodecraft_format::MAX_ASSETS as u64)
            || ledger_fills(self.assets.byte_len(), self.base.1, media);
        edits >= many || (tail >= large && tail >= self.checkpoint_bytes / 2) || (edits >= COMPACT_EDITS / 10 && ledger)
    }
    /// Replaces the journal's frames with a checkpoint of `document`, which every edit so far is
    /// in, without writing the project file: it stays as unsaved as it was. On `runner` this
    /// returns at once and [`Self::settle_compaction`] takes the result in; without one it runs
    /// here, and only for the small storage of a host that has no threads. Whether one was made
    /// or started. A failure keeps the journal as it was.
    pub(crate) fn compact(
        &mut self,
        document: &Project,
        assets: &AssetStore,
        retained: &BTreeSet<Blake3>,
        runner: Option<&dyn SaveRunner>,
    ) -> Result<bool, Error> {
        self.idle()?;
        if self.closed || self.recovery_required || self.compaction.is_some() {
            return Ok(false);
        }
        let snapshot = Snapshot { project: document.clone(), assets: assets.clone(), epoch: self.epoch };
        let context = snapshot.assets.context().clone();
        if let Err(error) = self.preflight_recover(&snapshot, &context) {
            self.compaction_failed();
            return Err(error);
        }
        let changes = self.unsaved_changes();
        let cancel = TransferCancel::default();
        let work = {
            let (capability, metrics, retained, cancel) = (self.capability, self.metrics.clone(), retained.clone(), cancel.clone());
            move |storage: &mut dyn ProjectStorage| -> Result<CheckpointState, Error> {
                guard(|| {
                    // As a save does before it replaces the generation that history's media are in.
                    snapshot.assets.verify_retained(&retained, &cancel, &metrics)?;
                    let archive = ArchivePlan::prepare(&snapshot, capability, &cancel, &metrics)?;
                    let checkpoint = CheckpointPlan::of_unsaved(archive, changes)?;
                    let adopted = CheckpointState::prepare(&checkpoint)?;
                    cancel.check()?;
                    storage.checkpoint_plan(&checkpoint, &cancel, &metrics)?;
                    Ok(adopted)
                })
            }
        };
        #[cfg(target_arch = "wasm32")]
        let _ = (runner, cancel);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(runner) = runner {
            return match std::mem::replace(&mut self.store, Store::Lent) {
                Store::Sendable(mut storage) => {
                    let (sender, done) = mpsc::sync_channel(1);
                    let job = crate::save_runner::SaveJob::new(move || {
                        let result = work(storage.as_mut());
                        let _ = sender.send((storage, result));
                    });
                    let refused = runner.spawn(job).err();
                    self.compaction = Some(Compaction { done, cancel, changes });
                    if let Some(job) = refused {
                        // No thread for it now. It is housekeeping: stop it before it copies anything.
                        if let Some(compaction) = &self.compaction {
                            compaction.cancel.cancel();
                        }
                        job.run();
                        self.settle_compaction(true);
                        return Ok(false);
                    }
                    Ok(true)
                }
                other => {
                    self.store = other;
                    Ok(false)
                }
            };
        }
        if self.capability != StorageCapability::SmallV1 {
            return Ok(false);
        }
        let result = work(self.store.get()?);
        self.compacted(result, changes).map(|()| true)
    }
    /// Takes in a compaction that has finished, or with `wait` once it has.
    pub(crate) fn settle_compaction(&mut self, wait: bool) {
        let Some(compaction) = &self.compaction else { return };
        let done = if wait {
            compaction.done.recv().ok()
        } else {
            match compaction.done.try_recv() {
                Ok(done) => Some(done),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => None,
            }
        };
        let Some(compaction) = self.compaction.take() else { return };
        let Some((storage, result)) = done else {
            // The storage went with the job. The journal on disk still holds every edit.
            self.recovery_required = true;
            return;
        };
        self.store = Store::Sendable(storage);
        // A failure changed nothing: the journal still has its frames.
        let _ = self.compacted(result, compaction.changes);
    }
    /// Stops a compaction because something needs the storage now. It ends at its next step, with
    /// the journal as it was, or finishes if it was already publishing.
    pub(crate) fn stop_compacting(&mut self) {
        if let Some(compaction) = &self.compaction {
            compaction.cancel.cancel();
            self.settle_compaction(true);
        }
    }
    pub(crate) fn compacting(&self) -> bool {
        self.compaction.is_some()
    }
    fn compacted(&mut self, result: Result<CheckpointState, Error>, changes: u64) -> Result<(), Error> {
        match result {
            Ok(adopted) => {
                self.adopt(adopted);
                self.held = changes;
                Ok(())
            }
            Err(error) => {
                if !TransferCancel::is_cancellation(&error) {
                    self.compaction_failed();
                }
                Err(error)
            }
        }
    }
    fn compaction_failed(&mut self) {
        self.compact_after = self.sequence.saturating_sub(self.first).saturating_add(COMPACT_EDITS / 5);
    }
    /// The changes since the last save that the journal holds.
    fn unsaved_changes(&self) -> u64 {
        self.held.saturating_add(self.sequence.saturating_sub(self.first))
    }
    /// Asks the storage something outside a file operation; refused while one runs.
    pub fn with_storage<T>(&mut self, ask: impl FnOnce(&mut dyn ProjectStorage) -> Result<T, Error>) -> Result<T, Error> {
        self.idle()?;
        self.stop_compacting();
        let storage = self.store.get()?;
        guard(|| ask(storage))
    }
    /// Opens a kept state as an untitled, unsaved project, as [`Self::recover`] adopts recovered
    /// work: nothing is replaced until its checkpoint is published.
    pub fn open_copy(
        &mut self,
        from: CopyFrom,
        context: nodecraft_format::AssetContext,
        runner: Option<&dyn SaveRunner>,
    ) -> Result<Poll<Box<OpenedDocument>>, Error> {
        self.idle()?;
        self.stop_compacting();
        // An earlier save or a recovery copy is read, and its room checked, with the rest of the work.
        if let CopyFrom::Snapshot(snapshot) = &from {
            self.preflight_recover(snapshot, &context)?;
        }
        let control = Control::new(FilePhase::Preparing);
        let (capability, metrics) = (self.capability, self.metrics.clone());
        let work = {
            let control = control.clone();
            move |storage: &mut dyn ProjectStorage| {
                let result = guard(|| {
                    let snapshot = match from {
                        CopyFrom::Snapshot(snapshot) => *snapshot,
                        CopyFrom::EarlierSave { location, id } => storage.earlier_save(&location, &id, &control.cancel, &metrics)?,
                        CopyFrom::KeptCopy { id } => storage.kept_copy(&id, &control.cancel, &metrics)?,
                    };
                    restore(storage, snapshot, None, context, capability, Some(COPY_CHANGES), &control, &metrics)
                });
                Outcome::Copied { result }
            }
        };
        match self.run(FileOperationKind::Open, control, runner, work)? {
            Poll::Pending => Ok(Poll::Pending),
            Poll::Ready(Settled::Recovered(document)) => Ok(Poll::Ready(document)),
            Poll::Ready(Settled::Saved(_) | Settled::Opened(_)) => Err(Error::new(ErrorKind::Internal, "a copy opened as another operation")),
        }
    }
    /// [`Self::preflight_save`] for a recovery: the media copied into this workspace and the new
    /// checkpoint, on the recovery drive, which is all it writes (titled or not).
    fn preflight_recover(&mut self, snapshot: &Snapshot, context: &nodecraft_format::AssetContext) -> Result<(), Error> {
        if self.capability != StorageCapability::StreamingV2 {
            return Ok(());
        }
        let storage = self.store.get()?;
        let Some(free) = guard(|| Ok(storage.recovery_free()))? else { return Ok(()) };
        let Ok(bytes) = ArchivePlan::estimate_bytes(&snapshot.project, &snapshot.assets, snapshot.epoch, self.capability) else { return Ok(()) };
        // Every byte held outside this workspace is copied in; already here, nothing is.
        let copies = if snapshot.assets.context().same(context) { 0 } else { snapshot.assets.total_logical_bytes() };
        let debt = context.cleanup_debt().unwrap_or(0);
        let journal = guard(|| Ok(storage.journal_bytes()))?.unwrap_or(0);
        let probe = nodecraft_format::space::SpaceProbe { recovery_free: Some(free), ..Default::default() };
        SpaceInventory::recover(bytes, copies)?.with_journal_replaced(journal).with_cleanup_debt(debt).check(&probe)
    }
    /// Adopts `snapshot` as the session's new checkpoint inline, at `location` and unsaved: a
    /// joiner's shared project (#698, #714), whose media are already in this workspace.
    pub fn adopt_recovered(&mut self, snapshot: &Snapshot, location: Option<StorageLocation>) -> Result<(), Error> {
        self.stop_compacting();
        let cancel = TransferCancel::default();
        let archive = ArchivePlan::prepare(snapshot, self.capability, &cancel, &self.metrics)?;
        let checkpoint = CheckpointPlan::new(archive)?;
        let adopted = CheckpointState::prepare(&checkpoint)?;
        guard(|| self.store.get()?.checkpoint_plan(&checkpoint, &cancel, &self.metrics))?;
        self.adopt(adopted);
        self.location = location;
        self.read_only = None;
        self.saved_state = None;
        self.file = None;
        self.epoch = snapshot.epoch;
        self.read_baseline();
        Ok(())
    }
    pub fn close(&mut self, state: u64, discard_dirty: bool) -> Result<(), Error> {
        if self.saved_state != Some(state) && !discard_dirty {
            return Err(Error::new(ErrorKind::Conflict, "save changes or explicitly discard them before closing recovery"));
        }
        self.stop_compacting();
        self.recovery_required = true;
        guard(|| self.store.get()?.flush())?;
        guard(|| self.store.get()?.discard())?;
        self.closed = true;
        self.recovery_required = true;
        Ok(())
    }
}
