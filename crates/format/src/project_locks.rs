//! Lock files that keep two NodeCraft sessions from writing one project, and the sweep that keeps
//! their folder from growing for ever.
//!
//! A project's lock is an empty file named by the hash of the project's path. Holding the
//! project means holding the operating system's lock on **the file at that name**. A lock file
//! may only be removed under these rules; [`ProjectLocks::lock`] and [`sweep`] are the two sides:
//!
//! 1. *Whoever moves or removes a lock file holds its lock, and has checked that the file they
//!    hold is the one at that name.* So a file in use never goes.
//! 2. *Whoever takes a lock checks the same afterwards*, and starts again when the file was moved
//!    between opening and locking it. By 1, a file that passes stays at its name while it is held.
//!    Two sessions with these rules can therefore never both hold a project.
//! 3. A NodeCraft from before this rule doesn't check. It may have opened a file just before the sweep moved
//!    it, and lock it just after, believing it holds the project. So a swept file isn't deleted
//!    but *retired*: moved, locked, to a second folder under the same name, where it stays for
//!    [`GRACE`]. A session that takes a project's lock also takes its retired one, if there is
//!    one, and so finds the older copy. Only a retired file nobody holds is deleted, once older
//!    than the grace, which is far longer than the moment between an open and a lock.
//!
//! What is left is two copies of an older version, of which one opened the project in the
//! microseconds in which its idle, day-old lock file was being moved. The save's own check for a
//! file changed by something else ([`crate::is_changed_on_disk`]) still stands behind that.
use crate::read_only::{Cause, LockRefusal, Refusal};
use nodecraft_types::{Error, ErrorKind};
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub mod sweep;
pub use sweep::{AppDataSweep, SweepReport};

/// The release's id, on purpose in dev channel builds too, which else have a settings folder and
/// keys of their own: locks in two folders would let both apps write one project at once.
const APP_ID: &str = "io.github.cyphernaught0x.nodecraft";
const FOLDER: &str = "project-locks-v1";
const RETIRED: &str = "project-locks-v1-retired";
/// How long a retired lock file stays findable; see rule 3.
pub const GRACE: Duration = Duration::from_secs(10 * 60);
/// How long to wait for a lock that the sweep may be holding for a moment.
pub(crate) const SWEEP_WAIT: Duration = Duration::from_millis(60);
const POLL: Duration = Duration::from_millis(5);
/// How long an open or a save goes on trying lock files that are refused in passing, all of them
/// together. The lock of a file that a save has just made is taken after that, with as long again.
pub(crate) const PASSING: Duration = Duration::from_secs(1);

/// The lock folder all of this user's NodeCraft windows share, whichever settings folder they
/// use. The app passes it to [`crate::NativeStorage::with_locks`]; nothing else reaches it, so a
/// test or tool working in its own folder never writes here.
pub fn shared_folder() -> Option<PathBuf> {
    craft_settings::paths::data_dir(APP_ID).map(|path| path.join(FOLDER))
}
/// The lock folder of a session that shares none: beside its recovery journal.
pub fn beside(recovery: &Path) -> PathBuf {
    recovery.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")).join(FOLDER)
}
fn retired_folder(root: &Path) -> PathBuf {
    root.with_file_name(match root.file_name().and_then(|name| name.to_str()) {
        Some(FOLDER) | None => RETIRED.to_owned(),
        Some(name) => format!("{name}-retired"),
    })
}

/// A held project (or folder) lock; dropping it releases it.
#[derive(Debug)]
pub(crate) struct LockGuard {
    file: File,
    _retired: Option<File>,
}
impl LockGuard {
    fn new(file: File, retired: Option<File>) -> Self {
        used_now(&file);
        Self { file, _retired: retired }
    }
}
impl Drop for LockGuard {
    fn drop(&mut self) {
        used_now(&self.file);
    }
}
/// Dates a lock file by its last use, which is what the sweep goes by. Locking alone leaves the
/// date alone. A file that can't be dated is only swept sooner, which rules 1 and 2 allow.
fn used_now(file: &File) {
    let _ = file.set_modified(std::time::SystemTime::now());
}

/// What the locks ask of the system, so that a test can have it refuse, and keep the time.
pub(crate) trait System: std::fmt::Debug + Send + Sync {
    fn open(&self, options: &OpenOptions, path: &Path) -> io::Result<File> {
        options.open(path)
    }
    fn try_lock(&self, file: &File) -> Result<(), TryLockError> {
        file.try_lock()
    }
    /// The identity of the file at `path`.
    fn identify(&self, path: &Path) -> io::Result<same_file::Handle> {
        same_file::Handle::from_path(path)
    }
    /// Whether the system refuses a lock file only for the moment. Windows does so while a file is being
    /// deleted, until its last handle closes, and while another program, such as a virus scanner, has it
    /// open for itself: access denied (5), a sharing violation (32) or a delete that is pending (303).
    fn in_passing(&self, error: &io::Error) -> bool {
        cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 303))
    }
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }
}
#[derive(Debug)]
pub(crate) struct Native;
impl System for Native {}

/// What is left of the time one open or save spends on refusals that may pass. Every lock file it
/// needs beforehand draws on the same: a refusal that lasts costs [`PASSING`], and not that for each
/// file. Waiting for another holder doesn't count.
pub(crate) struct Passing {
    left: Duration,
}
impl Default for Passing {
    fn default() -> Self {
        Self { left: PASSING }
    }
}
impl Passing {
    /// For who doesn't wait.
    fn none() -> Self {
        Self { left: Duration::ZERO }
    }
    /// Waits a moment after an attempt that began at `began`, whether there is time for another.
    fn wait(&mut self, system: &dyn System, began: Instant) -> bool {
        if self.left.is_zero() {
            return false;
        }
        system.sleep(POLL);
        self.left = self.left.saturating_sub(system.now().saturating_duration_since(began).max(POLL));
        true
    }
}

/// A lock file, or the folder of them, that can't be used: what failed, and what the system said.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Refused {
    message: &'static str,
    pub(crate) why: LockRefusal,
}
impl Refused {
    /// `path` is the lock file that was refused.
    fn file(message: &'static str, path: &Path, error: &io::Error) -> Self {
        let refusal = Refusal::of(error);
        // Of the disk as a whole, or of a file that isn't there and can't be made either.
        let everywhere = matches!(refusal.cause, Cause::ReadOnlyDisk | Cause::Unsupported)
            || std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound || !cfg!(windows));
        Self { message, why: LockRefusal { refusal, everywhere } }
    }
    /// `path` is a lock file that was opened, but whose lock the system won't give. Unless someone has the
    /// file, or it isn't NodeCraft's to lock, that is the disk's doing, and every lock file there meets it.
    fn lock(path: &Path, error: &io::Error) -> Self {
        let mut refused = Self::file("project locking is unavailable", path, error);
        refused.why.everywhere |= !matches!(refused.why.refusal.cause, Cause::InUse | Cause::Denied);
        refused
    }
    fn folder(message: &'static str, error: &io::Error) -> Self {
        Self { message, why: LockRefusal { refusal: Refusal::of(error), everywhere: true } }
    }
    pub(crate) const fn found(message: &'static str, cause: Cause, everywhere: bool) -> Self {
        Self { message, why: LockRefusal { refusal: Refusal::found(cause), everywhere } }
    }
}
impl From<Refused> for Error {
    fn from(refused: Refused) -> Self {
        numbered(refused.message, refused.why.refusal.os_error)
    }
}
/// The number says what a report couldn't otherwise; the path stays out of it.
pub(crate) fn numbered(message: &str, os_error: Option<i32>) -> Error {
    let number = os_error.map(|number| format!(" (os error {number})")).unwrap_or_default();
    Error::new(ErrorKind::Conflict, format!("{message}{number}"))
}

/// One lock folder and its retired files.
#[derive(Clone, Debug)]
pub(crate) struct ProjectLocks {
    root: PathBuf,
    retired: PathBuf,
    system: Arc<dyn System>,
}
impl ProjectLocks {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self::on(root, Arc::new(Native))
    }
    pub(crate) fn on(root: PathBuf, system: Arc<dyn System>) -> Self {
        Self { retired: retired_folder(&root), root, system }
    }
    /// Whether `path` is inside this folder, where no project may be saved.
    pub(crate) fn contains(&self, path: &Path) -> bool {
        [&self.root, &self.retired].into_iter().any(|folder| folder.canonicalize().is_ok_and(|folder| path.starts_with(folder)))
    }
    pub(crate) fn name(path: &Path, namespace: &str) -> String {
        format!("{namespace}{}.lock", blake3::hash(path.as_os_str().as_encoded_bytes()))
    }
    /// The lock file `name`, created when absent, opened but not locked.
    pub(crate) fn open(&self, name: &str, passing: &mut Passing) -> Result<File, Refused> {
        private_folder(&self.root)?;
        let file = open_lock(&*self.system, &self.root.join(name), true, passing)?;
        file.ok_or(Refused::found("cannot access private project lock file", Cause::Other, false))
    }
    /// Takes the lock `name`, waiting up to `patience` for another holder, and for as long as
    /// `passing` lasts for a refusal to pass. `None` is contention.
    pub(crate) fn lock(&self, name: &str, patience: Duration, passing: &mut Passing) -> Result<Option<LockGuard>, Refused> {
        self.lock_with(name, patience, passing, || {})
    }
    /// `opened` runs between opening the file and locking it, for tests.
    fn lock_with(&self, name: &str, patience: Duration, passing: &mut Passing, mut opened: impl FnMut()) -> Result<Option<LockGuard>, Refused> {
        let system = &*self.system;
        let started = system.now();
        let path = self.root.join(name);
        loop {
            let file = self.open(name, passing)?;
            opened();
            // Opening it has counted its own refusals already.
            let began = system.now();
            if try_lock(system, &file, &path)? {
                match place(system, &file, &path)? {
                    // The name is ours: nobody retires another file under it meanwhile.
                    Place::Here => {
                        let retired = self.retired.join(name);
                        match open_lock(system, &retired, false, passing)? {
                            None => return Ok(Some(LockGuard::new(file, None))),
                            Some(old) if try_lock(system, &old, &retired)? => return Ok(Some(LockGuard::new(file, Some(old)))),
                            // An older copy holds it, or the sweep is deleting it.
                            Some(_) => {}
                        }
                    }
                    Place::Elsewhere => {}
                    // Not another holder, so it must not be taken for one when it lasts.
                    Place::Refused(refused) => {
                        drop(file);
                        if passing.wait(system, began) {
                            continue;
                        }
                        return Err(refused);
                    }
                }
            }
            drop(file);
            if system.now().saturating_duration_since(started) >= patience {
                return Ok(None);
            }
            system.sleep(POLL);
        }
    }
}

/// Creates `folder` for this user alone, and refuses one that others can write or that isn't one.
fn private_folder(folder: &Path) -> Result<(), Refused> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(folder).map_err(|error| Refused::folder("cannot access private project lock directory", &error))?;
    check_folder(folder)
}
fn check_folder(folder: &Path) -> Result<(), Refused> {
    let metadata = std::fs::symlink_metadata(folder).map_err(|error| Refused::folder("cannot inspect private project lock directory", &error))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(Refused::found("private project lock directory is unsafe", Cause::Misplaced, true));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(Refused::found("private project lock directory permissions are unsafe", Cause::NotPrivate, true));
        }
    }
    Ok(())
}
/// Opens the regular file at `path`; `None` when it is absent and not to be created.
fn open_lock(system: &dyn System, path: &Path, create: bool, passing: &mut Passing) -> Result<Option<File>, Refused> {
    if std::fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_file() || metadata.file_type().is_symlink()) {
        return Err(Refused::found("private project lock file is unsafe", Cause::Misplaced, false));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(create).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match open_patiently(system, &options, path, passing) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !create => Ok(None),
        Err(error) => Err(Refused::file("cannot access private project lock file", path, &error)),
    }
}
/// Opens a lock file, trying again while it is refused in passing and `passing` lasts.
pub(crate) fn open_patiently(system: &dyn System, options: &OpenOptions, path: &Path, passing: &mut Passing) -> io::Result<File> {
    loop {
        let began = system.now();
        match system.open(options, path) {
            Err(error) if system.in_passing(&error) && passing.wait(system, began) => {}
            result => return result,
        }
    }
}
fn try_lock(system: &dyn System, file: &File, path: &Path) -> Result<bool, Refused> {
    match system.try_lock(file) {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(Refused::lock(path, &error)),
    }
}
/// Where an open file is, seen from a path.
enum Place {
    Here,
    /// The path names no file, or one that has taken its place.
    Elsewhere,
    /// The system won't say for now: (Windows) it is being deleted or opened by another program.
    Refused(Refused),
}
fn place(system: &dyn System, file: &File, path: &Path) -> Result<Place, Refused> {
    let refused = |error: &io::Error| Refused::file("cannot inspect private project lock file", path, error);
    let held = file.try_clone().and_then(same_file::Handle::from_file).map_err(|error| refused(&error))?;
    match system.identify(path) {
        Ok(named) if named == held => Ok(Place::Here),
        Ok(_) => Ok(Place::Elsewhere),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Place::Elsewhere),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied || system.in_passing(&error) => Ok(Place::Refused(refused(&error))),
        Err(error) => Err(refused(&error)),
    }
}
/// Whether `path` names the open `file`, as far as the system says now.
fn is_at(file: &File, path: &Path) -> Result<bool, Refused> {
    Ok(matches!(place(&Native, file, path)?, Place::Here))
}
fn io_error(message: &'static str) -> Error {
    Error::new(ErrorKind::Conflict, message)
}

#[cfg(test)]
pub(crate) mod refusing;
#[cfg(test)]
mod tests;
