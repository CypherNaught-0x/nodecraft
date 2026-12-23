//! Read-only export jobs retain their own asset snapshot; document edits never wait for them.
#[cfg(not(target_arch = "wasm32"))]
use crate::save_runner::SaveJob;
use crate::{export::Exported, save_runner::SaveRunner};
use nodecraft_format::{AssetStore, asset_source::TransferCancel};
use nodecraft_types::{Error, ErrorKind};
use serde::Serialize;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportPhase {
    Queued,
    Checking,
    /// A deck's slides are being drawn; `progress` counts them.
    Drawing,
    Writing,
    Finishing,
    Completed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ExportResult {
    Exported {
        bytes: u64,
        /// What else the command returns when it runs in the foreground: what became of an image's
        /// recipe (`recipe`, `old_recipe`), or a deck export's slides and the parts it couldn't
        /// draw as asked.
        #[serde(flatten)]
        details: serde_json::Map<String, serde_json::Value>,
    },
    Results {
        report: crate::results_export::Report,
    },
    /// An `export.local_run` / `export.node_run` batch (#746): its per-entry outcome, exactly as
    /// the synchronous command returns it.
    Batch {
        outcome: serde_json::Value,
    },
    Cancelled,
    Failed {
        error: Error,
        name_taken: bool,
    },
}

/// Contains no destination path or project content. The most recent outcome remains until
/// another export is admitted, including cancellation and an abandoned runner job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExportStatus {
    pub id: u64,
    pub phase: ExportPhase,
    pub cancellable: bool,
    pub result: Option<ExportResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<ExportProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<nodecraft_format::media_zip::Progress>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExportProgress {
    pub completed: u32,
    pub total: u32,
    pub written: u32,
    pub failed: u32,
    /// How many recipe files were already there under the name of a slide written, for a deck's
    /// images. A result lists them; after a cancel only this says so.
    #[serde(skip_serializing_if = "none")]
    pub recipes_left: u32,
}

fn none(count: &u32) -> bool {
    *count == 0
}

/// A read-only receipt remains observable after its Session is replaced or dropped. It
/// retains no project, destination path or cancellation authority.
#[derive(Clone)]
pub struct ExportWatch(Arc<Control>);
impl ExportWatch {
    pub fn status(&self) -> ExportStatus {
        self.0.status()
    }
    /// Receipt identity survives Session replacement; numeric ids alone are session-local.
    pub fn same_job(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

pub(crate) struct Control {
    state: Mutex<ExportStatus>,
    pub(crate) cancel: TransferCancel,
}
impl Control {
    pub(crate) fn new(id: u64) -> Self {
        Self {
            state: Mutex::new(ExportStatus { id, phase: ExportPhase::Queued, cancellable: true, result: None, progress: None, archive: None }),
            cancel: TransferCancel::default(),
        }
    }
    pub(crate) fn phase(&self, phase: ExportPhase) -> Result<(), Error> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.cancel.check()?;
        state.phase = phase;
        // Cancellation and this transition use the same short lock. Once Finishing is visible,
        // publication cannot be cancelled: the atomic writer may be syncing or renaming.
        state.cancellable = phase != ExportPhase::Finishing;
        Ok(())
    }
    pub(crate) fn status(&self) -> ExportStatus {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
    pub(crate) fn archive_progress(&self, progress: nodecraft_format::media_zip::Progress) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.phase = if progress.verifying { ExportPhase::Checking } else { ExportPhase::Writing };
        state.archive = Some(progress);
    }
    pub(crate) fn finish(&self, outcome: Result<serde_json::Value, Error>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // An accepted cancel can race with a filesystem error that does not inspect the
        // token. Serialize its terminal result with cancellation and the finishing boundary.
        let result = if state.phase != ExportPhase::Finishing && self.cancel.check().is_err() {
            ExportResult::Cancelled
        } else {
            match outcome {
                Ok(written) => {
                    let mut details = if let serde_json::Value::Object(details) = written { details } else { Default::default() };
                    let bytes = details.remove("bytes").and_then(|bytes| bytes.as_u64()).unwrap_or(0);
                    ExportResult::Exported { bytes, details }
                }
                Err(error) if TransferCancel::is_cancellation(&error) => ExportResult::Cancelled,
                Err(error) => {
                    let name_taken = crate::export::name_conflict(&error);
                    ExportResult::Failed { error, name_taken }
                }
            }
        };
        state.result = Some(result);
        state.phase = ExportPhase::Completed;
        state.cancellable = false;
    }
    /// `completed` of `total` slides are done with, `written` of them to files of their own and
    /// `failed` not; refuses once the export is cancelled.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn drawing(&self, progress: ExportProgress) -> Result<(), Error> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.cancel.check()?;
        state.phase = ExportPhase::Drawing;
        state.progress = Some(progress);
        Ok(())
    }
    /// What [`Control::drawing`] counts, once a slide is done with. Kept after a cancel too: a
    /// file that was written stays, so the count must have it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn drawn(&self, progress: ExportProgress) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.progress = Some(progress);
    }
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    pub(crate) fn progress(&self, completed: u32, total: u32, written: u32, failed: u32) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.phase = ExportPhase::Writing;
        state.progress = Some(ExportProgress { completed, total, written, failed, recipes_left: 0 });
    }
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    pub(crate) fn finalizing(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.phase = ExportPhase::Finishing;
        state.cancellable = false;
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn finish_results(&self, outcome: Result<crate::results_export::Report, Error>) {
        match outcome {
            Ok(report) => {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.result = Some(ExportResult::Results { report });
                state.phase = ExportPhase::Completed;
                state.cancellable = false;
            }
            Err(error) => self.finish(Err(error)),
        }
    }
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    fn finish_batch(&self, outcome: Result<serde_json::Value, Error>) {
        match outcome {
            Ok(outcome) => {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.result = Some(ExportResult::Batch { outcome });
                state.phase = ExportPhase::Completed;
                state.cancellable = false;
            }
            Err(error) => self.finish(Err(error)),
        }
    }
    pub(crate) fn request_cancel(&self) -> Result<(), Error> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.cancellable {
            return Err(Error::new(ErrorKind::Conflict, "the export is finishing or has completed; it can no longer be cancelled"));
        }
        self.cancel.cancel();
        state.cancellable = false;
        Ok(())
    }
}

/// A blocked filesystem call retains the only process export slot until it returns. Cancelling
/// or replacing a Session must not create an unbounded series of replacement threads.
#[cfg(not(target_arch = "wasm32"))]
struct Lease(&'static AtomicBool);
#[cfg(not(target_arch = "wasm32"))]
impl Lease {
    fn acquire() -> Result<Self, Error> {
        static BUSY: AtomicBool = AtomicBool::new(false);
        BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self(&BUSY))
            .map_err(|_| Error::new(ErrorKind::Busy, "another export is still finishing; wait before exporting again"))
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct Completion {
    control: Arc<Control>,
    lease: Option<Lease>,
    finished: bool,
}
#[cfg(not(target_arch = "wasm32"))]
impl Completion {
    fn finish_results(&mut self, result: Result<crate::results_export::Report, Error>) {
        self.lease = None;
        self.control.finish_results(result);
        self.finished = true;
    }
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    fn finish_batch(&mut self, result: Result<serde_json::Value, Error>) {
        self.lease = None;
        self.control.finish_batch(result);
        self.finished = true;
    }
    fn finish(&mut self, result: Result<serde_json::Value, Error>) {
        self.lease = None;
        self.control.finish(result);
        self.finished = true;
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl Drop for Completion {
    fn drop(&mut self) {
        if !self.finished {
            self.lease = None;
            self.control.finish(
                self.control.cancel.check().and_then(|()| Err(Error::new(ErrorKind::Internal, "the export worker stopped before finishing; export again"))),
            );
        }
    }
}

#[derive(Default)]
pub(crate) struct Exports {
    #[cfg(not(target_arch = "wasm32"))]
    runner: Option<Arc<dyn SaveRunner>>,
    next: u64,
    current: Option<Arc<Control>>,
    /// An archive being built in memory, on a host without files (#1224).
    memory: Option<Box<crate::zip_export::MemoryJob>>,
}
impl Exports {
    pub(crate) fn set_runner(&mut self, runner: Arc<dyn SaveRunner>) {
        #[cfg(target_arch = "wasm32")]
        let _ = runner;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.runner = Some(runner);
        }
    }
    pub(crate) fn status(&self) -> Option<ExportStatus> {
        self.current.as_ref().map(|control| control.status())
    }
    pub(crate) fn watch(&self) -> Option<ExportWatch> {
        self.current.as_ref().map(|control| ExportWatch(Arc::clone(control)))
    }
    pub(crate) fn cancellable(&self, id: u64) -> Result<(), Error> {
        let status = self.status().filter(|status| status.id == id).ok_or_else(|| Error::new(ErrorKind::NotFound, "that export is no longer current"))?;
        if status.cancellable {
            Ok(())
        } else {
            Err(Error::new(ErrorKind::Conflict, "the export is finishing or has completed; it can no longer be cancelled"))
        }
    }
    pub(crate) fn cancel(&self, id: u64) -> Result<(), Error> {
        self.cancellable(id)?;
        self.current.as_ref().ok_or_else(|| Error::new(ErrorKind::NotFound, "that export is no longer current"))?.request_cancel()
    }
    /// Starts building `archive` in memory, a file at a time with [`Exports::step`]: how a host
    /// without files or an export worker (the browser) makes one.
    pub(crate) fn start_memory(&mut self, assets: &AssetStore, archive: crate::zip_export::Archive, limit: u64) -> Result<u64, Error> {
        if self.status().is_some_and(|status| status.result.is_none()) {
            return Err(Error::new(ErrorKind::Busy, "an export is already in progress; wait or cancel it"));
        }
        let id = self.next.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "too many exports; reopen the project"))?;
        let control = Arc::new(Control::new(id));
        let job = crate::zip_export::MemoryJob::new(assets.clone(), archive, limit, Arc::clone(&control))?;
        self.next = id;
        self.current = Some(control);
        self.memory = Some(Box::new(job));
        Ok(id)
    }
    /// Adds the next file to the archive being built in memory; the finished ZIP once it is whole.
    pub(crate) fn step(&mut self) -> Option<Vec<u8>> {
        let job = self.memory.as_mut()?;
        // A panic in it ends the export, as on the export worker; the project is untouched.
        let made = match crate::session::guard(|| Ok(job.step())) {
            Ok(None) => return None,
            Ok(Some(made)) => made,
            Err(error) => {
                job.fail(error);
                None
            }
        };
        self.memory = None;
        made
    }
    pub(crate) fn start(&mut self, assets: &AssetStore, what: Exported, path: PathBuf, overwrite: bool) -> Result<u64, Error> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (assets, what, path, overwrite);
            Err(Error::new(ErrorKind::Unsupported, "exporting to a file needs the desktop app"))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.status().is_some_and(|status| status.result.is_none()) {
                return Err(Error::new(ErrorKind::Busy, "an export is already in progress; wait or cancel it"));
            }
            let runner = self.runner.as_ref().ok_or_else(|| Error::new(ErrorKind::Unsupported, "background export needs an export runner"))?;
            let id = self.next.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "too many exports; reopen the project"))?;
            let lease = Lease::acquire()?;
            let control = Arc::new(Control::new(id));
            let snapshot = assets.clone();
            let mut completion = Completion { control: Arc::clone(&control), lease: Some(lease), finished: false };
            let job = SaveJob::new(move || {
                let result = crate::session::guard(|| crate::export::write_background(&snapshot, &what, &path, overwrite, &completion.control));
                drop((snapshot, what, path));
                completion.finish(result);
            });
            // Publish the receipt before handing off: even a runner that drops a queued job
            // produces a terminal outcome through Completion. A rejected spawn never runs inline.
            self.next = id;
            self.current = Some(control);
            if let Err(job) = runner.spawn(job) {
                drop(job);
                return Err(Error::new(ErrorKind::Internal, "the export worker couldn't start; export again"));
            }
            Ok(id)
        }
    }
    pub(crate) fn start_results(&mut self, assets: &AssetStore, plan: crate::results_export::Plan) -> Result<u64, Error> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (assets, plan);
            Err(Error::new(ErrorKind::Unsupported, "exporting to a file needs the desktop app"))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.status().is_some_and(|status| status.result.is_none()) {
                return Err(Error::new(ErrorKind::Busy, "an export is already in progress; wait or cancel it"));
            }
            let runner = self.runner.as_ref().ok_or_else(|| Error::new(ErrorKind::Unsupported, "background export needs an export runner"))?;
            let id = self.next.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "too many exports; reopen the project"))?;
            let lease = Lease::acquire()?;
            let control = Arc::new(Control::new(id));
            let snapshot = assets.clone();
            let mut completion = Completion { control: Arc::clone(&control), lease: Some(lease), finished: false };
            let job = SaveJob::new(move || {
                let result = crate::session::guard(|| crate::results_export::run(&snapshot, plan, &completion.control));
                drop(snapshot);
                completion.finish_results(result);
            });
            // Publish the receipt before handing off: even a runner that drops a queued job
            // produces a terminal outcome through Completion. A rejected spawn never runs inline.
            self.next = id;
            self.current = Some(control);
            if let Err(job) = runner.spawn(job) {
                drop(job);
                return Err(Error::new(ErrorKind::Internal, "the export worker couldn't start; export again"));
            }
            Ok(id)
        }
    }
}
impl Exports {
    /// Starts taking a backup apart on the export worker (`backup.restore`). It reads and writes
    /// files outside the project, so the session and the document are free at once.
    pub(crate) fn start_restore(&mut self, restore: crate::backup::Restore) -> Result<u64, Error> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = restore;
            Err(Error::new(ErrorKind::Unsupported, "restoring a backup needs the desktop app"))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.status().is_some_and(|status| status.result.is_none()) {
                return Err(Error::new(ErrorKind::Busy, "an export is still in progress; wait or cancel it"));
            }
            let runner = self.runner.as_ref().ok_or_else(|| Error::new(ErrorKind::Unsupported, "restoring in the background needs an export runner"))?;
            let id = self.next.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "too many exports; reopen the project"))?;
            let lease = Lease::acquire()?;
            let control = Arc::new(Control::new(id));
            let mut completion = Completion { control: Arc::clone(&control), lease: Some(lease), finished: false };
            let job = SaveJob::new(move || {
                let result = crate::session::guard(|| crate::backup::files::restore(&restore, &completion.control));
                drop(restore);
                completion.finish(result);
            });
            // As for the exports: the receipt is published before the hand-off, and a rejected
            // spawn never runs inline.
            self.next = id;
            self.current = Some(control);
            if let Err(job) = runner.spawn(job) {
                drop(job);
                return Err(Error::new(ErrorKind::Internal, "the restore couldn't start; try again"));
            }
            Ok(id)
        }
    }
    /// Starts a validated `export.local_run`/`export.node_run` batch on the export worker (#746).
    /// The job keeps its own grant and asset snapshot; the session and document are free at once.
    pub(crate) fn start_local(
        &mut self,
        assets: &AssetStore,
        plan: nodecraft_format::export::ExportPlan,
        host: crate::local_export::ExportHost,
    ) -> Result<u64, Error> {
        #[cfg(any(target_arch = "wasm32", not(unix)))]
        {
            let _ = (assets, plan, host);
            Err(Error::new(ErrorKind::Unsupported, "secure folder export requires descriptor-relative no-follow file operations on this platform"))
        }
        #[cfg(all(unix, not(target_arch = "wasm32")))]
        {
            if self.status().is_some_and(|status| status.result.is_none()) {
                return Err(Error::new(ErrorKind::Busy, "an export is already in progress; wait or cancel it"));
            }
            let runner = self.runner.as_ref().ok_or_else(|| Error::new(ErrorKind::Unsupported, "background export needs an export runner"))?;
            let id = self.next.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "too many exports; reopen the project"))?;
            let lease = Lease::acquire()?;
            let control = Arc::new(Control::new(id));
            let snapshot = assets.clone();
            let mut completion = Completion { control: Arc::clone(&control), lease: Some(lease), finished: false };
            let job = SaveJob::new(move || {
                let result = crate::session::guard(|| {
                    crate::local_export::run_background(&snapshot, &plan, &host, &completion.control).map(|outcome| crate::local_export::outcome_json(&outcome))
                });
                drop((snapshot, plan, host));
                completion.finish_batch(result);
            });
            // As for the other exports: the receipt is published before the hand-off, and a
            // rejected spawn never runs inline.
            self.next = id;
            self.current = Some(control);
            if let Err(job) = runner.spawn(job) {
                drop(job);
                return Err(Error::new(ErrorKind::Internal, "the export worker couldn't start; export again"));
            }
            Ok(id)
        }
    }
}
impl Drop for Exports {
    fn drop(&mut self) {
        if let Some(control) = &self.current {
            control.cancel.cancel();
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
