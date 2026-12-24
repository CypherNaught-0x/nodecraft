//! Reading what a step takes from the project's storage. While a large file is imported or saved
//! the storage is in use, which says nothing about the step's own files: the step waits for it, on
//! the thread it has to itself (`long_running`), and looks for a Stop as it does (#1256). If the
//! storage stays in use the step fails and says so. It never goes on without the file.
use super::LocalActions;
use nodecraft_exec::run::Watch;
use nodecraft_format::{PreviewAssetRead, PreviewReadError};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    cell::Cell,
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
    /// The longest one step waits, over everything it reads.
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
    /// Ends `step` if it was stopped, its host is closing or its live round is over.
    pub(super) fn check_step(&self, step: &Step<'_>) -> Result<(), String> {
        self.check_work()?;
        if (step.watch.cancelled)() {
            return Err(self.control_error("action was cancelled".into()));
        }
        Ok(())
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
        let waited = step.waited.get();
        let left = self.patience.most.saturating_sub(waited);
        if left.is_zero() {
            return Err(Unread::Step(STORAGE_BUSY.into()));
        }
        if waited >= self.patience.silent && !step.said.replace(true) {
            (step.watch.report)(Report::Waiting("Waiting for the project's storage".into()));
        }
        let started = Instant::now();
        std::thread::sleep(EVERY.min(left));
        step.waited.set(waited.saturating_add(started.elapsed()));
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
