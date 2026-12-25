//! Platform storage boundary. Errors are public-safe and never contain a path or document data.
use crate::asset_source::{StreamMetrics, TransferCancel};
use crate::{ArchivePlan, AssetContext, CheckpointPlan, FileBaseline, MAX_ARCHIVE_BYTES, Snapshot, StorageCapability, invalid, journal::MAX_JOURNAL_BYTES};
use nodecraft_types::{Blake3, Error, ErrorKind};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StorageLocation {
    /// Native APIs retain non-UTF8 paths. JSON command paths are explicitly UTF8.
    Path(PathBuf),
    /// Browser persistence adapters may interpret this as an opaque handle/key.
    Key(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProjectAccess {
    #[default]
    ReadWrite,
    ReadOnly(crate::ReadOnlyReason),
}
impl ProjectAccess {
    /// Why it can't be written; `None` where it can.
    pub fn read_only(self) -> Option<crate::ReadOnlyReason> {
        match self {
            Self::ReadWrite => None,
            Self::ReadOnly(reason) => Some(reason),
        }
    }
}

#[derive(Debug)]
pub struct LoadedProject {
    pub bytes: Vec<u8>,
    pub access: ProjectAccess,
}

/// An admitted graph plus the exact immutable archive chosen for its first checkpoint.
/// Only storage protocol constructors can pair them; commit_open remains infallible.
pub struct PreparedSnapshot {
    snapshot: Snapshot,
    checkpoint: CheckpointPlan,
    access: ProjectAccess,
}
impl PreparedSnapshot {
    pub fn into_parts(self) -> (Snapshot, CheckpointPlan, ProjectAccess) {
        (self.snapshot, self.checkpoint, self.access)
    }
}

impl StorageLocation {
    pub fn from_command(value: String) -> Result<Self, Error> {
        if value.is_empty() || value.len() > 4096 || value.contains('\0') {
            return Err(invalid("location must contain 1 to 4096 bytes without NUL"));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Ok(Self::Path(value.into()))
        }
        #[cfg(target_arch = "wasm32")]
        {
            Ok(Self::Key(value))
        }
    }
}

/// What a project file held before one of its saves ([`ProjectStorage::earlier_saves`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EarlierSave {
    pub id: String,
    /// When it was saved, in milliseconds since 1970.
    pub saved_ms: u64,
    pub cards: u32,
    pub canvases: u32,
    pub bytes: u64,
}

/// Unsaved work of a session that ended uncleanly, kept beside the recovery journal
/// ([`ProjectStorage::kept_copies`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptCopy {
    /// Names this copy, and no other that takes its place later.
    pub id: String,
    /// Its file in the recovery folder.
    pub name: String,
    pub bytes: u64,
    /// When its last change was made, in milliseconds since 1970, where the file says.
    pub changed_ms: Option<u64>,
}

/// A storage instance belongs to one session. `save`/`checkpoint` errors MUST mean that the
/// replacement was not published. Success means published (not a guarantee against hardware
/// failure). An append error may have written a partial or complete frame; stop appending and
/// checkpoint before proceeding. Implementations must enforce the same byte limits as codecs.
pub trait ProjectStorage {
    /// Stable, private identity scope for a source location. Native hosts canonicalize
    /// aliases; opaque hosts use their exact key. No location text enters the document.
    fn project_identity_scope(&self, location: &StorageLocation) -> Result<Blake3, Error> {
        location_identity(location)
    }
    /// Explicit capability: absence preserves the frozen bounded byte implementation.
    fn capability(&self) -> StorageCapability {
        StorageCapability::SmallV1
    }
    fn asset_context(&self) -> Option<AssetContext> {
        None
    }
    fn prepare_open_snapshot(&mut self, location: &StorageLocation, cancel: &TransferCancel, _metrics: &StreamMetrics) -> Result<PreparedSnapshot, Error> {
        cancel.check()?;
        let loaded = self.prepare_open(location)?;
        let (snapshot, archive) = ArchivePlan::from_small_open(loaded.bytes)?;
        let checkpoint = CheckpointPlan::new(archive)?;
        Ok(PreparedSnapshot { snapshot, checkpoint, access: loaded.access })
    }
    /// Defaults reject a large/lazy plan BEFORE any source read or legacy write call.
    fn save_plan(&mut self, location: &StorageLocation, plan: &ArchivePlan, cancel: &TransferCancel, _metrics: &StreamMetrics) -> Result<ProjectAccess, Error> {
        cancel.check()?;
        self.save_with_access(location, plan.small_bytes()?)
    }
    fn checkpoint_plan(&mut self, plan: &CheckpointPlan, cancel: &TransferCancel, _metrics: &StreamMetrics) -> Result<(), Error> {
        cancel.check()?;
        self.checkpoint(plan.small_bytes()?)
    }
    fn append_plan(&mut self, plan: &crate::FramePlan, cancel: &TransferCancel, _metrics: &StreamMetrics) -> Result<(), Error> {
        cancel.check()?;
        self.append(plan.small_bytes()?)
    }
    /// What `location` held before each of its last saves, newest first; none where the host keeps
    /// no earlier saves.
    fn earlier_saves(&mut self, _location: &StorageLocation) -> Result<Vec<EarlierSave>, Error> {
        Ok(Vec::new())
    }
    /// Reads one of [`Self::earlier_saves`], without making it the active project.
    fn earlier_save(&mut self, _location: &StorageLocation, _id: &str, _cancel: &TransferCancel, _metrics: &StreamMetrics) -> Result<crate::Snapshot, Error> {
        Err(Error::new(ErrorKind::Unsupported, "earlier saves are not kept here"))
    }
    /// The unsaved work kept from sessions that ended uncleanly, the last changed first; none where
    /// the host keeps no copies.
    fn kept_copies(&mut self) -> Result<Vec<KeptCopy>, Error> {
        Ok(Vec::new())
    }
    /// Reads one of [`Self::kept_copies`] as far as it can be read, and leaves it as it is.
    fn kept_copy(&mut self, _id: &str, _cancel: &TransferCancel, _metrics: &StreamMetrics) -> Result<crate::Snapshot, Error> {
        Err(Error::new(ErrorKind::Unsupported, "recovery copies are not kept here"))
    }
    /// Deletes one of [`Self::kept_copies`] for good.
    fn delete_kept_copy(&mut self, _id: &str) -> Result<(), Error> {
        Err(Error::new(ErrorKind::Unsupported, "recovery copies are not kept here"))
    }
    /// Keeps one of [`Self::earlier_saves`] through the next save, which could otherwise let it go
    /// to make room: for a host that saves the project first and then opens that one. After the save
    /// [`Self::earlier_save`] finds it whichever file the project went to.
    fn hold_earlier_save(&mut self, _location: &StorageLocation, _id: &str) -> Result<(), Error> {
        Err(Error::new(ErrorKind::Unsupported, "earlier saves are not kept here"))
    }
    /// Deletes the earlier saves of `location`, and says how many there were.
    fn forget_earlier_saves(&mut self, _location: &StorageLocation) -> Result<usize, Error> {
        Ok(0)
    }
    /// The recovery journal's size on disk now, for the space inventory's journal replace
    /// (#367). `None` where there is no journal file or it can't be told.
    fn journal_bytes(&self) -> Option<u64> {
        None
    }
    /// Free space on the volumes a save to, or an open of, `location` writes to, for the
    /// advisory preflight in [`crate::space`] (#367). Hosts without a filesystem (the browser,
    /// memory) report nothing, and nothing is checked. Must not block on the location itself.
    fn space_probe(&self, _location: &StorageLocation) -> crate::space::SpaceProbe {
        crate::space::SpaceProbe::default()
    }
    /// Free space on the volume holding the recovery journal and its workspace, for work that
    /// writes only there (adopting recovered work, #367), whatever file it belongs to. `None`
    /// where it can't be told, and then nothing is checked.
    fn recovery_free(&self) -> Option<u64> {
        None
    }
    /// What the active project's file held when it was last read or written here, where the host
    /// can tell that something else changed it since. `None` is never a promise that nothing did.
    fn baseline(&self) -> Option<FileBaseline> {
        None
    }
    /// Declares that the document now descends from what `location` held at `baseline`, though this
    /// storage didn't read it: recovered work belongs to a file an earlier session had open. An
    /// unknown baseline takes the file as it is now, by its metadata.
    fn expect_baseline(&mut self, _location: &StorageLocation, _baseline: Option<FileBaseline>) {}
    /// Whether saves may replace a project file that something else changed. Off until allowed;
    /// otherwise such a save fails with [`crate::is_changed_on_disk`] and publishes nothing.
    /// Locking/read-only wrappers must forward this method as well as [`Self::baseline`].
    fn allow_overwrite(&mut self, _allow: bool) {}
    fn load(&mut self, location: &StorageLocation) -> Result<Vec<u8>, Error>;
    /// Stage a location without releasing the active destination. Locking/read-only hosts
    /// must implement this protocol; defaults suit writable hosts without location locks.
    fn prepare_open(&mut self, location: &StorageLocation) -> Result<LoadedProject, Error> {
        self.load(location).map(|bytes| LoadedProject { bytes, access: ProjectAccess::ReadWrite })
    }
    /// Infallible publication hook: no fallible I/O, allocation or new validation may occur here.
    fn commit_open(&mut self) {}
    /// Drop only the candidate; preserve the active destination after a failed transition.
    fn cancel_open(&mut self) {}
    fn save(&mut self, location: &StorageLocation, archive: &[u8]) -> Result<(), Error>;
    /// Success always means published. A locking host may lose writable capability
    /// after publication; report it without turning the completed save into an error.
    /// Locking/read-only wrappers must forward this method as well as staged open.
    fn save_with_access(&mut self, location: &StorageLocation, archive: &[u8]) -> Result<ProjectAccess, Error> {
        self.save(location, archive).map(|()| ProjectAccess::ReadWrite)
    }
    fn checkpoint(&mut self, recovery: &[u8]) -> Result<(), Error>;
    fn append(&mut self, frame: &[u8]) -> Result<(), Error>;
    /// Flush the recovery durability window. Native storage also group-syncs in the background.
    fn flush(&mut self) -> Result<(), Error> {
        Ok(())
    }
    /// Explicit clean-close/discard boundary; never silently delete unknown host recovery data.
    fn discard(&mut self) -> Result<(), Error> {
        Err(Error::new(ErrorKind::Unsupported, "recovery discard is not supported by this host"))
    }
}

fn location_identity(location: &StorageLocation) -> Result<Blake3, Error> {
    let (tag, bytes): (&[u8], &[u8]) = match location {
        StorageLocation::Path(path) => (b"path", path.as_os_str().as_encoded_bytes()),
        StorageLocation::Key(key) => (b"key", key.as_bytes()),
    };
    if bytes.is_empty() || bytes.len() > 4096 || bytes.contains(&0) {
        return Err(invalid("project identity location must contain 1 to 4096 bytes without NUL"));
    }
    let mut hash = blake3::Hasher::new_derive_key("NodeCraft legacy project location v1");
    hash.update(tag);
    hash.update(bytes);
    Ok(Blake3::from_bytes(*hash.finalize().as_bytes()))
}

/// Deterministic storage for tests and hosts that manage persistence outside Rust filesystem APIs.
#[derive(Default)]
pub struct MemoryStorage {
    pub files: BTreeMap<StorageLocation, Vec<u8>>,
    pub recovery: Vec<u8>,
}
impl ProjectStorage for MemoryStorage {
    fn load(&mut self, location: &StorageLocation) -> Result<Vec<u8>, Error> {
        let bytes = self.files.get(location).ok_or_else(|| Error::new(ErrorKind::NotFound, "project does not exist"))?;
        if bytes.len() > MAX_ARCHIVE_BYTES {
            return Err(invalid("project exceeds archive size limit"));
        }
        Ok(bytes.clone())
    }
    fn save(&mut self, location: &StorageLocation, archive: &[u8]) -> Result<(), Error> {
        if archive.len() > MAX_ARCHIVE_BYTES {
            return Err(invalid("project exceeds archive size limit"));
        }
        self.files.insert(location.clone(), archive.to_vec());
        Ok(())
    }
    fn checkpoint(&mut self, recovery: &[u8]) -> Result<(), Error> {
        if recovery.len() > MAX_JOURNAL_BYTES {
            return Err(invalid("recovery exceeds size limit"));
        }
        self.recovery = recovery.to_vec();
        Ok(())
    }
    fn append(&mut self, frame: &[u8]) -> Result<(), Error> {
        if self.recovery.len().saturating_add(frame.len()) > MAX_JOURNAL_BYTES {
            return Err(invalid("recovery file is full; save a checkpoint"));
        }
        self.recovery.extend_from_slice(frame);
        Ok(())
    }
    fn discard(&mut self) -> Result<(), Error> {
        self.recovery.clear();
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod native {
    use super::*;
    use crate::project_locks::{Native, PASSING, Passing, System, numbered, open_patiently};
    use crate::{FileChange, baseline::changed_on_disk};
    use std::{
        fs::{File, OpenOptions, TryLockError},
        io::{Read, Write},
        path::Path,
        sync::{Arc, Mutex},
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };
    mod compaction;
    mod destinations;
    pub(crate) mod durability;
    mod earlier;
    pub use earlier::Limits as EarlierLimits;
    #[cfg(test)]
    mod physical147;
    mod recovery;

    pub const GROUP_SYNC_INTERVAL: Duration = Duration::from_millis(250);
    /// Private recovery paths and per-user canonical destination locks prevent concurrent writers.
    /// Journal bytes become kernel-visible before publication; the worker syncs pending bytes
    /// every 250 ms plus scheduling/filesystem latency. Explicit flush/close closes that window.
    pub struct NativeStorage {
        recovery: PathBuf,
        lock: PathBuf,
        destinations: destinations::Destinations,
        journal: Arc<durability::SharedJournal>,
        worker: Option<JoinHandle<()>>,
        context: AssetContext,
        /// Replaces the platform's free-space report ([`Self::set_space_probe`]).
        space: Option<SpaceReport>,
        /// The state of a file the recovered document descends from ([`ProjectStorage::expect_baseline`]).
        expected: Option<Expected>,
        overwrite: bool,
        /// Where what a save replaces is kept, if the host wants it kept.
        earlier: Option<earlier::Earlier>,
    }
    /// The file recovered work belongs to, though this storage never read it.
    struct Expected {
        named: PathBuf,
        path: PathBuf,
        baseline: FileBaseline,
    }
    /// A file that a save may replace: what it was last known to hold, and its metadata when that
    /// was last confirmed.
    struct Checked {
        baseline: Option<FileBaseline>,
        seen: FileBaseline,
        /// This is another file than the one the baseline was taken from, so it is always read.
        moved: bool,
    }
    impl Checked {
        /// Confirms that the file still holds what it did, reading it only when its metadata has
        /// moved (or has no usable modification time), and again if that moves while it is read.
        fn confirm(&mut self, path: &Path, cancel: &TransferCancel) -> Result<(), Error> {
            const ATTEMPTS: usize = 3;
            for _ in 0..ATTEMPTS {
                if self.seen.check_metadata(path) != FileChange::Changed {
                    return Ok(());
                }
                // Taken first, so a change during the check differs from it.
                self.seen = FileBaseline::of_metadata(path);
                let held = match &self.baseline {
                    Some(baseline) if self.moved => baseline.check_content(path, cancel)?,
                    Some(baseline) => baseline.check(path, cancel)?,
                    None => FileChange::Changed,
                };
                if held == FileChange::Changed {
                    return Err(changed_on_disk());
                }
                if self.seen.still(path) {
                    return Ok(());
                }
            }
            Err(changed_on_disk())
        }
        /// The file at `path`, whose metadata was `before`, got another name. That moves its time of
        /// change, and only that, so what was confirmed still holds without reading it again.
        fn linked(&mut self, before: &FileBaseline, path: &Path) {
            let now = FileBaseline::of_metadata(path);
            if self.seen.same_stamp(before) && now.only_renamed_since(before) {
                self.seen = now;
            }
        }
    }
    /// A host's own free-space report for a location (#367).
    pub type SpaceReport = Arc<dyn Fn(&StorageLocation) -> crate::space::SpaceProbe + Send + Sync>;
    impl NativeStorage {
        /// Reports free space through `report` instead of asking the OS, for every check this
        /// storage makes: the preflights and the checks inside an open. For hosts that budget
        /// their own volumes (a quota'd sandbox, say) and for tests that simulate a full drive.
        pub fn set_space_probe(&mut self, report: SpaceReport) {
            self.space = Some(report);
        }
        /// Bounded startup maintenance only; a scan-window limit does not mean the parent is clean.
        pub fn workspace_maintenance_report(&self) -> Option<crate::native_workspace::SweepReport> {
            self.context.0.workspace.as_ref().map(crate::NativeAssetWorkspace::maintenance_report)
        }
        /// Storage over the journal at `recovery`, with project locks beside it: enough for one
        /// window, a test or a tool. Windows that may open the same projects share a lock folder,
        /// see [`Self::with_locks`].
        pub fn new(recovery: PathBuf) -> Result<Self, Error> {
            Self::with_interval(recovery, GROUP_SYNC_INTERVAL)
        }
        /// [`Self::new`] with its project locks in `folder`, normally
        /// [`crate::project_locks::shared_folder`].
        pub fn with_locks(recovery: PathBuf, folder: PathBuf) -> Result<Self, Error> {
            let mut storage = Self::new(recovery)?;
            storage.destinations = destinations::Destinations::new(Some(folder));
            Ok(storage)
        }
        /// Keeps what each save replaces in `folder`, within `limits`, for
        /// [`ProjectStorage::earlier_saves`]. Windows that save the same projects share the folder.
        pub fn keep_earlier_saves(&mut self, folder: PathBuf, limits: EarlierLimits) {
            self.earlier = Some(earlier::Earlier::new(folder, limits));
        }
        /// The earlier saves, and the resolved file `location` names.
        fn earlier(&self, location: &StorageLocation) -> Result<Option<(&earlier::Earlier, PathBuf)>, Error> {
            let StorageLocation::Path(path) = location else {
                return Err(Error::new(ErrorKind::Unsupported, "native storage requires a filesystem path"));
            };
            self.earlier.as_ref().map(|earlier| Ok((earlier, resolved(path)?))).transpose()
        }
        /// Copies a project file into the workspace and decodes it: what it held, and the archive to
        /// checkpoint. `location` is where the space for it is counted.
        fn read_archive(
            &self,
            file: File,
            location: &StorageLocation,
            cancel: &TransferCancel,
            metrics: &StreamMetrics,
        ) -> Result<(crate::Snapshot, ArchivePlan, FileBaseline), Error> {
            let workspace = self.context.0.workspace.as_ref().ok_or_else(|| io_error("native asset workspace is unavailable"))?;
            let metadata = file.metadata().map_err(|_| io_error("cannot inspect project source"))?;
            let (sealed, index) = workspace.freeze_archive(file, cancel, metrics)?;
            let baseline = FileBaseline::new(&metadata, sealed.digest().hash);
            // What decoding writes is known only now; check it fits first (#367).
            crate::space::check_open_copies(&index, &self.context, self.capability(), &self.space_probe(location), self.journal_bytes())?;
            let snapshot = crate::decode_indexed(&index, self.context.clone())?;
            let archive = if index.version() < crate::archive::VERSION {
                // The rewrite is known only now; check it fits before writing it (#367).
                crate::space::check_rewrite(&snapshot, self.capability(), &self.space_probe(location), self.journal_bytes())?;
                ArchivePlan::prepare(&snapshot, self.capability(), cancel, metrics)?
            } else {
                ArchivePlan::from_native_open(sealed, &snapshot)?
            };
            Ok((snapshot, archive, baseline))
        }
        fn with_interval(recovery: PathBuf, interval: Duration) -> Result<Self, Error> {
            Self::with_interval_quota(recovery, interval, crate::disk_quota::DiskQuota::default())
        }
        fn with_interval_quota(recovery: PathBuf, interval: Duration, quota: crate::disk_quota::DiskQuota) -> Result<Self, Error> {
            let mut name = recovery.as_os_str().to_os_string();
            name.push(".lock");
            let lock = PathBuf::from(name);
            let file = lock_file(&lock, "recovery location is already in use", &Native)?;
            // Held from here on, so nothing is writing this journal.
            crate::leftovers::remove_beside(&recovery);
            let parent = recovery.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
            let workspace = admitted(|| crate::NativeAssetWorkspace::new(parent, quota.clone()))?;
            let context = AssetContext::native(workspace.clone());
            let journal = Arc::new(durability::SharedJournal::new(recovery.clone(), lock.clone(), file, workspace.quota().clone())?);
            workspace.install_journal(&journal)?;
            let worker = Self::start_worker(&journal, &context, interval)?;
            worker.thread().unpark();
            Ok(Self {
                destinations: destinations::Destinations::new(Some(crate::project_locks::beside(&recovery))),
                recovery,
                lock,
                journal,
                worker: Some(worker),
                context,
                space: None,
                expected: None,
                overwrite: false,
                earlier: None,
            })
        }
        fn start_worker(journal: &Arc<durability::SharedJournal>, context: &AssetContext, interval: Duration) -> Result<JoinHandle<()>, Error> {
            let state = journal.clone();
            let mut compactor = compaction::Compactor::new(context.clone());
            thread::Builder::new()
                .name("nodecraft-recovery".into())
                .spawn(move || {
                    // Reopen commits its existing owner before waking this worker.
                    thread::park();
                    loop {
                        if state.lock().map_or(true, |state| state.stop) {
                            return;
                        }
                        thread::park_timeout(interval);
                        let _ = state.flush();
                        compactor.tick();
                        if state.lock().map_or(true, |state| state.stop) {
                            return;
                        }
                    }
                })
                .map_err(|_| io_error("cannot start recovery durability worker"))
        }
        /// Reuse the actual retained owner and charge without stealing a live context. Project locks
        /// are beside the journal, as with [`Self::new`].
        pub fn reopen(context: AssetContext) -> Result<Self, Error> {
            let assets = context.clone();
            Self::reopen_with_worker(context, |journal| Self::start_worker(journal, &assets, GROUP_SYNC_INTERVAL))
        }
        fn reopen_with_worker(
            context: AssetContext,
            start: impl FnOnce(&Arc<durability::SharedJournal>) -> Result<JoinHandle<()>, Error>,
        ) -> Result<Self, Error> {
            let workspace = context.0.workspace.as_ref().ok_or_else(|| io_error("reopen requires a native recovery context"))?;
            let journal = workspace.journal()?;
            let (recovery, lock) = {
                let (recovery, lock) = journal.paths();
                (recovery.to_path_buf(), lock.to_path_buf())
            };
            let claim = journal.begin_reopen()?;
            let worker = start(&journal)?;
            claim.commit();
            worker.thread().unpark();
            Ok(Self {
                destinations: destinations::Destinations::new(Some(crate::project_locks::beside(&recovery))),
                recovery,
                lock,
                journal,
                worker: Some(worker),
                context,
                space: None,
                expected: None,
                overwrite: false,
                earlier: None,
            })
        }
        /// Refuses to replace a project file that something else changed since this window last read
        /// or wrote it. Only the document's own file has a baseline to compare with: a Save As over
        /// another file was the person's choice of that file. The own file is also the one its
        /// location leads to now, when a link in that has been pointed elsewhere: nobody chose the
        /// file it leads to, so it may be replaced only if it holds what the last one did.
        fn unchanged(&self, candidate: &destinations::Destination, cancel: &TransferCancel) -> Result<Option<Checked>, Error> {
            if self.overwrite {
                return Ok(None);
            }
            let expected = self.expected.as_ref().filter(|expected| candidate.is(&expected.named, &expected.path));
            let (baseline, moved) = match (expected, self.destinations.own(candidate)) {
                (Some(expected), _) => (Some(expected.baseline.clone()), expected.path != candidate.path),
                (None, Some((baseline, path))) => (baseline.cloned(), path != candidate.path),
                (None, None) => return Ok(None),
            };
            if baseline.is_none() && !moved {
                return Ok(None);
            }
            // As if last seen absent: whatever is there now is compared with the baseline.
            let mut checked = Checked { baseline, seen: FileBaseline::default(), moved };
            checked.confirm(&candidate.path, cancel)?;
            Ok(Some(checked))
        }
        /// The last look, right before each attempt at the rename: writing and syncing a large
        /// archive, or waiting for a locked file, takes long enough for a sync client to deliver a
        /// newer one. What is left is the moment between this look and the rename.
        fn still_unchanged(checked: Option<&mut Checked>, path: &Path, cancel: &TransferCancel) -> Result<(), Error> {
            checked.map_or(Ok(()), |checked| checked.confirm(path, cancel))
        }
        /// The file just published through `ready`, holding `digest`.
        fn wrote(ready: &crate::native_atomic::AtomicFile, digest: Blake3) -> Option<FileBaseline> {
            ready.with_file(|file| Ok(file.metadata().ok().map(|metadata| FileBaseline::new(&metadata, digest)))).ok().flatten()
        }
        pub fn recover(&self) -> Result<crate::journal::Recovered, Error> {
            self.recover_with(&TransferCancel::default(), &StreamMetrics::default())
        }
        /// Stream native recovery with an explicit cancellation and measurement scope.
        pub fn recover_with(&self, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<crate::journal::Recovered, Error> {
            let workspace = self.context.0.workspace.as_ref().ok_or_else(|| io_error("native asset workspace is unavailable"))?;
            self.journal.recover(self.context.clone(), workspace, cancel, metrics)
        }
    }
    impl ProjectStorage for NativeStorage {
        fn project_identity_scope(&self, location: &StorageLocation) -> Result<Blake3, Error> {
            let StorageLocation::Path(path) = location else {
                return Err(Error::new(ErrorKind::Unsupported, "native storage requires a filesystem path"));
            };
            location_identity(&StorageLocation::Path(resolved(path)?))
        }
        fn capability(&self) -> StorageCapability {
            StorageCapability::StreamingV2
        }
        fn journal_bytes(&self) -> Option<u64> {
            std::fs::metadata(&self.recovery).ok().filter(std::fs::Metadata::is_file).map(|metadata| metadata.len())
        }
        fn space_probe(&self, location: &StorageLocation) -> crate::space::SpaceProbe {
            if let Some(report) = &self.space {
                return report(location);
            }
            let StorageLocation::Path(path) = location else {
                return crate::space::SpaceProbe::default();
            };
            let recovery = self.recovery.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
            space::probe(path, recovery)
        }
        fn recovery_free(&self) -> Option<u64> {
            if let Some(report) = &self.space {
                return report(&StorageLocation::Path(self.recovery.clone())).recovery_free;
            }
            let recovery = self.recovery.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
            fs4::available_space(recovery).ok()
        }
        fn asset_context(&self) -> Option<AssetContext> {
            Some(self.context.clone())
        }
        fn prepare_open_snapshot(&mut self, location: &StorageLocation, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<PreparedSnapshot, Error> {
            let (path, access) = self.destinations.prepare(location, &self.recovery, &self.lock)?;
            let prepared = (|| {
                let file = File::open(path).map_err(|_| io_error("cannot open project; check location and permissions"))?;
                let (snapshot, archive, baseline) = self.read_archive(file, location, cancel, metrics)?;
                self.destinations.read(baseline);
                let checkpoint = CheckpointPlan::new(archive)?;
                Ok(PreparedSnapshot { snapshot, checkpoint, access })
            })();
            if prepared.is_err() {
                self.destinations.cancel();
            }
            prepared
        }
        fn save_plan(
            &mut self,
            location: &StorageLocation,
            plan: &ArchivePlan,
            cancel: &TransferCancel,
            metrics: &StreamMetrics,
        ) -> Result<ProjectAccess, Error> {
            plan.check_context(&self.context)?;
            cancel.check()?;
            let workspace = self.context.0.workspace.as_ref().ok_or_else(|| io_error("native asset workspace is unavailable"))?;
            let operation = workspace.quota().stage_operation()?;
            let ready = crate::native_atomic::AtomicFile::prepare(workspace.quota())?;
            self.destinations.cancel();
            let candidate = self.destinations.save_candidate(location, &self.recovery, &self.lock)?;
            let mut checked = self.unchanged(&candidate, cancel)?;
            let before = FileBaseline::of_metadata(&candidate.path);
            let linked = self.earlier.as_ref().and_then(|earlier| {
                let linked = earlier.link(&candidate.path);
                if let Some(checked) = &mut checked {
                    checked.linked(&before, &candidate.path);
                }
                linked
            });
            let published = workspace.publish_file(
                &operation,
                &candidate.path,
                plan.byte_len(),
                false,
                &ready,
                &mut |path| Self::still_unchanged(checked.as_mut(), path, cancel),
                |writer| plan.write_to(writer, cancel, metrics),
            );
            if let Some(earlier) = &mut self.earlier {
                // A save can fail after the file was replaced: what it held is then only here.
                earlier.settle(linked, published.is_ok() || !FileBaseline::of_metadata(&candidate.path).only_renamed_since(&before));
            }
            published.map_err(|failure| failure.error)?;
            let mut candidate = self.destinations.published(candidate);
            candidate.baseline = Self::wrote(&ready, plan.digest().hash);
            let access = candidate.access;
            self.destinations.adopt(candidate);
            self.expected = None;
            Ok(access)
        }
        fn checkpoint_plan(&mut self, plan: &CheckpointPlan, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<(), Error> {
            plan.archive().check_context(&self.context)?;
            cancel.check()?;
            let workspace = self.context.0.workspace.as_ref().ok_or_else(|| io_error("native asset workspace is unavailable"))?;
            self.journal.checkpoint_plan(workspace, plan, cancel, metrics)
        }
        fn append_plan(&mut self, plan: &crate::FramePlan, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<(), Error> {
            plan.check_context(&self.context)?;
            cancel.check()?;
            self.journal.append_plan(plan, cancel, metrics)
        }
        fn earlier_saves(&mut self, location: &StorageLocation) -> Result<Vec<EarlierSave>, Error> {
            Ok(self.earlier(location)?.map(|(earlier, path)| earlier.list(&path)).unwrap_or_default())
        }
        fn earlier_save(&mut self, location: &StorageLocation, id: &str, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<crate::Snapshot, Error> {
            let (earlier, path) = self.earlier(location)?.ok_or_else(|| Error::new(ErrorKind::Unsupported, "earlier saves are not kept here"))?;
            let file = earlier.open(&path, id)?;
            // Counted where the recovery journal is: nothing is written beside the project file.
            self.read_archive(file, &StorageLocation::Path(self.recovery.clone()), cancel, metrics).map(|(snapshot, _, _)| snapshot)
        }
        fn hold_earlier_save(&mut self, location: &StorageLocation, id: &str) -> Result<(), Error> {
            let path = self.earlier(location)?.map(|(_, path)| path);
            match (&mut self.earlier, path) {
                (Some(earlier), Some(path)) => earlier.hold(&path, id),
                _ => Err(Error::new(ErrorKind::Unsupported, "earlier saves are not kept here")),
            }
        }
        fn forget_earlier_saves(&mut self, location: &StorageLocation) -> Result<usize, Error> {
            self.earlier(location)?.map_or(Ok(0), |(earlier, path)| earlier.forget(&path))
        }
        fn kept_copies(&mut self) -> Result<Vec<KeptCopy>, Error> {
            Ok(crate::kept_copies::list(&self.recovery))
        }
        fn kept_copy(&mut self, id: &str, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<crate::Snapshot, Error> {
            let kept = crate::kept_copies::find(&self.recovery, id)?;
            let bytes = std::fs::metadata(&kept).map_err(|_| io_error("cannot inspect the recovery copy"))?.len();
            // Its replay copies the checkpoint beside it, and the session then copies the media over.
            crate::space::SpaceInventory::replay_journal(bytes)?.check(&self.space_probe(&StorageLocation::Path(self.recovery.clone())))?;
            Ok(NativeStorage::new(kept)?.recover_with(cancel, metrics)?.snapshot)
        }
        fn delete_kept_copy(&mut self, id: &str) -> Result<(), Error> {
            let kept = crate::kept_copies::find(&self.recovery, id)?;
            crate::kept_copies::remove(&kept).map_err(|_| io_error("cannot delete the recovery copy"))
        }
        fn load(&mut self, location: &StorageLocation) -> Result<Vec<u8>, Error> {
            let loaded = self.prepare_open(location)?;
            self.commit_open();
            Ok(loaded.bytes)
        }
        fn prepare_open(&mut self, location: &StorageLocation) -> Result<LoadedProject, Error> {
            let (path, access) = self.destinations.prepare(location, &self.recovery, &self.lock)?;
            match read_with_metadata(&path, MAX_ARCHIVE_BYTES) {
                Ok((bytes, metadata)) => {
                    self.destinations.read(FileBaseline::new(&metadata, crate::hash(&bytes)));
                    Ok(LoadedProject { bytes, access })
                }
                Err(error) => {
                    self.destinations.cancel();
                    Err(error)
                }
            }
        }
        fn commit_open(&mut self) {
            self.destinations.commit();
            self.expected = None;
        }
        fn cancel_open(&mut self) {
            self.destinations.cancel();
        }
        fn baseline(&self) -> Option<FileBaseline> {
            self.expected.as_ref().map(|expected| &expected.baseline).or_else(|| self.destinations.baseline()).cloned()
        }
        fn expect_baseline(&mut self, location: &StorageLocation, baseline: Option<FileBaseline>) {
            self.expected = match location {
                StorageLocation::Path(path) => {
                    let named = path.clone();
                    let path = resolved(path).unwrap_or_else(|_| path.clone());
                    let baseline = baseline.unwrap_or_else(|| FileBaseline::of_metadata(&path));
                    Some(Expected { named, path, baseline })
                }
                StorageLocation::Key(_) => None,
            };
        }
        fn allow_overwrite(&mut self, allow: bool) {
            self.overwrite = allow;
        }
        fn save(&mut self, location: &StorageLocation, archive: &[u8]) -> Result<(), Error> {
            self.save_with_access(location, archive).map(|_| ())
        }
        fn save_with_access(&mut self, location: &StorageLocation, archive: &[u8]) -> Result<ProjectAccess, Error> {
            if archive.len() > MAX_ARCHIVE_BYTES {
                return Err(invalid("project exceeds archive size limit"));
            }
            self.destinations.cancel();
            let candidate = self.destinations.save_candidate(location, &self.recovery, &self.lock)?;
            let workspace = self.context.0.workspace.as_ref().ok_or_else(|| io_error("native asset workspace is unavailable"))?;
            let operation = workspace.quota().stage_operation()?;
            let ready = crate::native_atomic::AtomicFile::prepare(workspace.quota())?;
            let cancel = TransferCancel::default();
            let mut checked = self.unchanged(&candidate, &cancel)?;
            workspace
                .publish_file(
                    &operation,
                    &candidate.path,
                    archive.len() as u64,
                    false,
                    &ready,
                    &mut |path| Self::still_unchanged(checked.as_mut(), path, &cancel),
                    |file| file.write_all(archive).map_err(|_| io_error("cannot save project; check permissions and free space")),
                )
                .map_err(|failure| failure.error)?;
            let mut candidate = self.destinations.published(candidate);
            candidate.baseline = Self::wrote(&ready, crate::hash(archive));
            let access = candidate.access;
            self.destinations.adopt(candidate);
            self.expected = None;
            Ok(access)
        }
        fn checkpoint(&mut self, recovery: &[u8]) -> Result<(), Error> {
            if recovery.len() > MAX_JOURNAL_BYTES {
                return Err(invalid("recovery exceeds size limit"));
            }
            let workspace = self.context.0.workspace.as_ref().ok_or_else(|| io_error("native asset workspace is unavailable"))?;
            self.journal.checkpoint(workspace, recovery)
        }
        fn append(&mut self, frame: &[u8]) -> Result<(), Error> {
            self.journal.append(&self.recovery, frame)
        }
        fn flush(&mut self) -> Result<(), Error> {
            self.journal.flush()
        }
        fn discard(&mut self) -> Result<(), Error> {
            self.journal.discard(&self.recovery)?;
            self.destinations.close();
            Ok(())
        }
    }
    impl Drop for NativeStorage {
        fn drop(&mut self) {
            if let Ok(mut state) = self.journal.lock() {
                state.stop = true;
            }
            if let Some(worker) = self.worker.take() {
                worker.thread().unpark();
                if worker.join().is_err() {
                    let _ = self.journal.fail();
                }
            }
            if self.journal.close()
                && let Some(workspace) = &self.context.0.workspace
            {
                workspace.remove_journal(&self.journal);
            }
        }
    }
    /// The platform side of the space preflight: free bytes and volume identity per folder, and
    /// the size of a file already at the location. Every failure reads as unknown.
    mod space {
        use std::path::Path;
        pub(super) fn probe(location: &Path, recovery: &Path) -> crate::space::SpaceProbe {
            let folder = location.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
            // Metadata follows links but never opens the file, so a FIFO or device can't block.
            let existing_bytes = std::fs::metadata(location).ok().filter(std::fs::Metadata::is_file).map(|m| m.len());
            crate::space::SpaceProbe {
                destination_free: fs4::available_space(folder).ok(),
                recovery_free: fs4::available_space(recovery).ok(),
                shared: same_volume(folder, recovery),
                existing_bytes,
            }
        }
        #[cfg(unix)]
        fn same_volume(a: &Path, b: &Path) -> bool {
            use std::os::unix::fs::MetadataExt;
            match (std::fs::metadata(a), std::fs::metadata(b)) {
                (Ok(a), Ok(b)) => a.dev() == b.dev(),
                // Unknown: assume one volume, so the larger combined need is the one checked.
                _ => true,
            }
        }
        #[cfg(not(unix))]
        fn same_volume(a: &Path, b: &Path) -> bool {
            // Drive letters and UNC shares; a folder mounted inside another drive reads as
            // that drive, which only makes the check stricter.
            let root = |path: &Path| path.canonicalize().ok().and_then(|path| path.components().next().map(|c| c.as_os_str().to_ascii_lowercase()));
            match (root(a), root(b)) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
        }
    }
    /// Takes the recovery journal's own lock, going on for a moment where the system refuses its file
    /// only in passing, as for a project's. `message` is for another holder, who isn't waited for.
    fn lock_file(path: &Path, message: &'static str, system: &dyn System) -> Result<File, Error> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file =
            open_patiently(system, &options, path, &mut Passing::default()).map_err(|error| numbered("cannot access storage lock", error.raw_os_error()))?;
        match system.try_lock(&file) {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(Error::new(ErrorKind::Busy, message)),
            Err(TryLockError::Error(error)) => Err(numbered("storage locking is unavailable", error.raw_os_error())),
        }
    }
    /// `make`s the workspace, going on for a moment while another storage in the same folder makes, clears up
    /// or removes its own: one that a window just closed is still doing so when the next one opens.
    fn admitted<T>(mut make: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
        let began = Instant::now();
        loop {
            match make() {
                Err(error) if error.kind == ErrorKind::Busy && began.elapsed() < PASSING => thread::sleep(Duration::from_millis(5)),
                made => return made,
            }
        }
    }
    fn resolved(path: &Path) -> Result<PathBuf, Error> {
        if let Ok(path) = path.canonicalize() {
            return Ok(path);
        }
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        let parent = parent.canonicalize().map_err(|_| io_error("destination directory does not exist or is inaccessible"))?;
        Ok(parent.join(path.file_name().ok_or_else(|| invalid("destination must name a file"))?))
    }
    /// The file's bytes, and its metadata from before they were read.
    fn read_with_metadata(path: &Path, cap: usize) -> Result<(Vec<u8>, std::fs::Metadata), Error> {
        let file = File::open(path).map_err(|_| io_error("cannot open project or recovery file; check its location and permissions"))?;
        let metadata = file.metadata().map_err(|_| io_error("cannot inspect file"))?;
        if metadata.len() > cap as u64 {
            return Err(invalid("file exceeds size limit"));
        }
        let mut bytes = Vec::new();
        file.take(cap as u64 + 1).read_to_end(&mut bytes).map_err(|_| io_error("cannot read project or recovery file"))?;
        if bytes.len() > cap {
            return Err(invalid("file exceeds size limit"));
        }
        Ok((bytes, metadata))
    }
    fn io_error(message: &'static str) -> Error {
        Error::new(ErrorKind::Conflict, message)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::project_locks::refusing::{DENIED, Refusing, Step};
        /// The journal's own lock file is tried for as long as a project's when it is refused in passing,
        /// and another holder isn't waited for.
        #[test]
        fn the_recovery_lock_waits_out_a_refusal_that_passes_and_says_the_number_of_one_that_lasts() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("recovery.lock");
            let refused = |step| {
                let system = Refusing::new(step, u32::MAX);
                let error = lock_file(&path, "in use", &*system).unwrap_err();
                assert_eq!(error.kind, ErrorKind::Conflict, "no other window holds it");
                (error.message, system.waited())
            };
            let (message, waited) = refused(Step::Open);
            assert_eq!(message, format!("cannot access storage lock (os error {DENIED})"));
            assert!((Duration::from_millis(900)..Duration::from_millis(1100)).contains(&waited), "{waited:?}");
            assert_eq!(refused(Step::Lock), (format!("storage locking is unavailable (os error {DENIED})"), Duration::ZERO));
            let system = Refusing::new(Step::Open, 40);
            let held = lock_file(&path, "in use", &*system).unwrap();
            let waited = system.waited();
            assert!(!waited.is_zero());
            let error = lock_file(&path, "in use", &*system).unwrap_err();
            assert_eq!((error.kind, error.message.as_str(), system.waited()), (ErrorKind::Busy, "in use", waited));
            drop(held);
        }
        /// The storage before it, or another window's, holds the folder's gate while it clears up its files.
        #[test]
        fn a_folder_another_storage_is_clearing_up_in_is_waited_for() {
            let dir = tempfile::tempdir().unwrap();
            drop(NativeStorage::new(dir.path().join("recovery")).unwrap());
            let gate = std::fs::OpenOptions::new().read(true).write(true).open(dir.path().join(".nodecraft-assets-v1.lock")).unwrap();
            let held = Instant::now();
            while gate.try_lock().is_err() {
                assert!(held.elapsed() < Duration::from_secs(20), "the storage never let go of the folder");
                thread::sleep(Duration::from_millis(1));
            }
            let tries = std::cell::Cell::new(0);
            let mut gate = Some(gate);
            let storage = admitted(|| {
                tries.set(tries.get() + 1);
                if tries.get() == 3 {
                    gate = None;
                }
                crate::NativeAssetWorkspace::new(dir.path(), crate::disk_quota::DiskQuota::default())
            });
            assert!(storage.is_ok() && tries.get() >= 3);
            // Another failure isn't tried again, and one that stays is said.
            let tries = std::cell::Cell::new(0);
            let fail = |kind| {
                tries.set(0);
                admitted::<()>(|| {
                    tries.set(tries.get() + 1);
                    Err(Error::new(kind, "refused"))
                })
                .unwrap_err()
                .kind
            };
            assert_eq!((fail(ErrorKind::Conflict), tries.get()), (ErrorKind::Conflict, 1));
            assert!(fail(ErrorKind::Busy) == ErrorKind::Busy && tries.get() > 1);
        }
        #[test]
        fn failed_reopen_worker_restores_closed_owner_and_exact_charge() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("recovery");
            let mut storage = NativeStorage::with_interval(path.clone(), Duration::from_secs(3600)).unwrap();
            let context = storage.asset_context().unwrap();
            storage.checkpoint(b"retained").unwrap();
            let usage = context.storage_usage().unwrap();
            drop(storage);
            assert!(NativeStorage::reopen_with_worker(context.clone(), |_| Err(io_error("injected worker spawn failure"))).is_err());
            assert_eq!(context.storage_usage().unwrap(), usage);
            assert_eq!(std::fs::read(&path).unwrap(), b"retained");
            assert!(NativeStorage::new(path).is_err());
            let reopened = NativeStorage::reopen(context).unwrap();
            assert_eq!(reopened.asset_context().unwrap().storage_usage().unwrap(), usage);
        }
        #[test]
        fn failed_existing_owner_quota_or_backing_adoption_leaves_no_charge_or_lock_transfer() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("recovery");
            std::fs::write(&path, b"existing").unwrap();
            let mut limits = crate::disk_quota::DiskUsage::HARD;
            limits.journals = 7;
            let quota = crate::disk_quota::DiskQuota::lower(limits, 640 * 1024 * 1024 * 1024).unwrap();
            assert!(NativeStorage::with_interval_quota(path.clone(), Duration::from_secs(3600), quota.clone()).is_err());
            assert_eq!(quota.usage().unwrap().total().unwrap(), 0);
            let quota = crate::disk_quota::DiskQuota::default();
            let permits: Vec<_> = (0..32).map(|_| quota.reserve_backing().unwrap()).collect();
            assert!(NativeStorage::with_interval_quota(path.clone(), Duration::from_secs(3600), quota.clone()).is_err());
            assert_eq!(quota.backing_count().unwrap(), 32);
            assert_eq!(quota.usage().unwrap().total().unwrap(), 0);
            drop(permits);
            assert_eq!(std::fs::read(&path).unwrap(), b"existing");
            assert!(NativeStorage::new(path).is_ok());
        }
        /// What a sync client does while a large save is written: only other content stops it.
        #[test]
        fn a_file_touched_during_a_save_is_still_the_same_file_until_its_content_changes() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("a.ncraft");
            let cancel = TransferCancel::default();
            let touch = |seconds| File::options().write(true).open(&path).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds)).unwrap();
            std::fs::write(&path, b"one").unwrap();
            let baseline = FileBaseline::new(&std::fs::metadata(&path).unwrap(), crate::hash(b"one"));
            let mut checked = Checked { baseline: Some(baseline), seen: FileBaseline::default(), moved: false };
            checked.confirm(&path, &cancel).unwrap();
            touch(1);
            checked.confirm(&path, &cancel).unwrap();
            // Reading it again is under the save's cancel.
            touch(2);
            let cancelled = TransferCancel::default();
            cancelled.cancel();
            assert!(TransferCancel::is_cancellation(&checked.confirm(&path, &cancelled).unwrap_err()));
            std::fs::write(&path, b"two").unwrap();
            // Written later than the first version, which a coarse clock may not show by itself.
            touch(3);
            assert!(crate::is_changed_on_disk(&checked.confirm(&path, &cancel).unwrap_err()));
            // Gone, it replaces nothing; back with other content, it is someone's.
            std::fs::remove_file(&path).unwrap();
            checked.confirm(&path, &cancel).unwrap();
            std::fs::write(&path, b"new").unwrap();
            touch(4);
            assert!(crate::is_changed_on_disk(&checked.confirm(&path, &cancel).unwrap_err()));
        }
        /// Without a usable modification time the content decides, every time.
        #[test]
        fn a_file_from_before_1970_can_be_saved_until_its_content_changes() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("a.ncraft");
            let location = StorageLocation::Path(path.clone());
            let long_ago = std::time::UNIX_EPOCH - Duration::from_secs(86_400);
            let write = |bytes: &[u8]| {
                std::fs::write(&path, bytes).unwrap();
                File::options().write(true).open(&path).unwrap().set_modified(long_ago).unwrap();
            };
            write(b"one");
            let mut storage = NativeStorage::new(dir.path().join("recovery")).unwrap();
            storage.load(&location).unwrap();
            storage.save(&location, b"mine").unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"mine");
            write(b"one");
            storage.load(&location).unwrap();
            write(b"two");
            assert!(crate::is_changed_on_disk(&storage.save(&location, b"mine").unwrap_err()));
            assert_eq!(std::fs::read(&path).unwrap(), b"two");
        }
        /// A link in the location now leads to another file whose size and time are those recorded,
        /// which is all Windows has to go by.
        #[cfg(unix)]
        #[test]
        fn a_moved_link_to_a_file_with_the_same_metadata_is_read_before_it_is_replaced() {
            use std::os::unix::fs::symlink;
            let dir = tempfile::tempdir().unwrap();
            let (v1, v2) = (dir.path().join("v1.ncraft"), dir.path().join("v2.ncraft"));
            std::fs::write(&v1, b"one").unwrap();
            std::fs::write(&v2, b"two").unwrap();
            let link = dir.path().join("a.ncraft");
            symlink(&v1, &link).unwrap();
            let location = StorageLocation::Path(link.clone());
            let mut storage = NativeStorage::new(dir.path().join("recovery")).unwrap();
            storage.expect_baseline(&location, Some(FileBaseline::new(&std::fs::metadata(&v2).unwrap(), crate::hash(b"one"))));
            std::fs::remove_file(&link).unwrap();
            symlink(&v2, &link).unwrap();
            assert!(crate::is_changed_on_disk(&storage.save(&location, b"mine").unwrap_err()));
            assert_eq!(std::fs::read(&v2).unwrap(), b"two");
        }
        #[test]
        fn many_appends_share_one_explicit_durability_boundary() {
            let dir = tempfile::tempdir().unwrap();
            let mut storage = NativeStorage::with_interval(dir.path().join("recovery"), Duration::from_secs(3600)).unwrap();
            storage.checkpoint(b"checkpoint").unwrap();
            for _ in 0..100 {
                storage.append(b"small frame").unwrap();
            }
            assert_eq!(storage.journal.lock().unwrap().syncs, 0);
            storage.flush().unwrap();
            assert_eq!(storage.journal.lock().unwrap().syncs, 1);
            storage.flush().unwrap();
            assert_eq!(storage.journal.lock().unwrap().syncs, 1);
            storage.append(b"another").unwrap();
            storage.discard().unwrap();
            assert_eq!(storage.journal.lock().unwrap().syncs, 2);
            assert!(!storage.recovery.exists());
        }
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub use native::{EarlierLimits, NativeStorage, SpaceReport};
