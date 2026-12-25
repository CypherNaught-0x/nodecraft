//! The project files a storage session holds, through [`crate::project_locks`]. Only active and
//! pending handles live in a session; a failed transition cannot release the active destination.
use super::*;
use crate::project_locks::{LockGuard, Passing, ProjectLocks, Refused, SWEEP_WAIT};
use crate::read_only::{Cause, ReadOnlyReason, Refusal};

// Upstream's writability probe is named by PID. All this crate's calls must share
// this mutex so independent sessions cannot mistake probe contention for read-only.
static WRITABILITY_PROBE: Mutex<()> = Mutex::new(());

fn project_path(path: &Path) -> Result<PathBuf, Error> {
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(_) => match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                Err(io_error("project symlink target cannot be resolved; choose the actual writable destination"))
            }
            // Only an ordinary absent leaf may use the parent/name fallback.
            // In particular, atomic_write follows dangling links, whose actual
            // publication directory would differ from our admission directory.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => resolved(path),
            _ => Err(io_error("cannot resolve project location; check its permissions and choose the actual destination")),
        },
    }
}

/// Why a lock wasn't taken.
enum NotTaken {
    /// Another session has it.
    Held,
    /// Its file can't be used.
    Refused(Refused),
}
impl From<Refused> for NotTaken {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}
impl NotTaken {
    /// As what a save or an open fails with; `held` is for another session.
    fn error(self, held: &'static str) -> Error {
        match self {
            Self::Held => Error::new(ErrorKind::Busy, held),
            Self::Refused(refused) => refused.into(),
        }
    }
    /// A save that no lock can be had for. It says what is left to do, since there is no project open
    /// read-only that would.
    fn unsaved(self, held: &'static str) -> Error {
        let reason = match &self {
            Self::Held => None,
            Self::Refused(refused) => Some(ReadOnlyReason::Lock(refused.why)),
        };
        let mut error = self.error(held);
        if let Some(reason) = reason {
            error.message = format!("{}. Nothing was saved. {}", error.message, reason.to_save());
        }
        error
    }
}
const OPEN_ELSEWHERE: &str = "project is already open in another session";
const FOLDER_BUSY: &str = "project directory admission is busy; retry";

pub(super) struct Destination {
    pub(super) path: PathBuf,
    /// The location as the caller named it, which `path` resolved: a link in it can lead
    /// elsewhere later.
    named: PathBuf,
    pub(super) access: ProjectAccess,
    guard: Option<LockGuard>,
    admission: Option<LockGuard>,
    /// What the file held when it was last read or published here.
    pub(super) baseline: Option<FileBaseline>,
}
impl Destination {
    /// Whether this is the file at `path`, or was named as `named` was and leads elsewhere now.
    pub(super) fn is(&self, named: &Path, path: &Path) -> bool {
        self.path == path || self.named == named
    }
}
fn named(location: &StorageLocation) -> PathBuf {
    match location {
        StorageLocation::Path(path) => path.clone(),
        StorageLocation::Key(_) => PathBuf::new(),
    }
}
pub(super) struct Destinations {
    /// `None` where there is no lock folder: projects then open read-only.
    locks: Option<ProjectLocks>,
    active: Option<Destination>,
    pending: Option<Destination>,
}
impl Destinations {
    pub(super) fn new(root: Option<PathBuf>) -> Self {
        Self { locks: root.map(ProjectLocks::new), active: None, pending: None }
    }
    fn path(&self, location: &StorageLocation, recovery: &Path, lock: &Path) -> Result<PathBuf, Error> {
        let StorageLocation::Path(path) = location else {
            return Err(Error::new(ErrorKind::Unsupported, "native storage requires a filesystem path"));
        };
        let path = project_path(path)?;
        if path == resolved(recovery)? || path == resolved(lock)? {
            return Err(invalid("project location conflicts with session recovery files"));
        }
        if self.locks.as_ref().is_some_and(|locks| locks.contains(&path)) {
            return Err(invalid("project location conflicts with private storage locks"));
        }
        Ok(path)
    }
    fn lock(&self, path: &Path, namespace: &str, patience: Duration, passing: &mut Passing) -> Result<LockGuard, NotTaken> {
        let locks = self.locks.as_ref().ok_or(Refused::found("private project lock directory is unavailable", Cause::Missing, true))?;
        locks.lock(&ProjectLocks::name(path, namespace), patience, passing)?.ok_or(NotTaken::Held)
    }
    /// The project's lock; `None` when the active project holds it already.
    fn acquire(&self, path: &Path, passing: &mut Passing) -> Result<Option<LockGuard>, NotTaken> {
        if self.active.as_ref().is_some_and(|active| active.path == path && active.guard.is_some()) {
            return Ok(None);
        }
        // Not to wait for another window, only for the lock folder's sweep.
        self.lock(path, "", SWEEP_WAIT, passing).map(Some)
    }
    /// The canonical folder of `path`, which its admission lock is for.
    fn parent(path: &Path) -> Result<PathBuf, Error> {
        let parent = path.parent().ok_or_else(|| invalid("project needs a parent directory"))?;
        parent.canonicalize().map_err(|_| io_error("cannot resolve project directory"))
    }
    fn admission(&self, parent: &Path, passing: &mut Passing) -> Result<LockGuard, NotTaken> {
        self.lock(parent, "admission-", Duration::from_secs(2), passing)
    }
    /// What keeps a save from replacing the file at `path`; `None` when nothing does.
    fn unwritable(path: &Path) -> Option<ReadOnlyReason> {
        let folder = |error: &std::io::Error| Some(ReadOnlyReason::Folder(Refusal::of(error)));
        let Some(parent) = path.parent() else { return Some(ReadOnlyReason::Unsaid) };
        match std::fs::metadata(parent) {
            Ok(metadata) if metadata.permissions().readonly() => return Some(ReadOnlyReason::FolderMarked),
            Ok(_) => {}
            Err(error) => return folder(&error),
        }
        if std::fs::metadata(path).is_ok_and(|metadata| metadata.permissions().readonly()) {
            return Some(ReadOnlyReason::FileMarked);
        }
        let Ok(_probe) = WRITABILITY_PROBE.lock() else { return Some(ReadOnlyReason::Unsaid) };
        craft_settings::recovery::check_writable(parent).err().and_then(|error| folder(&error))
    }
    pub(super) fn prepare(&mut self, location: &StorageLocation, recovery: &Path, lock: &Path) -> Result<(PathBuf, ProjectAccess), Error> {
        self.pending = None;
        // For both locks: a refusal that lasts holds an open up once, not for each.
        let passing = &mut Passing::default();
        let path = self.path(location, recovery, lock)?;
        // Without its folder's lock or its own the project can still be read. The first refusal is the
        // one to tell.
        let (_admission, refused) = match Self::parent(&path).map(|parent| self.admission(&parent, passing)) {
            Ok(Ok(guard)) => (Some(guard), None),
            Ok(Err(NotTaken::Held)) => return Err(NotTaken::Held.error(FOLDER_BUSY)),
            Ok(Err(NotTaken::Refused(refused))) => (None, Some(ReadOnlyReason::Lock(refused.why))),
            Err(_) => (None, Some(ReadOnlyReason::Unresolved)),
        };
        // Re-resolve only after admission: an absent alias may have been created
        // while this operation was waiting. Opens must name an existing file.
        let path = self.path(location, recovery, lock)?.canonicalize().map_err(|_| io_error("cannot resolve project location"))?;
        let (guard, unlocked) = match self.acquire(&path, passing) {
            Ok(guard) => (guard, None),
            Err(NotTaken::Held) => return Err(NotTaken::Held.error(OPEN_ELSEWHERE)),
            Err(NotTaken::Refused(refused)) => (None, Some(ReadOnlyReason::Lock(refused.why))),
        };
        let access = refused.or(unlocked).or_else(|| Self::unwritable(&path)).map_or(ProjectAccess::ReadWrite, ProjectAccess::ReadOnly);
        self.pending = Some(Destination { path: path.clone(), named: named(location), access, guard, admission: None, baseline: None });
        Ok((path, access))
    }
    pub(super) fn save_candidate(&self, location: &StorageLocation, recovery: &Path, lock: &Path) -> Result<Destination, Error> {
        let passing = &mut Passing::default();
        let path = self.path(location, recovery, lock)?;
        let admission = self.admission(&Self::parent(&path)?, passing).map_err(|error| error.unsaved(FOLDER_BUSY))?;
        let path = self.path(location, recovery, lock)?;
        if let Some(reason) = self.active.as_ref().filter(|active| active.path == path).and_then(|active| active.access.read_only()) {
            return Err(crate::read_only::source(reason));
        }
        let guard = if path.exists() { self.acquire(&path, passing).map_err(|error| error.unsaved(OPEN_ELSEWHERE))? } else { None };
        if Self::unwritable(&path).is_some() {
            return Err(io_error("destination is read-only; choose a writable Save As destination"));
        }
        Ok(Destination { path, named: named(location), access: ProjectAccess::ReadWrite, guard, admission: Some(admission), baseline: None })
    }
    pub(super) fn baseline(&self) -> Option<&FileBaseline> {
        self.active.as_ref().and_then(|active| active.baseline.as_ref())
    }
    /// Whether `candidate` is the active project's own file, by the file it leads to or by the
    /// location it was named with, and what this window last read or wrote there.
    pub(super) fn own(&self, candidate: &Destination) -> Option<(Option<&FileBaseline>, &Path)> {
        self.active.as_ref().filter(|active| candidate.is(&active.named, &active.path)).map(|active| (active.baseline.as_ref(), active.path.as_path()))
    }
    /// Records what a staged open read, for [`Self::commit`] to adopt with it.
    pub(super) fn read(&mut self, baseline: FileBaseline) {
        if let Some(pending) = &mut self.pending {
            pending.baseline = Some(baseline);
        }
    }
    /// After the file is written. A new file's lock gets a wait of its own: what is left of the save's
    /// may be nothing, and the project would be read-only for a refusal of a moment.
    pub(super) fn published(&self, destination: Destination) -> Destination {
        self.published_with(destination, |path| path.canonicalize(), |locks, path| locks.acquire(path, &mut Passing::default()))
    }
    fn published_with(
        &self,
        mut destination: Destination,
        resolve: impl FnOnce(&Path) -> std::io::Result<PathBuf>,
        acquire: impl FnOnce(&Self, &Path) -> Result<Option<LockGuard>, NotTaken>,
    ) -> Destination {
        // Publication has happened. No error from here may masquerade as an
        // unpublished save. Admission remains held until adoption below.
        match resolve(&destination.path) {
            Ok(path) => {
                let guard = if destination.guard.is_some() && destination.path == path { Ok(destination.guard.take()) } else { acquire(self, &path) };
                destination.path = path;
                match guard {
                    Ok(guard) => destination.guard = guard,
                    Err(NotTaken::Held) => destination.access = ProjectAccess::ReadOnly(ReadOnlyReason::OpenElsewhere),
                    Err(NotTaken::Refused(refused)) => destination.access = ProjectAccess::ReadOnly(ReadOnlyReason::Lock(refused.why)),
                }
            }
            Err(_) => destination.access = ProjectAccess::ReadOnly(ReadOnlyReason::Unresolved),
        }
        destination
    }
    pub(super) fn adopt(&mut self, mut destination: Destination) {
        if destination.guard.is_none()
            && self.active.as_ref().is_some_and(|active| active.path == destination.path)
            && let Some(active) = self.active.as_mut()
        {
            destination.guard = active.guard.take();
        }
        let admission = destination.admission.take();
        self.active = Some(destination);
        drop(admission);
    }
    pub(super) fn commit(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.adopt(pending);
        }
    }
    pub(super) fn cancel(&mut self) {
        self.pending = None;
    }
    pub(super) fn close(&mut self) {
        self.pending = None;
        self.active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_locks::refusing::{DENIED, Refusing, Step, UNLISTED};
    use crate::read_only::LockRefusal;
    use std::sync::atomic::Ordering;

    fn held(taken: Result<Option<LockGuard>, NotTaken>) -> bool {
        matches!(taken, Err(NotTaken::Held))
    }
    /// A project in a folder of its own, and what its session needs.
    struct Scene {
        dir: tempfile::TempDir,
        location: StorageLocation,
    }
    impl Scene {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("example.ncraft");
            std::fs::write(&path, b"example").unwrap();
            Self { dir, location: StorageLocation::Path(path) }
        }
        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }
        fn on(&self, system: &Arc<Refusing>) -> Destinations {
            Destinations { locks: Some(ProjectLocks::on(self.path("locks"), system.clone())), active: None, pending: None }
        }
        fn open(&self, destinations: &mut Destinations) -> Result<ProjectAccess, Error> {
            destinations.prepare(&self.location, &self.path("recovery"), &self.path("recovery.lock")).map(|(_, access)| access)
        }
        fn save(&self, destinations: &Destinations, name: &str) -> Result<Destination, Error> {
            destinations.save_candidate(&StorageLocation::Path(self.path(name)), &self.path("recovery"), &self.path("recovery.lock"))
        }
    }

    /// Both lock files, the folder's and the project's, are refused for good: the open says why, and
    /// waits once for both.
    #[test]
    fn a_refusal_that_lasts_makes_the_project_read_only_after_one_wait_for_all_its_lock_files() {
        for made_before in [false, true] {
            let scene = Scene::new();
            if made_before {
                let mut before = Destinations::new(Some(scene.path("locks")));
                assert_eq!(scene.open(&mut before).unwrap(), ProjectAccess::ReadWrite);
            }
            let system = Refusing::new(Step::Open, u32::MAX);
            let mut destinations = scene.on(&system);
            let refusal = Refusal { cause: Cause::Denied, os_error: Some(DENIED) };
            // A lock file that is there is refused by itself; one that can't be made is every project's trouble.
            let reason = ReadOnlyReason::Lock(LockRefusal { refusal, everywhere: !made_before });
            assert_eq!(scene.open(&mut destinations).unwrap(), ProjectAccess::ReadOnly(reason));
            let files = system.files();
            assert_eq!(files.len(), 2, "the folder's lock and the project's were both tried: {files:?}");
            let waited = system.waited();
            assert!((Duration::from_millis(900)..Duration::from_millis(1100)).contains(&waited), "{waited:?}");
            // Read-only stays read-only, and nothing is written beside it without a lock.
            destinations.commit();
            let error = scene.save(&destinations, "example.ncraft").err().unwrap();
            assert!(error.message.contains(&format!("(os error {DENIED})")) && error.message.contains("Nothing was saved"), "{}", error.message);
            system.left.store(0, Ordering::SeqCst);
            let error = scene.save(&destinations, "example.ncraft").err().unwrap();
            assert_eq!(error.message, format!("this project is read-only. {}", reason.message()));
        }
    }

    /// A disk without locks, whose answer has no name: Save as would meet it too, so it isn't advised.
    #[test]
    fn a_disk_that_gives_no_lock_is_every_projects_trouble() {
        let scene = Scene::new();
        // Even where the lock files are there already.
        scene.open(&mut Destinations::new(Some(scene.path("locks")))).unwrap();
        let mut destinations = scene.on(&Refusing::with(Step::Lock, u32::MAX, UNLISTED));
        let refusal = Refusal { cause: Cause::Other, os_error: Some(UNLISTED) };
        let reason = ReadOnlyReason::Lock(LockRefusal { refusal, everywhere: true });
        assert_eq!(scene.open(&mut destinations).unwrap(), ProjectAccess::ReadOnly(reason));
        assert!(reason.message().ends_with("use Save a copy."), "{}", reason.message());
        destinations.commit();
        // Save as is refused, and doesn't send the person round in a circle.
        let error = scene.save(&destinations, "elsewhere.ncraft").err().unwrap();
        assert!(error.message.contains("(os error 77)") && error.message.ends_with("use Save a copy."), "{}", error.message);
    }

    #[test]
    fn a_refusal_that_passes_in_time_leaves_the_project_writable() {
        let scene = Scene::new();
        let system = Refusing::new(Step::Open, 40);
        let mut destinations = scene.on(&system);
        assert_eq!(scene.open(&mut destinations).unwrap(), ProjectAccess::ReadWrite);
        assert!(system.waited() < Duration::from_secs(1));
        // It holds the project: another session is told so.
        let error = scene.open(&mut Destinations::new(Some(scene.path("locks")))).unwrap_err();
        assert_eq!((error.kind, error.message.as_str()), (ErrorKind::Busy, OPEN_ELSEWHERE));
    }

    /// Someone who can't use the lock of a project that is open elsewhere reads it, and never writes.
    #[test]
    fn a_refused_lock_never_lets_a_second_session_write() {
        let scene = Scene::new();
        let mut owner = Destinations::new(Some(scene.path("locks")));
        assert_eq!(scene.open(&mut owner).unwrap(), ProjectAccess::ReadWrite);
        owner.commit();
        for step in [Step::Open, Step::Lock, Step::Identify] {
            let mut second = scene.on(&Refusing::new(step, u32::MAX));
            match scene.open(&mut second) {
                Ok(access) => assert_eq!(access.read_only().unwrap().code(), "lock_refused", "{step:?}"),
                Err(error) => assert_eq!(error.kind, ErrorKind::Busy, "{step:?}"),
            }
            second.commit();
            assert!(scene.save(&second, "example.ncraft").is_err(), "{step:?}");
        }
    }

    #[test]
    fn what_keeps_the_folder_from_being_written_is_the_reason() {
        let scene = Scene::new();
        let path = &scene.path("example.ncraft");
        let was = std::fs::metadata(path).unwrap().permissions();
        let mut marked = was.clone();
        marked.set_readonly(true);
        std::fs::set_permissions(path, marked).unwrap();
        let access = scene.open(&mut Destinations::new(Some(scene.path("locks"))));
        std::fs::set_permissions(path, was).unwrap();
        assert_eq!(access.unwrap(), ProjectAccess::ReadOnly(ReadOnlyReason::FileMarked));
    }

    /// The file a save made is one that another window still has open under that name.
    #[test]
    fn a_saved_file_that_another_window_holds_is_read_only_and_says_so() {
        let scene = Scene::new();
        let mut other = Destinations::new(Some(scene.path("locks")));
        scene.open(&mut other).unwrap();
        other.commit();
        let path = &scene.path("example.ncraft");
        std::fs::remove_file(path).unwrap();
        let owner = Destinations::new(Some(scene.path("locks")));
        let candidate = scene.save(&owner, "example.ncraft").unwrap();
        std::fs::write(&candidate.path, b"saved").unwrap();
        assert_eq!(owner.published(candidate).access, ProjectAccess::ReadOnly(ReadOnlyReason::OpenElsewhere));
    }

    #[cfg(unix)]
    #[test]
    fn unresolved_links_are_rejected_before_admission_or_target_publication() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let aliases = dir.path().join("aliases");
        let targets = dir.path().join("targets");
        let root = dir.path().join("private-locks");
        std::fs::create_dir(&aliases).unwrap();
        std::fs::create_dir(&targets).unwrap();
        let recovery = targets.join("recovery");
        let lock = targets.join("recovery.lock");
        let destinations = Destinations::new(Some(root.clone()));
        for (index, target) in [targets.join("new.ncraft"), recovery.clone(), lock.clone(), root.join("reserved.lock")].into_iter().enumerate() {
            let alias = aliases.join(format!("alias-{index}"));
            symlink(&target, &alias).unwrap();
            let error = destinations.save_candidate(&StorageLocation::Path(alias), &recovery, &lock).err().unwrap();
            assert!(error.message.contains("actual writable destination"));
            assert!(!target.exists());
            assert!(!root.exists(), "rejection must precede private admission inode creation");
        }
        let leaf = aliases.join("chain");
        symlink(aliases.join("alias-0"), &leaf).unwrap();
        let cycle_a = aliases.join("cycle-a");
        let cycle_b = aliases.join("cycle-b");
        symlink(&cycle_b, &cycle_a).unwrap();
        symlink(&cycle_a, &cycle_b).unwrap();
        let missing_parent = dir.path().join("missing/leaf.ncraft");
        for path in [leaf, cycle_a, missing_parent] {
            assert!(destinations.save_candidate(&StorageLocation::Path(path), &recovery, &lock).is_err());
            assert!(!root.exists());
        }
        assert!(!targets.join("new.ncraft").exists());
        assert!(destinations.save_candidate(&StorageLocation::Path(targets.join("ordinary-absent.ncraft")), &recovery, &lock).is_ok());
    }
    #[test]
    fn writability_waits_for_the_shared_probe_instead_of_reporting_readonly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.ncraft");
        std::fs::write(&path, b"example").unwrap();
        let probe = WRITABILITY_PROBE.lock().unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            entered_tx.send(()).unwrap();
            done_tx.send(Destinations::unwritable(&path)).unwrap();
        });
        entered_rx.recv().unwrap();
        assert!(matches!(done_rx.recv_timeout(Duration::from_millis(30)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)));
        drop(probe);
        assert_eq!(done_rx.recv_timeout(Duration::from_secs(2)).unwrap(), None);
        worker.join().unwrap();
    }
    #[test]
    fn publication_failures_adopt_readonly_and_release_only_after_successful_publication() {
        for fail_identity in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut owner = Destinations::new(Some(dir.path().join("locks")));
            let recovery = dir.path().join("recovery");
            let lock = dir.path().join("recovery.lock");
            let old = StorageLocation::Path(dir.path().join("old.ncraft"));
            let next = StorageLocation::Path(dir.path().join("next.ncraft"));
            let candidate = owner.save_candidate(&old, &recovery, &lock).unwrap();
            std::fs::write(&candidate.path, b"old").unwrap();
            owner.adopt(owner.published(candidate));
            let candidate = owner.save_candidate(&next, &recovery, &lock).unwrap();
            // Deterministic protocol proof: gate remains locked across publication.
            let gate = ProjectLocks::new(dir.path().join("locks"))
                .open(&ProjectLocks::name(candidate.path.parent().unwrap(), "admission-"), &mut Passing::default())
                .unwrap();
            assert!(matches!(gate.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
            let old_path = owner.active.as_ref().unwrap().path.clone();
            let contender = Destinations::new(Some(dir.path().join("locks")));
            assert!(held(contender.acquire(&old_path, &mut Passing::default())));
            std::fs::write(&candidate.path, b"published").unwrap();
            let candidate = owner.published_with(
                candidate,
                |path| if fail_identity { Err(std::io::Error::other("injected identity failure")) } else { path.canonicalize() },
                |_, _| Err(Refused::found("injected project guard failure", Cause::Other, false).into()),
            );
            let reason = candidate.access.read_only().unwrap();
            assert_eq!(reason.code(), if fail_identity { "unresolved" } else { "lock_refused" });
            assert!(held(contender.acquire(&old_path, &mut Passing::default())));
            owner.adopt(candidate);
            gate.try_lock().unwrap();
            drop(gate);
            assert!(contender.acquire(&old_path, &mut Passing::default()).is_ok());
            assert_eq!(std::fs::read(dir.path().join("next.ncraft")).unwrap(), b"published");
            assert!(owner.save_candidate(&next, &recovery, &lock).is_err());
            assert!(owner.save_candidate(&StorageLocation::Path(dir.path().join("independent.ncraft")), &recovery, &lock).is_ok());
        }
    }
    #[test]
    fn unavailable_lock_infrastructure_is_readonly_and_never_admits_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.ncraft");
        std::fs::write(&path, b"example").unwrap();
        let location = StorageLocation::Path(path);
        let recovery = dir.path().join("recovery");
        let lock = dir.path().join("recovery.lock");
        let mut destinations = Destinations::new(None);
        let (_, access) = destinations.prepare(&location, &recovery, &lock).unwrap();
        let missing = LockRefusal { refusal: Refusal { cause: Cause::Missing, os_error: None }, everywhere: true };
        assert_eq!(access, ProjectAccess::ReadOnly(ReadOnlyReason::Lock(missing)));
        destinations.commit();
        assert!(destinations.save_candidate(&location, &recovery, &lock).is_err());
        assert!(destinations.save_candidate(&StorageLocation::Path(dir.path().join("new.ncraft")), &recovery, &lock).is_err());
    }

    #[test]
    fn private_lock_inode_persists_across_release_and_cannot_be_a_save_destination() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("locks");
        let location = StorageLocation::Path(dir.path().join("example.ncraft"));
        let recovery = dir.path().join("recovery");
        let lock = dir.path().join("recovery.lock");
        let mut first = Destinations::new(Some(root.clone()));
        let candidate = first.save_candidate(&location, &recovery, &lock).unwrap();
        std::fs::write(&candidate.path, b"example").unwrap();
        let candidate = first.published(candidate);
        first.adopt(candidate);
        let inode = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| !path.file_name().unwrap().to_str().unwrap().starts_with("admission-"))
            .unwrap();
        #[cfg(unix)]
        let original_inode = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&inode).unwrap().ino()
        };
        let second = Destinations::new(Some(root));
        assert!(first.save_candidate(&StorageLocation::Path(inode.clone()), &recovery, &lock).is_err());
        assert_eq!(second.save_candidate(&location, &recovery, &lock).err().unwrap().kind, ErrorKind::Busy);
        first.close();
        assert!(inode.exists());
        let candidate = second.save_candidate(&location, &recovery, &lock).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(std::fs::metadata(&inode).unwrap().ino(), original_inode);
        }
        drop(candidate);
    }
}
