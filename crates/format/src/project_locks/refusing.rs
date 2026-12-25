//! A system that refuses lock files, with a clock that only its own waits move.
use super::*;
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

/// "Access denied", as this system numbers it.
pub(crate) const DENIED: i32 = if cfg!(windows) { 5 } else { 13 };

/// A number no system gives a kind of its own. A Mac says it where the disk has no locks to give.
pub(crate) const UNLISTED: i32 = 77;

/// Which step is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Open,
    Lock,
    Identify,
}
#[derive(Debug)]
pub(crate) struct Refusing {
    step: Step,
    /// The system's number for it.
    number: i32,
    /// How many more times it refuses.
    pub(crate) left: AtomicU32,
    start: Instant,
    waited: Mutex<Duration>,
    files: Mutex<BTreeSet<PathBuf>>,
}
impl Refusing {
    pub(crate) fn new(step: Step, times: u32) -> Arc<Self> {
        Self::with(step, times, DENIED)
    }
    pub(crate) fn with(step: Step, times: u32, number: i32) -> Arc<Self> {
        Arc::new(Self { step, number, left: AtomicU32::new(times), start: Instant::now(), waited: Mutex::default(), files: Mutex::default() })
    }
    pub(crate) fn waited(&self) -> Duration {
        *self.waited.lock().unwrap()
    }
    /// The files it refused to open.
    pub(crate) fn files(&self) -> BTreeSet<PathBuf> {
        self.files.lock().unwrap().clone()
    }
    fn refuses(&self, step: Step) -> Option<io::Error> {
        let refuse = |left: u32| (step == self.step).then(|| left.checked_sub(1)).flatten();
        self.left.try_update(Ordering::SeqCst, Ordering::SeqCst, refuse).is_ok().then(|| io::Error::from_raw_os_error(self.number))
    }
}
impl System for Refusing {
    fn open(&self, options: &OpenOptions, path: &Path) -> io::Result<File> {
        if let Some(error) = self.refuses(Step::Open) {
            self.files.lock().unwrap().insert(path.to_owned());
            return Err(error);
        }
        options.open(path)
    }
    fn try_lock(&self, file: &File) -> Result<(), TryLockError> {
        self.refuses(Step::Lock).map_or_else(|| file.try_lock(), |error| Err(TryLockError::Error(error)))
    }
    fn identify(&self, path: &Path) -> io::Result<same_file::Handle> {
        self.refuses(Step::Identify).map_or_else(|| same_file::Handle::from_path(path), Err)
    }
    /// As on Windows, on every system.
    fn in_passing(&self, error: &io::Error) -> bool {
        error.raw_os_error() == Some(DENIED)
    }
    fn now(&self) -> Instant {
        self.start + self.waited()
    }
    fn sleep(&self, time: Duration) {
        *self.waited.lock().unwrap() += time;
    }
}
