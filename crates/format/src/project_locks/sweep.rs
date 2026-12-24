//! Removing what NodeCraft leaves in its app-data folders, on a thread of its own: lock files
//! nobody uses, without collecting the folder's names and in small steps (a folder may hold
//! hundreds of thousands of them), and temporary files of writes that were cut off.
use super::{GRACE, Native, Passing, check_folder, is_at, open_lock, private_folder, retired_folder, try_lock};
use nodecraft_types::{Error, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

/// How a sweep paces itself.
#[derive(Clone, Copy, Debug)]
struct Pace {
    /// Before the first look, so starting the app comes first.
    delay: Duration,
    /// Lock files used (locked or released) more recently than this stay.
    idle: Duration,
    /// See [`GRACE`].
    grace: Duration,
    /// Files handled between two `pause`s.
    batch: u32,
    pause: Duration,
}
const PACE: Pace = Pace { delay: Duration::from_secs(10), idle: Duration::from_secs(24 * 60 * 60), grace: GRACE, batch: 32, pause: Duration::from_millis(2) };
/// Listing a folder while files leave it can miss some, so it is listed again while that helps.
const MAX_PASSES: usize = 16;

/// What a sweep has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Lock files moved out of the lock folder.
    pub retired: u64,
    /// Retired files deleted.
    pub removed: u64,
    /// Lock files that were left because a session holds them.
    pub held: u64,
    /// Temporary files deleted from the settings folder.
    pub leftovers: u64,
    /// The sweep ran to its end.
    pub finished: bool,
}
#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    report: Mutex<SweepReport>,
}
impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    /// Sleeps, unless stopped meanwhile. Whether to go on.
    fn wait(&self, duration: Duration) -> bool {
        let started = std::time::Instant::now();
        while !self.stopped() {
            let left = duration.saturating_sub(started.elapsed());
            if left.is_zero() {
                return true;
            }
            std::thread::park_timeout(left);
        }
        false
    }
    fn count(&self, add: impl FnOnce(&mut SweepReport)) {
        add(&mut self.report.lock().unwrap_or_else(PoisonError::into_inner));
    }
    fn report(&self) -> SweepReport {
        *self.report.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A running sweep. Stopping it, or dropping it, waits only for the file in hand; what is left is
/// swept by the next one.
pub struct AppDataSweep {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}
impl AppDataSweep {
    /// Starts sweeping the lock folder `locks` and the settings folder `settings` in the background.
    pub fn start(locks: PathBuf, settings: Option<PathBuf>) -> Result<Self, Error> {
        Self::start_with(locks, settings, PACE)
    }
    fn start_with(root: PathBuf, settings: Option<PathBuf>, pace: Pace) -> Result<Self, Error> {
        let shared = Arc::new(Shared::default());
        let state = shared.clone();
        let worker = std::thread::Builder::new()
            .name("nodecraft-lock-sweep".into())
            .spawn(move || Sweep { retired: retired_folder(&root), root, settings, pace, shared: &state, handled: 0 }.run())
            .map_err(|_| Error::new(ErrorKind::Conflict, "cannot start the app-data sweep"))?;
        Ok(Self { shared, worker: Some(worker) })
    }
    pub fn report(&self) -> SweepReport {
        self.shared.report()
    }
    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}
impl Drop for AppDataSweep {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What became of one file.
#[derive(PartialEq, Eq)]
enum Outcome {
    Done,
    Held,
    Left,
}
struct Sweep<'a> {
    root: PathBuf,
    retired: PathBuf,
    settings: Option<PathBuf>,
    pace: Pace,
    shared: &'a Shared,
    handled: u32,
}
impl Sweep<'_> {
    fn run(&mut self) {
        if !self.shared.wait(self.pace.delay) {
            return;
        }
        if let Some(settings) = self.settings.take() {
            let age = self.pace.idle;
            let leftovers = crate::leftovers::remove_old(&settings, age, &mut || self.step());
            self.shared.count(|report| report.leftovers = leftovers);
        }
        // No folder is made here when nothing locked anything yet.
        if check_folder(&self.root).is_ok() && private_folder(&self.retired).is_ok() {
            self.locks();
        }
        let finished = !self.shared.stopped();
        self.shared.count(|report| report.finished = finished);
    }
    /// Rests after every batch of files. Whether to go on.
    fn step(&mut self) -> bool {
        self.handled += 1;
        if self.handled < self.pace.batch {
            return !self.shared.stopped();
        }
        self.handled = 0;
        self.shared.wait(self.pace.pause)
    }
    fn locks(&mut self) {
        // What an earlier session retired.
        self.remove();
        self.retire();
        if self.shared.report().retired > 0 && self.shared.wait(self.pace.grace) {
            self.remove();
        }
    }
    fn retire(&mut self) {
        let (from, idle) = (self.root.clone(), self.pace.idle);
        for _ in 0..MAX_PASSES {
            let mut held = 0;
            let retired = self.pass(&from, idle, &mut held, Self::retire_one, |report| report.retired += 1);
            self.shared.count(|report| report.held = held);
            if retired == 0 {
                return;
            }
        }
    }
    fn remove(&mut self) {
        let (from, grace) = (self.retired.clone(), self.pace.grace);
        for _ in 0..MAX_PASSES {
            if self.pass(&from, grace, &mut 0, Self::remove_one, |report| report.removed += 1) == 0 {
                return;
            }
        }
    }
    /// Lists `folder` once and handles its lock files older than `age`; how many were done.
    fn pass(
        &mut self,
        folder: &Path,
        age: Duration,
        held: &mut u64,
        handle: fn(&Self, &Path, &std::ffi::OsStr) -> Result<Outcome, Error>,
        done: fn(&mut SweepReport),
    ) -> u64 {
        let mut total = 0;
        let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
        for entry in entries {
            if !self.step() {
                return total;
            }
            // A listing that fails won't get better by reading on.
            let Ok(entry) = entry else { return total };
            let name = entry.file_name();
            if !is_lock_name(&name) {
                continue;
            }
            // Of the entry itself, so a link is seen as one.
            let Ok(metadata) = entry.metadata() else { continue };
            if !metadata.is_file() || metadata.len() != 0 {
                continue;
            }
            let outcome = match metadata.modified().map(|modified| SystemTime::now().duration_since(modified)) {
                Ok(Ok(since)) if since >= age => handle(self, &entry.path(), &name),
                // Dated ahead, since the clock was set back: its age is counted from now on.
                Ok(Err(_)) => Self::redate(&entry.path()),
                _ => continue,
            };
            match outcome {
                Ok(Outcome::Done) => {
                    total += 1;
                    self.shared.count(done);
                }
                Ok(Outcome::Held) => *held += 1,
                Ok(Outcome::Left) | Err(_) => {}
            }
        }
        total
    }
    /// Moves an unused lock file aside, holding its lock from before the check to after the move. One
    /// that is refused in passing is left for the next sweep: nothing here waits for a single file.
    fn retire_one(&self, path: &Path, name: &std::ffi::OsStr) -> Result<Outcome, Error> {
        let Some(file) = open_lock(&Native, path, false, &mut Passing::none())? else { return Ok(Outcome::Left) };
        if !try_lock(&Native, &file, path)? {
            return Ok(Outcome::Held);
        }
        let target = self.retired.join(name);
        // Only the holder of this name's lock puts a file there, so it can't appear in between.
        if !is_at(&file, path)? || std::fs::symlink_metadata(&target).is_ok() {
            return Ok(Outcome::Left);
        }
        // The grace starts now.
        file.set_modified(SystemTime::now()).map_err(|_| super::io_error("cannot date a retired lock file"))?;
        std::fs::rename(path, target).map_err(|_| super::io_error("cannot retire a lock file"))?;
        Ok(Outcome::Done)
    }
    fn redate(path: &Path) -> Result<Outcome, Error> {
        if let Some(file) = open_lock(&Native, path, false, &mut Passing::none())? {
            file.set_modified(SystemTime::now()).map_err(|_| super::io_error("cannot date a lock file"))?;
        }
        Ok(Outcome::Left)
    }
    fn remove_one(&self, path: &Path, _name: &std::ffi::OsStr) -> Result<Outcome, Error> {
        let Some(file) = open_lock(&Native, path, false, &mut Passing::none())? else { return Ok(Outcome::Left) };
        if !try_lock(&Native, &file, path)? {
            return Ok(Outcome::Held);
        }
        if !is_at(&file, path)? {
            return Ok(Outcome::Left);
        }
        std::fs::remove_file(path).map_err(|_| super::io_error("cannot remove a retired lock file"))?;
        Ok(Outcome::Done)
    }
}
/// `[admission-]<64 lowercase hex digits>.lock`: a name NodeCraft gave. Anything else stays.
fn is_lock_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .map(|name| name.strip_prefix("admission-").unwrap_or(name))
        .and_then(|name| name.strip_suffix(".lock"))
        .is_some_and(|digest| digest.len() == 64 && digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

#[cfg(test)]
pub(super) mod tests;
