//! Reading what a step takes from the project's storage. While a large file is imported or saved
//! the storage is in use, which says nothing about the step's own files: the step waits for it, on
//! the thread it has to itself (`long_running`), and looks for a Stop as it does (#1256). If the
//! storage stays in use the step fails and says so. It never goes on without the file.
//!
//! With its files read, a step takes one of the app's few turns before it decodes them ([`Turn`]):
//! many may wait at once, but few hold a decoded photo.
use super::LocalActions;
use nodecraft_exec::run::Watch;
use nodecraft_format::{PreviewAssetRead, PreviewReadError};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    cell::Cell,
    sync::{Condvar, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Said when a step gives up on the project's storage.
pub const STORAGE_BUSY: &str = "the project's storage stayed busy, perhaps with a large import; run the card again when that is done";

/// Whether an action failed for `reason` because the project's storage was in use, which says
/// nothing about the card: the same work succeeds later.
pub fn is_storage_busy(reason: &str) -> bool {
    reason.contains(STORAGE_BUSY)
}

/// How a step waits for storage.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub(super) struct Patience {
    /// The longest one step waits, over everything it reads; in a live round, the longest all of
    /// its steps wait together.
    pub most: Duration,
    /// How long it waits before its card says so: other steps hold the storage for an instant.
    pub silent: Duration,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for Patience {
    fn default() -> Self {
        Self { most: Duration::from_secs(30), silent: Duration::from_millis(500) }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Patience {
    /// A live round takes its steps one after another and shows nothing before the last, so it
    /// soon goes on without those that wait. The app tries them again.
    pub const LIVE: Self = Self { most: Duration::from_secs(1), silent: Duration::from_millis(500) };
}

/// How many steps work on pictures, PDFs and models at once in the whole app. Each may take about
/// 1 GiB for a moment (docs/image-actions.md), however many runs are going.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const TURNS: usize = 2;
#[cfg(not(target_arch = "wasm32"))]
static TAKEN: Mutex<usize> = Mutex::new(0);
#[cfg(not(target_arch = "wasm32"))]
static GIVEN_BACK: Condvar = Condvar::new();

/// The right to work on what a step has read, until this is dropped. Take it once everything is
/// read, so a step that waits for storage keeps no other from working.
pub(super) struct Turn {
    #[cfg(not(target_arch = "wasm32"))]
    counted: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Turn {
    fn drop(&mut self) {
        if self.counted {
            let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
            *taken = taken.saturating_sub(1);
            GIVEN_BACK.notify_one();
        }
    }
}

/// How often a waiting step looks at the storage, and for a Stop.
#[cfg(not(target_arch = "wasm32"))]
const EVERY: Duration = Duration::from_millis(20);

/// One action at work: who watches it, and how long it has waited for storage so far.
pub(super) struct Step<'a> {
    pub watch: Watch<'a>,
    #[cfg(not(target_arch = "wasm32"))]
    waited: Cell<Duration>,
    #[cfg(not(target_arch = "wasm32"))]
    said: Cell<bool>,
}

impl<'a> Step<'a> {
    pub fn new(watch: Watch<'a>) -> Self {
        Self {
            watch,
            #[cfg(not(target_arch = "wasm32"))]
            waited: Cell::default(),
            #[cfg(not(target_arch = "wasm32"))]
            said: Cell::default(),
        }
    }
}

/// Why a stored input gave no bytes.
pub(super) enum Unread {
    /// The input itself can't be read.
    Input(PreviewReadError),
    /// The step ends here, for this reason: it was stopped, or the storage stayed busy.
    Step(String),
}

impl Unread {
    /// The reason to fail with, `input` saying what is wrong with the input.
    pub fn reason(self, input: impl FnOnce(PreviewReadError) -> String) -> String {
        match self {
            Self::Input(error) => input(error),
            Self::Step(reason) => reason,
        }
    }
}

impl LocalActions {
    /// Has its steps wait for storage for `most` at most, where that is given.
    #[cfg(test)]
    pub(crate) fn with_storage_wait(mut self, most: Option<Duration>) -> Self {
        self.patience.most = most.unwrap_or(self.patience.most);
        self
    }

    /// Ends `step` if it was stopped, its host is closing or its live round is over.
    pub(super) fn check_step(&self, step: &Step<'_>) -> Result<(), String> {
        self.check_work()?;
        if (step.watch.cancelled)() {
            return Err(self.control_error("action was cancelled".into()));
        }
        Ok(())
    }

    /// This step's turn to work on what it read, or why it ends while it waits for one. A live
    /// round needs none: there is one at a time, and a drag preview mustn't wait behind a batch.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn turn(&self, step: &Step<'_>) -> Result<Turn, String> {
        if self.work.is_some() {
            return Ok(Turn { counted: false });
        }
        loop {
            self.check_step(step)?;
            let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
            if *taken < TURNS {
                *taken = taken.saturating_add(1);
                return Ok(Turn { counted: true });
            }
            // Looks for a Stop as often as a step that waits for storage does.
            drop(GIVEN_BACK.wait_timeout(taken, EVERY));
        }
    }

    /// The browser has one thread, which takes one step at a time.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn turn(&self, step: &Step<'_>) -> Result<Turn, String> {
        self.check_step(step).map(|()| Turn {})
    }

    /// The bytes of `input`, once the storage is free.
    pub(super) fn read_stored(&self, input: &PreviewAssetRead, step: &Step<'_>) -> Result<Vec<u8>, Unread> {
        loop {
            self.check_step(step).map_err(Unread::Step)?;
            match input.read_verified(&Default::default(), &Default::default()) {
                Ok(bytes) => {
                    self.waited_for_storage(step);
                    return Ok(bytes);
                }
                Err(PreviewReadError::Busy) => self.wait_for_storage(step)?,
                Err(error) => return Err(Unread::Input(error)),
            }
        }
    }

    /// Waits a moment for storage another thread is using, unless `step` has waited long enough.
    #[cfg(not(target_arch = "wasm32"))]
    fn wait_for_storage(&self, step: &Step<'_>) -> Result<(), Unread> {
        use nodecraft_exec::run::Report;
        // The steps of a live round wait together.
        let shared = self.work.as_ref().map(|work| work.waited.lock().unwrap_or_else(PoisonError::into_inner));
        let waited = shared.as_deref().copied().unwrap_or(step.waited.get());
        let left = self.patience.most.saturating_sub(waited);
        if left.is_zero() {
            return Err(Unread::Step(STORAGE_BUSY.into()));
        }
        if waited >= self.patience.silent && !step.said.replace(true) {
            (step.watch.report)(Report::Waiting("Waiting for the project's storage".into()));
        }
        let started = Instant::now();
        std::thread::sleep(EVERY.min(left));
        let waited = waited.saturating_add(started.elapsed());
        match shared {
            Some(mut shared) => *shared = waited,
            None => step.waited.set(waited),
        }
        Ok(())
    }

    /// The browser has one thread, so nothing there can hold the storage meanwhile.
    #[cfg(target_arch = "wasm32")]
    fn wait_for_storage(&self, _: &Step<'_>) -> Result<(), Unread> {
        Err(Unread::Step(STORAGE_BUSY.into()))
    }

    /// Takes back what the card said about waiting.
    fn waited_for_storage(&self, step: &Step<'_>) {
        #[cfg(not(target_arch = "wasm32"))]
        if step.said.replace(false) {
            (step.watch.report)(nodecraft_exec::run::Report::Progress { fraction: None, message: "Working".into() });
        }
        #[cfg(target_arch = "wasm32")]
        let _ = step;
    }
}
