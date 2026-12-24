//! Live recompute in the app (#88): after an edit, stale action nodes on the shown canvas are
//! recomputed on a worker thread (in the browser, which has none, a few jobs in each frame,
//! #1072) and their results recorded into the edit's undo step (`engine::live_actions`). At most one recompute runs at a time; a round
//! that finishes already out of date is dropped and the next one starts from the current
//! document, so cards follow edits at the speed the work allows.
//!
//! A slider being dragged isn't in the document yet. While it drags, the same worker computes a
//! preview from its value on scaled-down images, and the cards it changes show that preview's
//! results; nothing is recorded. Releasing the slider records the value, and the full-size round
//! that follows replaces the preview.
use super::NodeCraftApp;
use nodecraft_engine::action_exec::is_storage_busy;
use nodecraft_engine::live_actions::{self, Draft, LiveJob, LiveOutcome, LivePreview};
use nodecraft_engine::session::DocumentLineage;
use nodecraft_types::{CanvasId, Error, NodeId};
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant as FrameClock;
/// The clock a round taken in the frame is timed by: `std`'s isn't in the browser.
#[cfg(target_arch = "wasm32")]
use web_time::Instant as FrameClock;

/// The most of a frame a round taken in the frame (the browser's, #1072) uses before it yields to
/// drawing. A job is never split, so one that runs longer holds that frame alone.
const FRAME_BUDGET: Duration = Duration::from_millis(8);

/// How long after a round that met busy storage the next one tries its cards again, in seconds.
const LOOK_AGAIN: f64 = 1.0;

/// Said of a card that busy storage kept from being recomputed.
const STORAGE_BUSY: &str = "The project's storage is busy, perhaps with a large import. This card updates when it is free.";

/// Longest the app waits, when it closes, for a recompute still running (#594).
#[cfg(not(target_arch = "wasm32"))]
const CLOSE_WAIT: Duration = nodecraft_engine::action_exec::CAPTURE_CLOSE_WAIT;

/// The exact owner and input snapshot whose worker may still publish an outcome.
struct LiveScope {
    owner: DocumentLineage,
    canvas: CanvasId,
    base: u64,
    preview: bool,
    draft: Option<Draft>,
}
impl LiveScope {
    fn matches(&self, app: &NodeCraftApp, ctx: &egui::Context) -> bool {
        app.session.is_current_document(&self.owner)
            && self.canvas == app.canvas
            && self.base == app.session.revision()
            && (!self.preview || self.draft.as_ref().is_some_and(|draft| app.dragging(ctx).as_ref() == Some(draft)))
    }
}

pub(super) struct Live {
    running: Option<Receiver<Result<LiveOutcome, Error>>>,
    scope: Option<LiveScope>,
    owner: Option<DocumentLineage>,
    /// The worker computing `running`, waited for when the app closes (#594).
    #[cfg(not(target_arch = "wasm32"))]
    worker: Option<std::thread::JoinHandle<()>>,
    cancel: Option<live_actions::LiveCancel>,
    /// A round taken a few jobs at a time in the frame, and where its outcome goes (`running`
    /// waits on it): the browser's way, which has no worker threads (#1072).
    stepping: Option<(live_actions::LiveRound, std::sync::mpsc::Sender<Result<LiveOutcome, Error>>)>,
    /// How much of a frame a round taken in the frame may use.
    budget: Duration,
    /// Takes rounds in the frame even where threads exist, as the browser does (tests).
    #[cfg(test)]
    pub(super) in_frame: bool,
    /// Less work than a round is given, for tests.
    #[cfg(test)]
    pub(super) work_limit: Option<usize>,
    /// The canvas and revision last looked at.
    checked: Option<(CanvasId, u64)>,
    /// Nodes that failed, with the input hash they failed with: not retried (or reported
    /// again) until their inputs or settings change.
    failed: BTreeMap<NodeId, nodecraft_types::Blake3>,
    pub(super) errors: crate::text_preview::Failures,
    /// The canvas as it was when there was nothing to recompute: moving its nodes changes the
    /// revision but not that (#549).
    settled: Option<live_actions::Settled>,
    /// When, on the context's clock, to look again though nothing changed: a round met busy
    /// storage, which says nothing about its cards (#1256).
    again: Option<f64>,
    /// The drag preview the cards show, until the full-size round lands or the drag ends.
    preview: Option<LivePreview>,
    /// The draft last previewed, on which canvas and revision: not previewed again until it moves.
    previewed: Option<(CanvasId, u64, Draft)>,
    /// The preview images each card last showed in full, kept while the next ones decode.
    held: BTreeMap<NodeId, Vec<Vec<crate::preview::Preview>>>,
    /// Times a frame asked the engine what live work is pending, as counted by [`Live::noticed`].
    #[cfg(test)]
    pub(super) pending_looks: usize,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            running: None,
            scope: None,
            owner: None,
            #[cfg(not(target_arch = "wasm32"))]
            worker: None,
            cancel: None,
            stepping: None,
            budget: FRAME_BUDGET,
            #[cfg(test)]
            in_frame: false,
            #[cfg(test)]
            work_limit: None,
            checked: None,
            failed: BTreeMap::new(),
            errors: Default::default(),
            settled: None,
            again: None,
            preview: None,
            previewed: None,
            held: BTreeMap::new(),
            #[cfg(test)]
            pending_looks: 0,
        }
    }
}

impl Live {
    /// Takes the round being stepped in the frame further, for at most the frame's budget and at
    /// least one job. Whether it is still going (the frame should repaint).
    fn step_in_frame(&mut self) -> bool {
        let Some((mut round, send)) = self.stepping.take() else { return false };
        let started = FrameClock::now();
        loop {
            if let Some(outcome) = round.step() {
                // `running` takes it from here, as from a worker.
                let _ = send.send(outcome);
                return false;
            }
            if started.elapsed() >= self.budget {
                self.stepping = Some((round, send));
                return true;
            }
        }
    }

    /// Whether rounds run in the frame rather than on a worker.
    fn in_frame(&self) -> bool {
        #[cfg(test)]
        if self.in_frame {
            return true;
        }
        cfg!(target_arch = "wasm32")
    }

    /// The budget a round taken in the frame has each frame (tests).
    #[cfg(test)]
    pub(super) fn set_budget(&mut self, budget: Duration) {
        self.budget = budget;
    }

    /// Whether a round is being taken in the frame (tests).
    #[cfg(test)]
    pub(super) fn stepping(&self) -> bool {
        self.stepping.is_some()
    }

    pub(super) fn cancel(&self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }

    /// The preview result shown for `node` on `canvas` instead of its own, while a slider drags
    /// (#88), with the store holding its images.
    pub(super) fn preview(
        &self,
        session: &nodecraft_engine::Session,
        canvas: CanvasId,
        node: NodeId,
    ) -> Option<(&nodecraft_graph::Generation, &nodecraft_format::AssetStore)> {
        if self.owner.as_ref().is_none_or(|owner| !session.is_current_document(owner)) {
            return None;
        }
        let preview = self.preview.as_ref().filter(|preview| preview.canvas == canvas)?;
        Some((preview.results.get(&node)?, &preview.staged))
    }

    /// `rows`, the preview images `node` shows, once they are all ready; until then the last
    /// ones that were, so a drag doesn't blank the card at every step.
    pub(super) fn steady(&mut self, node: NodeId, rows: Vec<Vec<crate::preview::Preview>>) -> Vec<Vec<crate::preview::Preview>> {
        if rows.iter().flatten().all(|image| matches!(image, crate::preview::Preview::Ready { .. })) {
            self.held.insert(node, rows.clone());
            return rows;
        }
        self.held.get(&node).cloned().unwrap_or(rows)
    }

    /// Stops showing a preview: the cards show their own results again.
    fn drop_preview(&mut self) {
        self.preview = None;
        self.previewed = None;
        self.held.clear();
    }

    /// Records that a frame is about to ask the engine what live work is pending. In the build
    /// people run that is nothing at all; tests count the asks, because the `settled` skip above
    /// changes no document, notice or result, and a test that watched wall-clock time instead
    /// would be measuring this machine (#556).
    #[cfg(test)]
    fn noticed(&mut self) {
        self.pending_looks += 1;
    }

    #[cfg(not(test))]
    fn noticed(&self) {}

    /// Why `node` couldn't be recomputed, the last time that was tried.
    pub(super) fn failure(&self, canvas: CanvasId, node: NodeId) -> Option<&str> {
        self.errors.get(&(canvas, node)).map(|(_, reason)| reason.as_str())
    }

    /// Whether a round is being taken right now (tests). One that recorded nothing leaves the app
    /// not knowing that the canvas is settled, though nothing more is done.
    #[cfg(test)]
    pub(super) fn working(&self) -> bool {
        self.running.is_some()
    }

    /// Whether `canvas` was looked at as it is in `revision`, and nothing is being recomputed for it (tests).
    #[cfg(test)]
    pub(super) fn done(&self, canvas: CanvasId, revision: u64) -> bool {
        self.checked == Some((canvas, revision)) && self.running.is_none()
    }

    /// Whether the app believes this canvas has nothing to recompute right now (#556, tests).
    #[cfg(test)]
    pub(super) fn settled(&self) -> bool {
        self.settled.is_some()
    }
}

impl NodeCraftApp {
    /// The granted plugins changed (#173): the canvas is looked at again, and plugin cards that
    /// failed are retried, since their input hash doesn't cover the package that ran them.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn plugins_changed(&mut self) {
        self.live.cancel();
        self.live.checked = None;
        self.live.settled = None;
        let document = self.session.document();
        let plugin =
            |node: &NodeId| document.canvases().values().any(|c| c.nodes().get(node).is_some_and(|n| nodecraft_engine::plugin_runtime::is_plugin(&n.kind)));
        self.live.failed.retain(|node, _| !plugin(node));
        self.live.errors.retain(|(_, node), _| !plugin(node));
        self.text_previews.invalidate();
    }

    /// Every frame: records a finished recompute, and starts the next one if the document
    /// changed. Repaints while work is running so its result shows as soon as it lands.
    pub(super) fn live_recompute(&mut self, ctx: &egui::Context) {
        // Recording a result while a background save writes would wait for the disk on this
        // thread (#367): a finished round stays in its channel until the save settles, and a
        // round taken in the frame waits too, going on once the save repaints.
        if self.session.file_status().saving {
            return;
        }
        let owner = self.session.document_lineage();
        if self.live.owner.as_ref().is_some_and(|old| !self.session.is_current_document(old)) {
            self.live.cancel();
            self.live.checked = None;
            self.live.settled = None;
            self.live.failed.clear();
            self.live.errors.clear();
            self.live.drop_preview();
        }
        self.live.owner = Some(owner);
        let obsolete = self.live.scope.as_ref().is_some_and(|scope| !scope.matches(self, ctx))
            || self.live.cancel.as_ref().is_some_and(live_actions::LiveCancel::is_cancelled);
        if obsolete {
            // Signal before polling: an empty channel must not leave superseded work running.
            self.live.cancel();
        }
        // A round taken in the frame goes on here; cancelled, it ends at its next step and its
        // error reaches `running` as a worker's would.
        if self.live.step_in_frame() {
            ctx.request_repaint();
        }
        if let Some(receiver) = &self.live.running {
            match receiver.try_recv() {
                Ok(Ok(outcome)) if outcome.is_preview() => {
                    self.live.running = None;
                    // One made for a document since changed, or a drag since ended, is dropped:
                    // the round that follows shows the truth.
                    let dragging = self.dragging(ctx).is_some();
                    if let Some(preview) =
                        outcome.into_preview().filter(|p| !obsolete && dragging && p.canvas == self.canvas && p.base == self.session.revision())
                    {
                        self.live.preview = Some(preview);
                    }
                }
                Ok(Ok(outcome)) => {
                    self.live.running = None;
                    self.live.settled = None;
                    if !obsolete {
                        // One made again after its storage was busy has the inputs it failed with.
                        for (node, _) in &outcome.results {
                            self.live.errors.remove(&(outcome.canvas, *node));
                        }
                        if outcome.canvas == self.canvas && outcome.base == self.session.revision() {
                            self.live_failures(&outcome.failed);
                            let busy = outcome.failed.iter().any(|(_, reason, _)| is_storage_busy(reason));
                            self.live.again = busy.then(|| ctx.input(|input| input.time) + LOOK_AGAIN);
                        }
                        let (canvas, made) = (outcome.canvas, outcome.made());
                        match live_actions::apply(&mut self.session, outcome) {
                            Ok(true) => self.settled_live(canvas, made),
                            Ok(false) => {}
                            Err(error) => log::warn!("live result not recorded: {}", error.message),
                        }
                    }
                }
                Ok(Err(error)) => {
                    self.live.running = None;
                    if !obsolete && error.kind != nodecraft_types::ErrorKind::Conflict {
                        log::warn!("live recompute failed: {}", error.message);
                    }
                }
                // The worker asks for a repaint when it is done.
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.live.running = None,
            }
        }
        if self.live.running.is_none() {
            self.live.scope = None;
            self.live.cancel = None;
        }
        self.live_round(ctx);
        let dragging = self.dragging(ctx);
        // A preview shows until the rounds after the drag have settled (its value recorded and
        // everything it feeds recomputed), or the drag ended with nothing to run.
        if dragging.is_none() && self.live.running.is_none() {
            self.live.drop_preview();
        }
        if self.live.preview.as_ref().is_some_and(|preview| preview.canvas != self.canvas) {
            self.live.drop_preview();
        }
        if self.live.running.is_some() {
            return;
        }
        let Some(draft) = dragging else { return };
        let at = (self.canvas, self.session.revision(), draft);
        if self.live.previewed.as_ref() == Some(&at) {
            return;
        }
        let job = live_actions::preview(&self.session, self.canvas, &at.2);
        self.live.previewed = Some(at);
        match job {
            Ok(Some(job)) => self.live_spawn(ctx, job),
            Ok(None) => {}
            Err(error) => log::debug!("no drag preview: {}", error.message),
        }
    }

    /// Cards of `canvas` whose run failed have their result after all: neither they nor a notice say
    /// that it failed. One that may have been charged keeps the notice that says so.
    fn settled_live(&mut self, canvas: CanvasId, made: Vec<NodeId>) {
        let mut right = Vec::new();
        for node in made {
            if self.runs.as_mut().is_none_or(|runs| runs.made_live(canvas, node)) {
                right.push((canvas, node));
            } else {
                self.notices.told(((canvas, node), super::notices::Work::Live), &mut self.notice);
            }
        }
        self.notices.settled(&right, &mut self.notice);
    }

    /// The slider dragged on the shown canvas, as a draft, if one is. A draft left behind by a
    /// slider released where it wasn't drawn (scrolled away, zoomed out) isn't a drag.
    fn dragging(&self, ctx: &egui::Context) -> Option<Draft> {
        if !ctx.input(|input| input.pointer.any_down()) {
            return None;
        }
        let canvas = self.session.document().canvases().get(&self.canvas)?;
        self.editors.iter().filter(|(id, _)| canvas.nodes().contains_key(id)).find_map(|(id, editor)| {
            let (name, value) = editor.dragging()?;
            let value = nodecraft_types::Number::new(value).ok()?;
            Some(Draft { node: *id, name: name.to_owned(), value: nodecraft_types::Value::Number(value) })
        })
    }

    /// Starts the round the document needs, if it changed since the last one.
    fn live_round(&mut self, ctx: &egui::Context) {
        if self.live.running.is_some() {
            return;
        }
        let now = (self.canvas, self.session.revision());
        if self.live.checked == Some(now) {
            let Some(at) = self.live.again else { return };
            let left = at - ctx.input(|input| input.time);
            if left > 0.0 {
                // Nothing else may bring a frame.
                ctx.request_repaint_after(Duration::from_secs_f64(left.min(LOOK_AGAIN)));
                return;
            }
        }
        self.live.again = None;
        self.live.checked = Some(now);
        if self.live.settled.as_ref().is_some_and(|settled| settled.holds(&self.session, self.canvas)) {
            return;
        }
        self.live.settled = None;
        self.live.noticed();
        let job = match live_actions::pending(&self.session, self.canvas, &self.live.failed) {
            Ok(Some(job)) => job,
            Ok(None) => {
                self.live.settled = live_actions::Settled::now(&self.session, self.canvas);
                return;
            }
            Err(error) => {
                log::warn!("live recompute can't plan: {}", error.message);
                return;
            }
        };
        self.live_spawn(ctx, job);
    }

    /// Computes `job` on a worker thread; in the browser, which has none, a few jobs in each of
    /// the frames that follow.
    #[cfg_attr(target_arch = "wasm32", allow(clippy::needless_return))]
    fn live_spawn(&mut self, ctx: &egui::Context, job: LiveJob) {
        #[cfg(test)]
        let job = match self.live.work_limit {
            Some(units) => job.with_work_limit(units),
            None => job,
        };
        let owner = self.session.document_lineage();
        self.live.owner = Some(owner.clone());
        self.live.scope = Some(LiveScope {
            owner,
            canvas: job.canvas,
            base: job.base,
            preview: job.is_preview(),
            draft: if job.is_preview() { self.dragging(ctx) } else { None },
        });
        self.live.cancel = Some(job.cancel_handle());
        let (send, receive) = channel();
        // The browser has no worker threads: there the round is taken a few jobs at a time in the
        // frames that follow, so drawing goes on between them (#1072).
        if self.live.in_frame() {
            self.live.stepping = Some((live_actions::LiveRound::new(job), send));
            self.live.running = Some(receive);
            ctx.request_repaint();
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let repaint = ctx.clone();
            let started = std::thread::Builder::new().name("nodecraft-live".into()).spawn(move || {
                // Report a panic even if this finished worker's handle is replaced next frame.
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live_actions::compute(job))).unwrap_or_else(|_| {
                    log::warn!("live recompute worker panicked");
                    Err(Error::new(nodecraft_types::ErrorKind::Internal, "live recompute worker failed"))
                });
                let _ = send.send(result);
                crate::wake::wake(&repaint);
            });
            match started {
                Ok(worker) => {
                    self.live.running = Some(receive);
                    self.live.worker = Some(worker);
                }
                Err(_) => {
                    self.live.scope = None;
                    self.live.cancel = None;
                    log::warn!("live recompute: no worker thread");
                }
            }
        }
    }

    /// Remembers what failed, shown once as a notice, so it isn't retried until its inputs or
    /// settings change. One that only met busy storage is tried again soon, and so are the cards
    /// that got nothing from it.
    fn live_failures(&mut self, failed: &[(NodeId, String, Option<nodecraft_types::Blake3>)]) {
        if !failed.is_empty() {
            self.text_previews.invalidate();
        }
        self.live.errors.retain(|(canvas, node), _| self.session.document().canvases().get(canvas).is_some_and(|c| c.nodes().contains_key(node)));
        let busy = failed.iter().any(|(_, reason, _)| is_storage_busy(reason));
        for (node, reason, hash) in failed {
            let Some(hash) = hash else { continue };
            let reason = if is_storage_busy(reason) { STORAGE_BUSY } else { reason };
            let skipped = busy && nodecraft_engine::run_jobs::is_skipped(reason);
            if self.live.errors.len() >= 4096 {
                self.live.errors.pop_first();
            }
            let said = self.live.errors.insert((self.canvas, *node), (*hash, reason.chars().take(1024).collect()));
            // Said once, and only of the card itself, not of those after it.
            let again = if skipped {
                true
            } else if reason == STORAGE_BUSY {
                said.is_some_and(|(before, _)| before == *hash)
            } else {
                self.live.failed.insert(*node, *hash) == Some(*hash)
            };
            if !again {
                // A warning, timed: the card keeps showing the failure itself, and recomputes run
                // after every edit, so sticky errors would pile up while the person types.
                let failed = [((self.canvas, *node), super::notices::Work::Live)];
                self.notice = self.notices.failure(super::notices::NoticeKind::Warning, crate::palette::sentence(reason), failed, None);
            }
        }
    }
}

/// A worker left running when the process exits can be inside a GPU driver (a 3D capture or a
/// shader), and a driver torn down under it crashes the process (#594). Closing waits for it,
/// for at most [`CLOSE_WAIT`]. (The browser has no worker threads.)
#[cfg(not(target_arch = "wasm32"))]
impl Live {
    pub(super) fn stop(&mut self, deadline: Instant) {
        self.cancel();
        let Some(worker) = self.worker.take() else { return };
        match wait_for_worker(worker, deadline) {
            WorkerExit::Finished => {}
            WorkerExit::Panicked => log::warn!("live recompute worker panicked at close"),
            WorkerExit::TimedOut => log::warn!("live recompute still running at close"),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, PartialEq, Eq)]
enum WorkerExit {
    Finished,
    Panicked,
    TimedOut,
}

#[cfg(not(target_arch = "wasm32"))]
fn wait_for_worker(worker: std::thread::JoinHandle<()>, deadline: Instant) -> WorkerExit {
    while !worker.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5).min(deadline.saturating_duration_since(Instant::now())));
    }
    if !worker.is_finished() {
        WorkerExit::TimedOut
    } else if worker.join().is_err() {
        WorkerExit::Panicked
    } else {
        WorkerExit::Finished
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Live {
    fn drop(&mut self) {
        // A Harness drop cancels only this round. Process-wide draining belongs to on_exit.
        self.stop(Instant::now() + CLOSE_WAIT);
    }
}

#[cfg(test)]
mod tests;
