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
use nodecraft_types::{Error, ErrorKind};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub mod sweep;
pub use sweep::{AppDataSweep, SweepReport};

const APP_ID: &str = "io.github.cyphernaught0x.nodecraft";
const FOLDER: &str = "project-locks-v1";
const RETIRED: &str = "project-locks-v1-retired";
/// How long a retired lock file stays findable; see rule 3.
pub const GRACE: Duration = Duration::from_secs(10 * 60);
/// How long to wait for a lock that the sweep may be holding for a moment.
pub(crate) const SWEEP_WAIT: Duration = Duration::from_millis(60);
const POLL: Duration = Duration::from_millis(5);
/// How long a session goes on trying to open a lock file that is refused in passing.
const PASSING: Duration = Duration::from_secs(1);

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

/// One lock folder and its retired files.
#[derive(Clone, Debug)]
pub(crate) struct ProjectLocks {
    root: PathBuf,
    retired: PathBuf,
}
impl ProjectLocks {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self { retired: retired_folder(&root), root }
    }
    /// Whether `path` is inside this folder, where no project may be saved.
    pub(crate) fn contains(&self, path: &Path) -> bool {
        [&self.root, &self.retired].into_iter().any(|folder| folder.canonicalize().is_ok_and(|folder| path.starts_with(folder)))
    }
    pub(crate) fn name(path: &Path, namespace: &str) -> String {
        format!("{namespace}{}.lock", blake3::hash(path.as_os_str().as_encoded_bytes()))
    }
    /// The lock file `name`, created when absent, opened but not locked.
    pub(crate) fn open(&self, name: &str) -> Result<File, Error> {
        private_folder(&self.root)?;
        open_lock(&self.root.join(name), true, PASSING)?.ok_or_else(|| io_error("cannot access private project lock file"))
    }
    /// Takes the lock `name`, waiting up to `patience` for another holder. `None` is contention.
    pub(crate) fn lock(&self, name: &str, patience: Duration) -> Result<Option<LockGuard>, Error> {
        self.lock_with(name, patience, || {})
    }
    /// `opened` runs between opening the file and locking it, for tests.
    fn lock_with(&self, name: &str, patience: Duration, mut opened: impl FnMut()) -> Result<Option<LockGuard>, Error> {
        let started = Instant::now();
        let path = self.root.join(name);
        loop {
            let file = self.open(name)?;
            opened();
            if try_lock(&file)? && is_at(&file, &path)? {
                // The name is ours: nobody retires another file under it meanwhile.
                match open_lock(&self.retired.join(name), false, PASSING)? {
                    None => return Ok(Some(LockGuard::new(file, None))),
                    Some(retired) if try_lock(&retired)? => return Ok(Some(LockGuard::new(file, Some(retired)))),
                    // An older copy holds it, or the sweep is deleting it.
                    Some(_) => {}
                }
            }
            drop(file);
            if started.elapsed() >= patience {
                return Ok(None);
            }
            std::thread::sleep(POLL);
        }
    }
}

/// Creates `folder` for this user alone, and refuses one that others can write or that isn't one.
fn private_folder(folder: &Path) -> Result<(), Error> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(folder).map_err(|_| io_error("cannot access private project lock directory"))?;
    check_folder(folder)
}
fn check_folder(folder: &Path) -> Result<(), Error> {
    let metadata = std::fs::symlink_metadata(folder).map_err(|_| io_error("cannot inspect private project lock directory"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io_error("private project lock directory is unsafe"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io_error("private project lock directory permissions are unsafe"));
        }
    }
    Ok(())
}
/// Opens the regular file at `path`; `None` when it is absent and not to be created. One that is refused
/// in passing is tried again for up to `patience`.
fn open_lock(path: &Path, create: bool, patience: Duration) -> Result<Option<File>, Error> {
    if std::fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_file() || metadata.file_type().is_symlink()) {
        return Err(io_error("private project lock file is unsafe"));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(create).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let started = Instant::now();
    loop {
        match options.open(path) {
            Ok(file) => return Ok(Some(file)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !create => return Ok(None),
            Err(error) if in_passing(&error) && started.elapsed() < patience => std::thread::sleep(POLL),
            // The number says what a report couldn't otherwise; the path stays out of it.
            Err(error) => {
                let code = error.raw_os_error().map(|code| format!(" (os error {code})")).unwrap_or_default();
                return Err(Error::new(ErrorKind::Conflict, format!("cannot access private project lock file{code}")));
            }
        }
    }
}
/// Whether the system refuses a lock file only for the moment. Windows does so while a file is being
/// deleted, until its last handle closes, and while another program, such as a virus scanner, has it
/// open for itself: access denied (5), a sharing violation (32) or a delete that is pending (303).
fn in_passing(error: &std::io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 303))
}
fn try_lock(file: &File) -> Result<bool, Error> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(_)) => Err(io_error("project locking is unavailable")),
    }
}
/// Whether `path` names the open `file`, and not one that has taken its place.
fn is_at(file: &File, path: &Path) -> Result<bool, Error> {
    let held = file.try_clone().and_then(same_file::Handle::from_file).map_err(|_| io_error("cannot inspect private project lock file"))?;
    match same_file::Handle::from_path(path) {
        Ok(named) => Ok(named == held),
        // Moved away, or (Windows) being deleted or opened by another program: looked at again.
        Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied) || in_passing(&error) => Ok(false),
        Err(_) => Err(io_error("cannot inspect private project lock file")),
    }
}
fn io_error(message: &'static str) -> Error {
    Error::new(ErrorKind::Conflict, message)
}

#[cfg(test)]
mod tests;
