//! Drives authorized runs in a host (#409): the production counterpart of the driver goldens.
//!
//! [`RunHost::register`] provides the session's `run.start` service and [`RunHost::install`] its
//! budget resources. `run.start` hands each accepted run to the host's inbox; [`RunHost::pump`],
//! called on the UI thread every frame, does the rest:
//!
//! 1. **Authorize** the prepared run against the session as it is now.
//! 2. **Queue** its jobs: model jobs through [`AuthorizedRun::queued_job_with_media`] (media read
//!    from the session's assets, #502) on a [`ProviderRunner`] held to the shared [`JobBudget`],
//!    sources and local actions on a [`SourceRunner`]. The driver runs on the host's [`Runtime`].
//! 3. **Absorb** what the driver reports. A finished model job's outputs are converted
//!    ([`crate::generate::produced`]), its assets imported, and the step advanced. Every model job that
//!    ends, however it ends, is let go with `ProviderRunner::forget`, which settles its
//!    reservation: charged as unresolved when it may have been billed, released when it provably
//!    wasn't.
//! 4. **Record** each finished step with `run.record` as soon as it finishes, one step per call,
//!    so one large result can't lose the others (the 1 MiB command limit). A step whose record is
//!    refused is reported as failed on its card.
//!
//! Callbacks from the driver and the runners only move messages into a queue; the session is
//! touched only in `pump`. After every settlement the budget resources are refreshed from the
//! usage log, so the next quote counts what was spent.
//!
//! Every queued job is also followed as a [`JobView`] ([`RunHost::jobs`]) for the queue panel,
//! and can be cancelled on its own ([`RunHost::cancel`]); see [`crate::run_jobs`]. A text job's
//! answer streams into its view as it arrives (#504); what a cancelled or failed one streamed can
//! be kept on its card ([`RunHost::keep_partial`]).
//!
//! With a journal ([`RunHost::open_journal`], #508) the usage log and the handle of every paid
//! job the provider accepted are saved at the end of each pump that changed them. After a
//! restart the saved jobs are followed again ([`RunHost::resume`]), polled and never sent again;
//! each one's charge settles when it ends, and a finished one is recorded on its card when its
//! step was its alone. A finished job whose step isn't done yet keeps its handle in the journal
//! until its result is on disk beside the held ones (`held`), so a crash or a quit mid-batch
//! loses nothing already paid for. A job that failed here but not at the provider is kept too
//! (`unfinished`), and followed by the next run that asks for the same. A reservation left open with no handle (its submit may or may not have
//! reached the provider) is charged as unresolved. Quitting with a journal suspends what is
//! running rather than cancelling it ([`RunHost::shut_down`]).
//!
//! Not yet: media is read on the UI thread when a job is queued.
use crate::Session;
use crate::action_exec::LocalActions;
use crate::billing_cmds::{self, BILLING_SERVICE};
use crate::commands::{CanvasUse, Services};
use crate::jobs::{CompletionAccounting, JobBudget, ProviderRunner, Sent, Stage, WriteAhead};
use crate::ownership_cmds::{self, OWNERSHIP_SERVICE};
use crate::provider_routing::RegisteredProvider;
use crate::resolve_cmds::{self, RESOLUTION_SERVICE};
use crate::run_cmds::{AuthorizedRun, BudgetState, PreparedRun, UsageSnapshot};
use crate::run_job_cmds::Accepted;
use crate::run_jobs::{JobKey, JobState, JobView, MAX_RECENT, Reports, RunJobs};
use crate::run_journal::{JOURNAL_VERSION, Journal, JournalStore, MAX_PARKED_LAUNCHES, Submitted, on_disk};
use nodecraft_exec::cost::{Budgets, Charge, Spent, UsageLog};
use nodecraft_exec::driver::{CancelToken, Handle, JobRunner, Runtime, TaskFuture, aside, driver};
use nodecraft_exec::run::{CardsLeft, Progress, RunOptions, SourceRunner, StepResult, take_outputs};
use nodecraft_exec::scheduler::{CancelScope, Event, JobId, Outcome, RetryPolicy, Scheduler, Start};
use nodecraft_nodes::{GenerateOutput, JobSpec};
use nodecraft_providers::{Completed, JobHandle, RunUpdate, StagedSubmit};
use nodecraft_types::{CanvasId, Error, ErrorKind, GenerationId, NodeId, ProjectId};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

mod agent_chat;
mod assets;
mod bought_again;
mod charges;
mod doubtful;
mod estimates;
mod give_up;
mod held;
mod land;
mod left;
#[cfg(test)]
mod local_output_tests;
mod made;
mod news;
mod partial;
mod resume;
mod run_files;
pub use resume::RESUMED_RUN;
mod share;
mod unfinished;

pub use crate::held_cmds::{HELD_SERVICE, MAX_HELD};
pub use agent_chat::{AgentChat, ChatEnd, agent_chat_has_price};
pub use bought_again::LastRuns;
pub(crate) use bought_again::{Again, MayPayAgain};
pub use held::{HeldAction, HeldOutputs, HeldView};
pub use left::{VariationsLeft, made_as_it_is};
pub use news::{NewsKind, RunNews};

/// Why what a card inside a technique made is held although its technique has a result.
const UNFINISHED_ITEM: &str = "its technique didn't finish the item it was made for";
/// Why the result of a job cancelled as it finished is held.
const CANCELLED_HELD: &str = "cancelled while its finished result was being kept";

/// Added to the reason a result couldn't be kept, once it is held (#369). The caller of a headless
/// host takes the held results and keeps them.
fn held_note(headless: bool, paid: bool) -> &'static str {
    match (headless, paid) {
        (false, true) => "the paid result is held: keep it, put it on the canvas or discard it in the queue panel",
        (false, false) => "the result is held: keep it, put it on the canvas or discard it in the queue panel",
        (true, true) => "the paid result is kept apart from the card, under `held`",
        (true, false) => "the result is kept apart from the card, under `held`",
    }
}

/// Why a card isn't run while the last session's job for the same thing is still followed.
const ON_ITS_WAY: &str = "this card's job from the last session is still being followed, so nothing was sent. Its result arrives on its own; to buy another one now, cancel that job in the queue panel first";

/// How long after a failed journal save the next one is tried.
const SAVE_RETRY_MS: u64 = 5_000;
/// How often a pump with work in flight compares the usage log with the saved one, for changes
/// no job's end announced. Ends and new handles are saved at once.
const SAVE_CHECK_MS: u64 = 2_000;

/// The reason a cancelled step's job fails with; reported as [`RunNotice::Cancelled`].
const CANCELLED: &str = "cancelled";

/// Most runs the host holds at once, waiting or running; `run.start` beyond it is refused.
pub const MAX_RUNS: usize = 8;

/// Accepted runs not yet authorized, and how many are running. A waiting run is bound to the
/// document revision it was quoted at, so it must start on the next pump, before that pump records
/// anything: the bound counts running runs too, so nothing accepted ever waits behind one.
#[derive(Default)]
struct Inbox {
    waiting: VecDeque<AcceptedRun>,
    running: usize,
    /// The media files the runs in progress may still bring into the project.
    media: u64,
    /// A run is going or a restored job is followed.
    going: bool,
    /// The canvases runs are going on, and those jobs of an earlier session are followed for.
    canvases: BTreeMap<(ProjectId, CanvasId), CanvasUse>,
}

/// An accepted run, and the cards stopped since: they are stopped in it before it sends anything.
struct AcceptedRun {
    prepared: PreparedRun,
    stopped: BTreeSet<NodeId>,
}

/// The runs that haven't started, as everything that stops them reaches them. A stop is remembered
/// there and then with what an earlier run left of a card, because these runs may never start.
struct AcceptedRuns {
    inbox: Arc<Mutex<Inbox>>,
    journal: Arc<Mutex<Shared>>,
}

impl AcceptedRuns {
    /// Remembers that the cards (of a project's canvas) that `stopped` picks were stopped.
    fn remember(&self, stopped: impl Fn(ProjectId, CanvasId, NodeId) -> bool) {
        let mut journal = lock(&self.journal);
        let any = journal.stop_kept(|job| stopped(job.entry.project, job.entry.canvas, job.entry.node));
        journal.changed |= any;
    }
}

impl Accepted for AcceptedRuns {
    fn stop_card(&self, canvas: CanvasId, node: NodeId) -> usize {
        let projects: Vec<ProjectId> = {
            let mut inbox = lock(&self.inbox);
            let runs = inbox.waiting.iter_mut().filter(|run| run.prepared.canvas_id() == canvas && run.prepared.runs(node));
            runs.map(|run| {
                run.stopped.insert(node);
                run.prepared.project()
            })
            .collect()
        };
        self.remember(|project, on, card| (on, card) == (canvas, node) && projects.contains(&project));
        projects.len()
    }

    fn drop_all(&self) -> usize {
        let runs = std::mem::take(&mut lock(&self.inbox).waiting);
        self.remember(|project, canvas, card| {
            runs.iter().any(|run| (run.prepared.project(), run.prepared.canvas_id()) == (project, canvas) && run.prepared.runs(card))
        });
        runs.len()
    }
}

/// What is said about `count` accepted runs that were cancelled before they started.
fn dropped(count: usize) -> impl Iterator<Item = RunNotice> {
    std::iter::repeat_n(RunNotice::Refused { reason: "cancelled before it started".into() }, count)
}

/// Applies a person's decision to the usage log: tried on a copy and saved in the journal
/// first, then applied to the live log in place, never replaced, since running jobs hold
/// reservations tied to its identity. A failed save leaves both as they were. `guard` refuses
/// the decision under the journal lock, before anything is tried. The kept jobs whose charge it
/// `decides` are let go of with it: their cards may buy a new one.
fn keep_decision(
    shared: &Mutex<Shared>,
    log: &Mutex<UsageLog>,
    at_ms: u64,
    guard: impl FnOnce(&Shared) -> Result<(), Error>,
    decides: impl Fn(&Submitted) -> bool,
    apply: impl Fn(&mut UsageLog, u64) -> Result<serde_json::Value, Error>,
) -> Result<serde_json::Value, Error> {
    // The write-ahead's order: the journal, then the log.
    let mut shared = lock(shared);
    guard(&shared)?;
    let mut live = lock(log);
    let mut next = live.clone();
    apply(&mut next, at_ms)?;
    if let Some(store) = shared.store() {
        let submitted = shared.saved().into_iter().filter(|entry| !decides(entry)).collect();
        let journal = Journal { version: JOURNAL_VERSION, usage: next, submitted };
        store
            .save(&journal)
            .map_err(|error| Error::new(error.kind, format!("the decision wasn't kept, because the usage log couldn't be saved: {}", error.message)))?;
    }
    let kept = apply(&mut live, at_ms)
        .map_err(|error| Error::new(ErrorKind::Internal, format!("the saved decision couldn't be applied to the live usage log: {}", error.message)))?;
    shared.submitted.retain(|entry| !decides(entry));
    shared.unfinished.retain(|job| !decides(&job.entry));
    shared.reconciled = true;
    Ok(kept)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a run did, for the host to show on cards and in the status line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunNotice {
    /// A run was authorized and its first jobs queued.
    Started { canvas: CanvasId, nodes: Vec<NodeId> },
    /// A step's result was recorded on its card.
    Recorded { canvas: CanvasId, node: NodeId },
    /// A step's result is missing something the provider made (files too large to fetch), and
    /// where that still is. The rest is recorded.
    Partial { canvas: CanvasId, node: NodeId, reason: String },
    /// A step produced nothing, and why. `unsent`: its run made no job for its card, so it sent
    /// nothing, and the card's listed jobs are from before it.
    Failed { canvas: CanvasId, node: NodeId, reason: String, unsent: bool },
    /// A step was cancelled before it produced anything.
    Cancelled { canvas: CanvasId, node: NodeId },
    /// A card was never sent, because it, or a card it waits on, was stopped.
    Stopped { canvas: CanvasId, node: NodeId },
    /// A run could not start (authorization or queueing refused it); nothing was sent.
    Refused { reason: String },
    /// A paid result was kept but its charge couldn't be written to the usage log, so budgets
    /// under-count it. The rest of its run was stopped.
    Unaccounted { canvas: CanvasId, node: NodeId, reason: String },
    /// The provider stopped, or the connection was lost, before the end of a paid result, and why.
    /// What arrived is on the card, recorded because this host can't hold it
    /// ([`RunHost::with_cut_short_recorded`]).
    CutShort { canvas: CanvasId, node: NodeId, reason: String },
    /// A held result (#369) was put on its canvas as source nodes.
    Placed { canvas: CanvasId, node: NodeId },
    /// Every step of a run has finished or failed.
    Finished { canvas: CanvasId },
    /// The run journal couldn't be read or saved, so what is running may not be followed again
    /// after a restart. Raised once until a save succeeds again.
    Unsaved { reason: String },
    /// Providers answered the `run.estimate` that returned `request` (#663): `quoted` jobs have a
    /// price, `unquoted` ones stay priced only while they run. Quote the run again to see it.
    Estimated { request: u64, canvas: CanvasId, quoted: usize, unquoted: usize },
    /// The `run.estimate` that returned `request` couldn't ask anything, and why.
    NotEstimated { request: u64, reason: String },
}

/// What the driver and the runner report, waiting for `pump`. Bounded by the run's jobs, which
/// admission bounds.
#[derive(Default)]
struct Mailbox {
    events: VecDeque<Event>,
    deliveries: BTreeMap<JobId, assets::Delivery>,
    /// Jobs the scheduler refused to queue; they never start.
    rejected: Vec<(JobId, String)>,
    /// The provider's latest progress report for each job.
    reports: Reports,
    /// Handles the provider issued: (job, scheduler key, generation, handle).
    submitted: Vec<(JobId, String, u32, JobHandle)>,
    /// The driver returned: every job is finished and the handle is gone.
    ended: bool,
}

impl assets::Deliveries for Mailbox {
    fn deliveries(&mut self) -> &mut BTreeMap<JobId, assets::Delivery> {
        &mut self.deliveries
    }
}

/// Runs a job on the provider runner or the source runner, whichever it was registered with.
struct Either {
    provider: Arc<ProviderRunner>,
    mailbox: Arc<Mutex<Mailbox>>,
    preparation: assets::Worker,
    sources: SourceRunner,
    local: Mutex<BTreeSet<JobId>>,
    /// Jobs that got a held result ([`held::Held::lend`]).
    paid_before: Mutex<BTreeSet<JobId>>,
    actions: Arc<LocalActions>,
    assets: Arc<nodecraft_format::AssetStore>,
    seals: Arc<assets::LocalSeals>,
}
impl JobRunner for Either {
    fn run(&self, start: Start, cancel: CancelToken) -> TaskFuture<Outcome> {
        if lock(&self.paid_before).contains(&start.job) {
            // Its result was delivered when it was queued.
            let prepared = assets::prepare_delivery(Arc::clone(&self.mailbox), start.job, self.preparation.clone());
            return Box::pin(async move {
                prepared.await;
                Outcome::Done
            });
        }
        if !lock(&self.local).contains(&start.job) {
            let (job, mailbox, preparation) = (start.job, Arc::clone(&self.mailbox), self.preparation.clone());
            let run = self.provider.run(start, cancel);
            return Box::pin(async move {
                let outcome = run.await;
                assets::prepare_delivery(mailbox, job, preparation).await;
                outcome
            });
        }
        let job = self.sources.run(start, cancel);
        let (actions, assets, seals) = (Arc::clone(&self.actions), Arc::clone(&self.assets), Arc::clone(&self.seals));
        Box::pin(async move {
            let outcome = job.await;
            // Before the pump learns of it, so that adopting the media is all that is left to do.
            if matches!(outcome, Outcome::Done) && seals.has_work(&actions, &assets) {
                aside(move || seals.seal(&actions, &assets)).await;
            }
            outcome
        })
    }
}

/// See [`RunHost::left_for`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeftFor {
    pub jobs: usize,
    pub held: usize,
}

struct Active {
    /// The run's number in start order, for [`JobKey`]s.
    seq: u64,
    project: ProjectId,
    canvas: CanvasId,
    run: AuthorizedRun,
    runner: Arc<Either>,
    actions: Arc<LocalActions>,
    /// The granted plugins' actions the run started with (#173).
    plugins: Option<Arc<crate::plugin_runtime::PluginSnapshot>>,
    mailbox: Arc<Mutex<Mailbox>>,
    asset_source: Arc<nodecraft_format::AssetStore>,
    files: run_files::RunFiles,
    preparation: assets::Scope,
    handle: Option<Handle>,
    /// Model jobs, which settle when they end without a result.
    provider_jobs: BTreeSet<JobId>,
    /// Jobs queued and not yet ended, and the node each works for.
    live: BTreeMap<JobId, NodeId>,
    /// Cancelled: nothing more is sent, and what the run unlocks fails instead.
    cancelled: bool,
    /// What stops since the last pump did to the run, reported by the next one.
    stops: Vec<Progress>,
    /// The cards that come right after each card, and the cards still to do as of the last pump.
    order: Arc<BTreeMap<NodeId, BTreeSet<NodeId>>>,
    left: CardsLeft,
    /// The run changed since `left` was read.
    changed: bool,
    /// Cards a job was queued for, and cards shown as never sent.
    queued: BTreeSet<NodeId>,
    skipped: BTreeSet<NodeId>,
    /// The results it put on each card whose outcome it told since that was last read; none for one
    /// that ended without any.
    made: BTreeMap<NodeId, Vec<GenerationId>>,
    /// What the queue panel shows of its jobs.
    jobs: RunJobs,
    /// What each queued model job is saved as once the provider accepts it, less its handle;
    /// shared with the runner's stage hook, which saves it with its staged request (#664).
    templates: Arc<Mutex<BTreeMap<JobId, Submitted>>>,
    /// The host's journal, where this run's staged requests are kept until they get a handle.
    shared: Arc<Mutex<Shared>>,
    /// Model jobs the provider accepted and that haven't ended, as saved.
    journal: BTreeMap<JobId, Submitted>,
    /// The paid result of each model job converted and not yet used, until its step is recorded
    /// or ends: held if recording it is refused or its step can't use it (#369, #611).
    awaiting: BTreeMap<JobId, Awaiting>,
    /// `journal` changed since the last save.
    journal_changed: bool,
    /// The host's [`RunHost::headless`].
    headless: bool,
    /// The run's id, in hexadecimal, for the records of its unfinished steps' results.
    id: String,
    /// Journal entries of jobs that finished before their step did, for [`RunHost::finished`].
    finished: Vec<(JobId, Submitted)>,
    /// Jobs sent as one an earlier run left unfinished, with what that left.
    recalled: BTreeMap<JobId, unfinished::Unfinished>,
    /// See [`RunHost::with_cut_short_recorded`].
    record_cut_short: bool,
    /// The cut-short results used since the last pump, to tell about.
    cut_short: Vec<RunNotice>,
    /// The media files its unfinished jobs bring into the project at least.
    media: u64,
    /// What it came to so far, for [`RunHost::news`].
    story: news::Story,
}

/// A model job's paid result waiting for its step.
struct Awaiting {
    step: NodeId,
    /// `None` for one an earlier run paid for: it stays held until this one is recorded.
    result: Option<held::HeldResult>,
    /// Whether it cost something.
    paid: bool,
}

/// See the module docs.
pub struct RunHost {
    inbox: Arc<Mutex<Inbox>>,
    /// A bounded snapshot for commands that change a card's output contract (#947).
    mapping_running: Arc<Mutex<BTreeSet<(CanvasId, NodeId)>>>,
    runs: Vec<Active>,
    runtime: Arc<dyn Runtime>,
    budget: JobBudget,
    limits: nodecraft_providers::RunLimits,
    retry: RetryPolicy,
    /// The last numbers counting seeds sent, shared by every run.
    seed_counts: nodecraft_exec::run::SeedCounts,
    /// Bounds on what each run copies and keeps (#254): the defaults unless the host sets others.
    run_limits: nodecraft_exec::run::RunLimits,
    /// See [`Self::with_cut_short_recorded`].
    record_cut_short: bool,
    /// Notices raised outside `pump`, delivered by the next one.
    held: Vec<RunNotice>,
    /// The next run's number.
    next_run: u64,
    /// Jobs that ended, oldest first, at most [`MAX_RECENT`].
    recent: VecDeque<JobView>,
    /// A charge of a job in `recent` isn't settled yet or wasn't looked up, and how many decisions about charges the
    /// log held when they were last looked up.
    charges_open: bool,
    decisions: (usize, u64),
    /// Cards with a job that was or may have been charged with no result kept
    /// ([`JobView::may_have_been_charged`]), until the card runs again (#163). Kept apart from
    /// `recent`, which forgets old views, so "retry failed" never loses track of one.
    charged: doubtful::Doubtful,
    /// See [`Self::made`].
    made: made::Made,
    /// Where the journal is saved, shared with the runners' write-ahead.
    journal: Arc<Mutex<Shared>>,
    /// Restored jobs waiting for their provider, or for their project to be open.
    parked: Vec<Submitted>,
    /// How many requests of the agent's own were written down.
    agent_chats: u64,
    /// Those that can't be followed any more, and why, until the next pump tells it.
    given_up: Vec<give_up::GivenUp>,
    /// Finished jobs of steps that aren't done, whose results aren't on disk (yet): still
    /// journaled, so a restart asks the provider for them again.
    finished: BTreeMap<held::SpareKey, Submitted>,
    /// Restored jobs being followed.
    resumes: resume::Resumes,
    /// The usage log as last saved.
    saved_log: Option<UsageLog>,
    /// The saved journal is out of date.
    journal_changed: bool,
    /// When the last save failed, and whether that was reported.
    save_failed: Option<(u64, bool)>,
    /// When the usage log was last compared with the saved one.
    checked_at: u64,
    /// Jobs running on providers and servers with their own cap, over every run.
    lanes: nodecraft_exec::lanes::SharedLanes,
    /// How long each model's runs took.
    times: crate::run_times::RunTimes,
    /// Paid results that couldn't be kept, waiting for a decision (#369).
    results: Arc<Mutex<held::Held>>,
    /// Nobody can act on what is held: see [`Self::headless`].
    headless: bool,
    /// The jobs `run.jobs` lists and the cancels `run.cancel` asked for (#167).
    job_board: Arc<Mutex<crate::run_job_cmds::Board>>,
    held_preparation: assets::Actions,
    #[cfg(test)]
    preparation_hook: Option<assets::Hook>,
    /// How long a step waits for busy storage (#1256), instead of the usual half minute.
    #[cfg(test)]
    storage_wait: Option<std::time::Duration>,
    /// ffmpeg and ffprobe for timeline renders (#109), from the settings.
    video_tools: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// `run.estimate` requests (#663).
    estimates: estimates::Estimates,
    /// See [`Self::news`].
    news: Vec<RunNews>,
    /// What the restored jobs being followed came to so far.
    followed: news::Story,
    /// What cards with variations were run for.
    makings: left::Makings,
    /// What the computer's other NodeCraft programs spend (#1239).
    shared: Option<Arc<dyn crate::spending::SharedSpending>>,
    shown: Mutex<share::Shown>,
}

/// The journal's store and the submitted jobs as last saved, for the write-ahead: a runner saves
/// the usage log with its new estimate before sending a paid job, keeping the jobs already saved.
#[derive(Default)]
struct Shared {
    /// `None` saves nothing.
    store: Option<Box<dyn JournalStore>>,
    submitted: Vec<Submitted>,
    /// Model jobs whose request was staged and may have been sent, with no handle back yet, by
    /// run and job (#664). Saved with `submitted`, and saved at once each time one is staged.
    staging: BTreeMap<(u64, JobId), Submitted>,
    /// Jobs that failed here, or couldn't be followed, though their provider may have more to say
    /// about them: for a later run, and the next launch.
    unfinished: Vec<unfinished::Unfinished>,
    /// The host is shutting down: nothing new is sent.
    closing: bool,
    /// What is kept changed outside a pump: the next one saves it.
    changed: bool,
    /// An ownership decision changed the usage log since the budget resources were refreshed.
    reconciled: bool,
    /// What may still settle a charge, as of the last pump (#298).
    following: Following,
    /// The requests other programs sent that may have been charged, or whose charge a person decided: see
    /// [`unfinished::leave_decided`]. `elsewhere_unread`: their logs couldn't be read.
    left_elsewhere: BTreeSet<bought_again::Named>,
    elsewhere_unread: bool,
}

/// What may still settle a charge on its own, so a person's decision for an unresolved charge
/// (#298) is refused meanwhile: a run going, a restored job being followed, and the jobs parked
/// until they can be, by `(adapter, instance, sent key)`. A job kept in case its card runs again
/// (`unfinished`) settles nothing until then, and may never: deciding its charge lets go of it.
#[derive(Default)]
struct Following {
    busy: bool,
    keys: BTreeSet<(String, Option<nodecraft_types::ProviderInstanceId>, String)>,
    /// What the restored jobs asked for: a run asking for the same waits for them.
    asked: Vec<unfinished::Asked>,
}

impl Shared {
    fn store(&self) -> Option<&dyn JournalStore> {
        on_disk(self.store.as_deref())
    }

    /// Refuses a decision for `(provider, instance, key)` while anything might still settle it.
    fn unfollowed(&self, provider: &str, instance: Option<nodecraft_types::ProviderInstanceId>, key: &str) -> Result<(), Error> {
        if self.following.busy {
            return Err(Error::new(ErrorKind::Busy, "runs are in progress and may still settle this charge; decide it once they have finished"));
        }
        let follows = |s: &Submitted| s.target.adapter() == provider && s.target.instance() == instance && s.sent_key() == key;
        let named = (provider.to_owned(), instance, key.to_owned());
        if self.following.keys.contains(&named) || self.follows(follows) {
            return Err(Error::new(ErrorKind::Conflict, "a saved run still follows this charge; it settles when the run resumes"));
        }
        Ok(())
    }
}

impl Shared {
    /// Whether a saved job that `names` names is followed, or will be without its card running
    /// again.
    fn follows(&self, names: impl Fn(&Submitted) -> bool) -> bool {
        let kept = |entry: &Submitted| self.unfinished.iter().any(|job| job.entry.target == entry.target && job.entry.sent_key() == entry.sent_key());
        self.submitted.iter().any(|entry| names(entry) && !kept(entry)) || self.staging.values().any(names)
    }
    /// What a save made now writes: the jobs as last saved, and every staged one.
    fn saved(&self) -> Vec<Submitted> {
        self.submitted.iter().chain(self.staging.values()).cloned().collect()
    }
}

/// Mapping edits cannot change the ports of an accepted/running job. Unrelated active cards
/// remain editable; only the brief not-yet-started inbox window guards its entire canvas.
pub(crate) struct MappingEditGuard {
    inbox: Arc<Mutex<Inbox>>,
    running: Arc<Mutex<BTreeSet<(CanvasId, NodeId)>>>,
}
impl MappingEditGuard {
    pub(crate) fn busy(&self, canvas: CanvasId, node: NodeId) -> bool {
        let waiting = self.inbox.lock().map_or(true, |inbox| inbox.waiting.iter().any(|r| r.prepared.canvas_id() == canvas));
        let running = self.running.lock().map_or(true, |running| running.contains(&(canvas, node)));
        waiting || running
    }
}

impl RunHost {
    /// A host running jobs on `runtime`, charging paid jobs to `budget`.
    pub fn new(runtime: Arc<dyn Runtime>, budget: JobBudget) -> Self {
        let results = held::new(Arc::clone(&runtime));
        Self {
            inbox: Arc::default(),
            mapping_running: Arc::default(),
            runs: Vec::new(),
            runtime,
            budget,
            // Text answers stream into their cards as they generate (#504). A paid job the provider
            // has is followed through an outage: giving up on it wouldn't stop its charge.
            limits: nodecraft_providers::RunLimits { stream_text: true, outlast_outages: true, ..Default::default() },
            retry: RetryPolicy::default(),
            seed_counts: Default::default(),
            run_limits: nodecraft_exec::run::RunLimits::default(),
            record_cut_short: false,
            held: Vec::new(),
            next_run: 1,
            recent: VecDeque::new(),
            charged: doubtful::Doubtful::default(),
            made: made::Made::default(),
            journal: Arc::default(),
            parked: Vec::new(),
            agent_chats: 0,
            given_up: Vec::new(),
            finished: BTreeMap::new(),
            resumes: resume::Resumes::default(),
            saved_log: None,
            journal_changed: false,
            save_failed: None,
            checked_at: 0,
            charges_open: false,
            decisions: (0, 0),
            lanes: nodecraft_exec::lanes::SharedLanes::default(),
            times: Default::default(),
            results,
            headless: false,
            job_board: Arc::default(),
            held_preparation: assets::Actions::default(),
            #[cfg(test)]
            preparation_hook: None,
            #[cfg(test)]
            storage_wait: None,
            video_tools: None,
            estimates: estimates::Estimates::default(),
            news: Vec::new(),
            followed: news::Story::followed(resume::RESUMED_RUN),
            makings: left::Makings::default(),
            shared: None,
            shown: Mutex::default(),
        }
    }

    /// The ffmpeg and ffprobe later runs render timelines with (`[media]` in the settings,
    /// through `MediaSettings::tools`); `None` makes timeline renders fail with a message
    /// saying so. Runs already going keep the tools they started with.
    pub fn set_video_tools(&mut self, tools: Option<(&std::path::Path, &std::path::Path)>) {
        self.video_tools = tools.map(|(ffmpeg, ffprobe)| (ffmpeg.to_path_buf(), ffprobe.to_path_buf()));
    }

    /// Keeps the usage log and submitted jobs in `store` (see the module docs), restoring what it
    /// holds: its usage log replaces the budget's, an estimate left open without a saved handle
    /// is charged as unresolved, and its submitted jobs wait for [`Self::resume`]. Call once,
    /// before [`Self::install`] and the first run. A journal that can't be read is moved aside
    /// and the error returned; the host then starts a new one in `store`.
    pub fn open_journal(&mut self, store: Box<dyn JournalStore>) -> Result<(), Error> {
        self.times = store.load_times();
        let loaded = store.load();
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                let aside = store.set_aside();
                self.journal_changed = true;
                return Err(match aside {
                    Ok(()) => {
                        lock(&self.journal).store = Some(store);
                        error
                    }
                    // Saving would replace it; keep it, and save nothing this session.
                    Err(aside) => Error::new(error.kind, format!("{}; {}", error.message, aside.message)),
                });
            }
        };
        lock(&self.journal).store = Some(store);
        let Some(journal) = loaded else { return Ok(()) };
        let mut log = journal.usage;
        let handled: BTreeSet<(String, Option<nodecraft_types::ProviderInstanceId>, String)> =
            journal.submitted.iter().map(|entry| (entry.target.adapter().to_owned(), entry.target.instance(), entry.sent_key())).collect();
        let orphans: Vec<_> = log
            .entries()
            .chain(log.pending())
            .filter(|entry| entry.status == Charge::Estimate)
            .filter(|entry| !handled.contains(&(entry.provider.clone(), entry.instance, entry.idempotency_key.clone())))
            .map(|entry| (entry.provider.clone(), entry.instance, entry.idempotency_key.clone(), entry.cost))
            .collect();
        for (provider, instance, key, cost) in orphans {
            let settled =
                nodecraft_types::ProviderTarget::new(&provider, instance).and_then(|target| log.settle_target(&target, &key, cost, Charge::Unresolved));
            // An entry that can't be settled stays an open estimate, which caps still count.
            let _ = settled;
        }
        *lock(&self.budget.log) = log;
        let mut given_up = Vec::new();
        let mut elsewhere = Vec::new();
        for mut entry in journal.submitted {
            self.makings.restored((entry.project, entry.canvas), &entry.key, entry.recipe.as_ref());
            if entry.elsewhere && entry.is_lost() {
                elsewhere.push(entry);
                continue;
            }
            entry.launches = entry.launches.saturating_add(1);
            if entry.launches <= MAX_PARKED_LAUNCHES {
                if entry.project == crate::session::project_identity::LEGACY {
                    self.held.push(RunNotice::Failed {
                        canvas: entry.canvas,
                        node: entry.node,
                        reason: "this saved job uses the legacy starter identity shared by older projects; it will not be reassigned to a migrated project. It remains parked in the run journal, with its charge under the legacy identity".into(),
                        unsent: false,
                    });
                }
                self.parked.push(entry);
                continue;
            }
            // Its project hasn't been open for many launches: stop holding its estimate open.
            given_up.push(entry);
        }
        // What the journal follows until the next save: a decision kept before then saves these
        // runs again rather than dropping them.
        lock(&self.journal).submitted = self.parked.iter().chain(&elsewhere).cloned().collect();
        for entry in given_up {
            self.give_up(
                entry,
                &format!("NodeCraft gave up after {MAX_PARKED_LAUNCHES} launches, because its project wasn't opened again or its provider couldn't be reached"),
            );
        }
        for entry in elsewhere {
            self.give_up_unasked(entry, give_up::ANOTHER_KEY);
        }
        self.journal_changed = true;
        self.publish_following();
        Ok(())
    }

    /// Keeps held results (#369) in `store` across restarts (#614), holding again every result
    /// it saved. A record that can't be read is set aside and reported; the store is used anyway.
    /// An error that leaves the store unused says so. Call before any run starts.
    pub fn open_held(&mut self, store: Box<dyn crate::held_store::HeldStore>) -> Result<(), Error> {
        lock(&self.results).open(store)
    }

    /// The adapters restored jobs of `project` are waiting for (see [`Self::resume`]).
    pub fn waiting_adapters(&self, project: ProjectId) -> BTreeSet<String> {
        self.parked.iter().filter(|entry| entry.project == project).map(|entry| entry.target.adapter().to_owned()).collect()
    }

    /// The endpoints (adapter and instance, such as one ComfyUI server, #864) restored jobs of
    /// `project` wait for.
    pub fn waiting_targets(&self, project: ProjectId) -> BTreeSet<nodecraft_types::ProviderTarget> {
        self.parked.iter().filter(|entry| entry.project == project).map(|entry| entry.target.clone()).collect()
    }

    /// Follows the restored jobs of the open project that ran on `binding`'s endpoint. A job that
    /// can't be followed is reported, as possibly charged if it costs something, and its charge settled
    /// as unresolved.
    pub fn resume(&mut self, session: &Session, binding: &RegisteredProvider) {
        #[cfg(test)]
        self.resumes.preparation_hook(self.preparation_hook.clone());
        self.leave_elsewhere(binding.target(), give_up::KeyNow::Holds(binding.keys().mark()));
        let project = session.document().id();
        let (ready, waiting): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.parked).into_iter().partition(|entry| entry.project == project && entry.target == *binding.target());
        self.parked = waiting;
        let source = Arc::new(session.assets().clone());
        for entry in ready {
            // Stopped before it is known to have been sent: sending it now would be a new job.
            // Nor is anything left to send of one whose reply was lost: only its key, for its card's next run.
            if entry.is_lost() && (entry.stopped || entry.staged.is_none()) {
                self.give_up_unasked(entry, "");
                continue;
            }
            let up_to = bounded(session, entry.target.adapter(), &entry.model);
            if let Err(refused) = self.resumes.start(entry, binding, &self.runtime, &self.budget, self.limits, Arc::clone(&source), up_to) {
                let (entry, reason) = *refused;
                self.give_up(entry, &reason);
            }
        }
        self.publish_following();
    }

    /// `target` has no key any more, or not yet again: no launch waits for a request to it whose reply was
    /// lost. Its card's next run looks which key there is then.
    pub fn without_key(&mut self, target: &nodecraft_types::ProviderTarget) {
        self.leave_elsewhere(target, give_up::KeyNow::Removed);
        self.publish_following();
    }

    /// The endpoints that requests whose reply was lost wait for, in whichever project.
    pub fn waiting_for_replies(&self) -> BTreeSet<nodecraft_types::ProviderTarget> {
        self.parked.iter().filter(|entry| entry.is_lost()).map(|entry| entry.target.clone()).collect()
    }

    /// Ends a restored job that nobody asks for by itself: one that was stopped before the provider was
    /// known to have it, or that wasn't sent with the key in use now, `why` telling so. It may have been sent before the
    /// restart, so its charge stays unresolved, and it is kept until a person decides that charge, whether
    /// or not its price is known: running its card again asks for it under its old key instead of buying
    /// another, or says that it buys another. It is shown once. It was looked at and kept on purpose, so the
    /// launches it has waited start over.
    fn give_up_unasked(&mut self, mut entry: Submitted, why: &str) {
        entry.launches = 0;
        self.journal_changed = true;
        leave_open(&self.budget, &entry);
        if !entry.ended && entry.elsewhere && !entry.stopped {
            self.give_up(entry.clone(), why);
        } else if !entry.ended {
            self.given_up.push(give_up::GivenUp { entry: entry.clone(), why: give_up::Why::Stopped });
        }
        let decided = lock(&self.budget.log).is_decided(&entry.target, &entry.sent_key());
        if entry.priced && !decided {
            lock(&self.journal).keep_unfinished(unfinished::Unfinished::restored(entry));
        }
    }

    /// Gives up on the restored jobs of `project` that ran on `adapter`, which can't be followed
    /// any more (its plugin's grant is gone, #174): each is reported with `reason`, and as possibly
    /// charged if it costs something, and its charge settled as unresolved, since it may have been billed.
    pub fn abandon(&mut self, project: ProjectId, adapter: &str, reason: &str) {
        let (gone, waiting): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.parked).into_iter().partition(|entry| entry.project == project && entry.target.adapter() == adapter);
        self.parked = waiting;
        for entry in gone {
            self.give_up(entry, reason);
        }
        self.publish_following();
    }

    /// Gives up the restored jobs of plugin provider `adapter` in `project` that weren't sent
    /// under `current`, the grant its provider is published under now (#174): a job sent under an
    /// older grant, version or epoch, or saved without its grant, isn't followed under this one.
    /// Each is reported as possibly charged and settled as unresolved, as [`Self::abandon`] does.
    pub fn abandon_other_grants(&mut self, project: ProjectId, adapter: &str, current: &crate::run_journal::PluginGrant) {
        let (gone, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.parked)
            .into_iter()
            .partition(|entry| entry.project == project && entry.target.adapter() == adapter && entry.plugin.as_ref() != Some(current));
        self.parked = waiting;
        for entry in gone {
            let why = match entry.plugin {
                Some(_) => "its plugin was updated or granted again since it was sent",
                None => "it was saved without the grant its plugin ran under, so it isn't followed under today's",
            };
            self.give_up(entry, why);
        }
        self.publish_following();
    }

    /// Has the results of the open project that a stop left waiting for the rest of their step put on
    /// their cards at the next pump (#1239): a batch's items in a partial result, so that running the
    /// card again makes only what is missing. One that can't be, because its card changed or is gone,
    /// stays held. Call once it is settled which document is open.
    pub fn put_back(&self, session: &Session) {
        lock(&self.results).put_back(session.document().id());
    }

    /// What going on with `node` on `canvas` has to make of its variations (#81), now that its last run
    /// ended without some of them (#1239): judged by the results on the canvas, so it is right after a
    /// run that made nothing, an undo or an edit too.
    pub fn variations_left(&self, session: &Session, canvas: CanvasId, node: NodeId) -> VariationsLeft {
        self.makings.left(session, canvas, node)
    }

    /// Whether restored jobs are waiting for [`Self::resume`].
    pub fn has_waiting(&self) -> bool {
        !self.parked.is_empty()
    }

    /// Lets go of the host when the app quits. With a journal, what is running is saved and
    /// left running at the provider, to be followed next launch; without one, it is cancelled.
    /// Jobs not yet sent are refused from here on, so none can be sent after the last save.
    pub fn shut_down(&mut self) {
        self.held_preparation.cancel_all();
        self.resumes.cancel_preparation();
        for run in &self.runs {
            run.preparation.cancel_all();
            run.actions.cancel_captures();
        }
        let journaled = {
            let mut shared = lock(&self.journal);
            shared.closing = true;
            shared.store().is_some()
        };
        if journaled {
            for run in &mut self.runs {
                note_submitted(run);
                spare_delivered(run, &self.results);
            }
            held::flush(&self.results);
            held::save_rest(&self.results, true);
            let results = lock(&self.results);
            self.finished.retain(|key, _| results.needs_handle(*key));
            // Finished jobs not absorbed yet: what is on disk needs no handle either.
            for run in &mut self.runs {
                let seq = run.seq;
                run.journal.retain(|job, _| !results.has_spare((seq, *job)) || results.needs_handle((seq, *job)));
            }
            drop(results);
            self.save(true);
        } else {
            self.cancel_all();
            held::flush(&self.results);
            held::save_rest(&self.results, true);
        }
        self.share_last();
    }

    /// Saves the journal if it changed (or `force`), no more often than [`SAVE_RETRY_MS`] after a
    /// failure. Returns a notice the first time a save fails.
    fn save(&mut self, force: bool) -> Option<RunNotice> {
        let mut shared = lock(&self.journal);
        let store = shared.store()?;
        let now = self.runtime.now_ms();
        if !force
            && let Some((at, _)) = self.save_failed
            && now.saturating_sub(at) < SAVE_RETRY_MS
        {
            return None;
        }
        let usage = lock(&self.budget.log).clone();
        if !force && !self.journal_changed && self.saved_log.as_ref() == Some(&usage) {
            return None;
        }
        let submitted: Vec<Submitted> = self
            .parked
            .iter()
            .chain(shared.unfinished.iter().filter(|job| job.saved).map(|job| &job.entry))
            .chain(self.finished.values())
            .chain(self.resumes.live.values().map(|(entry, _)| entry))
            .chain(self.runs.iter().flat_map(|active| active.journal.values()))
            .cloned()
            .collect();
        let handled = submitted.len();
        // A staged job that got its handle is saved by its handle, and its staged copy dropped
        // only once that is on disk: a save in between still has it staged.
        let followed: Vec<(u64, JobId)> = self.runs.iter().flat_map(|active| active.journal.keys().map(|job| (active.seq, *job))).collect();
        let staged = shared.staging.iter().filter(|(at, _)| !followed.contains(at)).map(|(_, entry)| entry.clone());
        let submitted = submitted.into_iter().chain(staged).collect();
        let journal = Journal { version: JOURNAL_VERSION, usage, submitted };
        match store.save(&journal) {
            Ok(()) => {
                let mut submitted = journal.submitted;
                submitted.truncate(handled);
                shared.submitted = submitted;
                for at in &followed {
                    shared.staging.remove(at);
                }
                self.saved_log = Some(journal.usage);
                self.journal_changed = false;
                self.save_failed = None;
                None
            }
            Err(error) => {
                let reported = self.save_failed.is_some_and(|(_, reported)| reported);
                self.save_failed = Some((now, true));
                (!reported).then_some(RunNotice::Unsaved { reason: error.message })
            }
        }
    }

    /// The runners' write-ahead: saves the usage log, with the jobs as last saved, before a paid
    /// job is sent; refuses to send any job once the host is shutting down, or a paid one while
    /// [`MAX_HELD`] results are held (#369), so a held result is never dropped for room. A free job
    /// is refused only while that many free results are (#1239).
    fn write_ahead(&self) -> Arc<WriteAhead> {
        let shared = Arc::clone(&self.journal);
        let log = Arc::clone(&self.budget.log);
        let results = Arc::clone(&self.results);
        let headless = self.headless;
        Arc::new(move |priced| {
            if lock(&results).is_full(priced) {
                if headless {
                    return Err(format!("it wasn't sent: {MAX_HELD} results of this run already couldn't go on their cards"));
                }
                return Err(format!("it wasn't sent: {MAX_HELD} results are waiting in the queue panel; keep, place or discard them first"));
            }
            let shared = lock(&shared);
            if shared.closing {
                return Err("NodeCraft was quitting, so it wasn't sent".into());
            }
            if !priced {
                return Ok(());
            }
            let Some(store) = shared.store() else { return Ok(()) };
            let journal = Journal { version: JOURNAL_VERSION, usage: lock(&log).clone(), submitted: shared.saved() };
            store.save(&journal).map_err(|error| format!("it wasn't sent, because its charge couldn't be saved: {}", error.message))
        })
    }

    /// Run `seq`'s stage hook (#664): saves a model job with the request its adapter staged,
    /// before the request is sent, so a restart sends the same bytes again under its key.
    fn stage(&self, seq: u64, templates: &Arc<Mutex<BTreeMap<JobId, Submitted>>>) -> Arc<Stage> {
        let shared = Arc::clone(&self.journal);
        let log = Arc::clone(&self.budget.log);
        let templates = Arc::clone(templates);
        Arc::new(move |job, sent: Sent<'_>, staged: &StagedSubmit| {
            let mut shared = lock(&shared);
            if shared.closing {
                return Err("NodeCraft was quitting, so it wasn't sent".into());
            }
            // Read under the journal's lock: a stop marks the template first and then what is
            // staged, so it can't miss this copy.
            let Some(template) = lock(&templates).get(&job).cloned() else {
                return Err("it wasn't sent, because NodeCraft couldn't save it first".into());
            };
            let entry = Submitted { key: sent.base.to_owned(), generation: sent.generation, sent_with: sent.with, staged: Some(staged.clone()), ..template };
            shared.staging.insert((seq, job), entry);
            let Some(store) = shared.store() else { return Ok(()) };
            let journal = Journal { version: JOURNAL_VERSION, usage: lock(&log).clone(), submitted: shared.saved() };
            if let Err(error) = store.save(&journal) {
                shared.staging.remove(&(seq, job));
                return Err(format!("it wasn't sent, because it couldn't be saved first: {}", error.message));
            }
            Ok(())
        })
    }

    /// Retries jobs with `retry` instead of the scheduler's default.
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Runs with `limits` instead of the defaults, for instance a smaller
    /// [`RunLimits::held_bytes`](nodecraft_exec::run::RunLimits::held_bytes). Admission still
    /// caps each limit at its own maximum.
    pub fn with_run_limits(mut self, limits: nodecraft_exec::run::RunLimits) -> Self {
        self.run_limits = limits;
        self
    }

    /// Asks providers that can for previews of a sound while it arrives (#875), shown in
    /// [`JobView::preview`], and for pictures of an image being made, in [`JobView::picture`].
    /// Off by default: only a runner that shows them should pay for them.
    pub fn with_previews(mut self, on: bool) -> Self {
        self.limits.stream_previews = on;
        self
    }

    /// Records a paid result its provider cut short ([`Completed::cut_short`]) on its card, with a
    /// [`RunNotice::CutShort`], and carries on with it. By default it is held instead, so nothing
    /// that costs money is made from it until a person decides; a host whose held results end
    /// with its process would lose it that way.
    pub fn with_cut_short_recorded(mut self) -> Self {
        self.record_cut_short = true;
        self
    }

    /// Registers the `run.start` service on `services`; call once, before the session is built.
    pub fn register(&self, services: &mut Services) -> Result<(), Error> {
        let inbox = Arc::clone(&self.inbox);
        services.register_run_host(move |prepared| {
            let mut inbox = lock(&inbox);
            if inbox.waiting.len().saturating_add(inbox.running) >= MAX_RUNS {
                return Err(Error::new(ErrorKind::Busy, "too many runs are in progress; try again when one finishes"));
            }
            inbox.waiting.push_back(AcceptedRun { prepared, stopped: BTreeSet::new() });
            Ok(json!({"accepted": true}))
        })?;
        let inbox = Arc::clone(&self.inbox);
        services.register_run_host_idle(move || lock(&inbox).waiting.is_empty())?;
        let inbox = Arc::clone(&self.inbox);
        services.register_run_host_media(move || {
            let inbox = lock(&inbox);
            inbox.waiting.iter().fold(inbox.media, |files, run| files.saturating_add(run.prepared.media()))
        })?;
        let inbox = Arc::clone(&self.inbox);
        services.register_run_host_busy(move || {
            let inbox = lock(&inbox);
            inbox.going || !inbox.waiting.is_empty()
        })?;
        let (inbox, results) = (Arc::clone(&self.inbox), Arc::clone(&self.results));
        services.register_run_host_canvas(move |project, canvas| {
            let on = (project, canvas);
            {
                let inbox = lock(&inbox);
                if inbox.waiting.iter().any(|run| (run.prepared.project(), run.prepared.canvas_id()) == on) {
                    return Some(CanvasUse::Running);
                }
                if let Some(used) = inbox.canvases.get(&on) {
                    return Some(*used);
                }
            }
            lock(&results).on_canvas(project, canvas).then_some(CanvasUse::Held)
        })?;
        held::register(&self.results, services)?;
        crate::run_job_cmds::register(&self.job_board, self.accepted(), services)
    }

    fn accepted(&self) -> AcceptedRuns {
        AcceptedRuns { inbox: Arc::clone(&self.inbox), journal: Arc::clone(&self.journal) }
    }

    /// Registers the `run.estimate` service (#663); call once, before the session is built, on a
    /// host that pumps while no run is going (the next [`Self::pump`] asks the providers).
    pub fn register_estimates(&self, services: &mut Services) -> Result<(), Error> {
        self.estimates.register(services)
    }

    /// The paid results waiting for a decision (#369), oldest first.
    pub fn held_results(&self) -> Vec<HeldView> {
        lock(&self.results).views()
    }

    /// For a host with no queue panel, whose caller keeps the held results itself: takes them with
    /// [`Self::held_outputs`] and [`Self::let_go_held`] after each run. What a failed step says
    /// then doesn't send anyone to a panel, or to run the card again to fetch a job: nothing of
    /// this host outlives its caller.
    pub fn headless(mut self) -> Self {
        self.headless = true;
        self
    }

    /// The paid results waiting for a decision, oldest first, with what the provider returned.
    pub fn held_outputs(&self) -> Vec<HeldOutputs> {
        lock(&self.results).outputs()
    }

    /// Lets go of held result `id`: its caller has it.
    pub fn let_go_held(&mut self, id: u64) {
        lock(&self.results).forget(id);
    }

    /// Stops following every run, for a caller that waited long enough after
    /// [`Self::cancel_all`]. Results that arrived but whose step didn't end are held; nothing more
    /// is sent, now or later. Returns the cards with a job the provider has and may still finish
    /// and charge for; its charge is kept as unresolved.
    pub fn stop_following(&mut self) -> Vec<(CanvasId, NodeId)> {
        lock(&self.journal).closing = true;
        let mut open = BTreeSet::new();
        for mut active in std::mem::take(&mut self.runs) {
            stop(&mut active);
            note_submitted(&mut active);
            let arrived: Vec<JobId> = lock(&active.mailbox).deliveries.keys().copied().collect();
            for job in arrived {
                hold_completed(&mut active, job, &self.results, "it arrived after the run was stopped");
                active.journal.remove(&job);
                active.jobs.live.remove(&job);
            }
            let rest = take_by_step(active.seq, &mut active.awaiting, |_, _| true);
            hold_all(&self.results, rest, |_| "the run was stopped before the rest of its step finished".into());
            lock(&self.results).give_back_run(active.seq);
            for entry in active.journal.values() {
                settle_unresolved(&self.budget, entry);
                open.insert((entry.canvas, entry.node));
            }
            open.extend(
                active.jobs.live.values().filter(|view| view.sent && active.provider_jobs.contains(&view.key.job)).map(|view| (view.canvas, view.node)),
            );
        }
        lock(&self.inbox).running = 0;
        open.into_iter().collect()
    }

    /// Registers the `usage.reconcile_ownership` service (#362) over the shared usage log. A
    /// decision is applied to a copy of the log and saved in the journal before the live log
    /// takes it, so a save that fails leaves both as they were and the decision can be confirmed
    /// again. The next [`Self::pump`] (or [`Self::sync_usage`]) refreshes the snapshot reviews
    /// read; until then a review of the changed group is refused as stale.
    pub fn register_ownership(&self, services: &mut Services) -> Result<(), Error> {
        let shared = Arc::clone(&self.journal);
        let log = Arc::clone(&self.budget.log);
        let wall_clock_ms = Arc::clone(&self.budget.wall_clock_ms);
        services.register(OWNERSHIP_SERVICE, move |request| {
            keep_decision(&shared, &log, wall_clock_ms(), |_| Ok(()), |_| false, |usage, at_ms| ownership_cmds::reconcile(usage, request, at_ms))
        })
    }

    /// Provides `usage.resolve_charge` (#332) and `usage.resolve_unresolved` (#298) over the
    /// shared usage log, saved and kept exactly as [`Self::register_ownership`] keeps an
    /// ownership decision. A charge a saved run still follows is refused: that run settles it
    /// when it resumes. An unresolved charge is also refused while any run is waiting or going
    /// or a restored job is followed, since a retry under its key settles it itself.
    pub fn register_resolution(&self, services: &mut Services) -> Result<(), Error> {
        let shared = Arc::clone(&self.journal);
        let log = Arc::clone(&self.budget.log);
        let inbox = Arc::clone(&self.inbox);
        let wall_clock_ms = Arc::clone(&self.budget.wall_clock_ms);
        services.register(BILLING_SERVICE, move |request| {
            let (provider, instance, key) = billing_cmds::requested_charge(request)?;
            let unfollowed = |shared: &Shared| {
                if !lock(&inbox).waiting.is_empty() {
                    return Err(Error::new(ErrorKind::Busy, "a run is about to start and may still settle this charge; decide it once it has finished"));
                }
                shared.unfollowed(&provider, instance, &key)
            };
            let decides = |entry: &Submitted| entry.target.adapter() == provider && entry.target.instance() == instance && entry.sent_key() == key;
            keep_decision(&shared, &log, wall_clock_ms(), unfollowed, decides, |usage, at_ms| billing_cmds::resolve(usage, request, at_ms))
        })?;
        let shared = Arc::clone(&self.journal);
        let log = Arc::clone(&self.budget.log);
        let wall_clock_ms = Arc::clone(&self.budget.wall_clock_ms);
        services.register(RESOLUTION_SERVICE, move |request| {
            let (provider, key) = resolve_cmds::requested_charge(request)?;
            let decides = |entry: &Submitted| entry.target.adapter() == provider && entry.sent_key() == key;
            // Checked under the same journal lock the decision is saved under.
            let unfollowed = |shared: &Shared| {
                if shared.follows(decides) {
                    return Err(Error::new(ErrorKind::Conflict, "a saved run still follows this charge; it settles when the run resumes"));
                }
                Ok(())
            };
            keep_decision(&shared, &log, wall_clock_ms(), unfollowed, decides, |usage, at_ms| resolve_cmds::resolve(usage, request, at_ms))
        })
    }

    /// Refreshes the budget resources after an ownership decision changed the usage log.
    pub fn sync_usage(&self, session: &mut Session) {
        if std::mem::take(&mut lock(&self.journal).reconciled) {
            self.refresh_budget(session);
        }
    }

    /// Installs the budget resources quotes read, from the shared usage log; again after another
    /// project is opened, so its own spending is what its cap is checked against.
    pub fn install(&self, session: &mut Session) {
        *lock(&self.mapping_running) = self.running();
        session.swap_resource(Some(MappingEditGuard { inbox: self.inbox.clone(), running: self.mapping_running.clone() }));
        self.going(session.document().id()).publish(session);
        self.publish_following();
        self.hear();
        self.hear_last_runs();
        self.refresh_budget(session);
    }

    /// Caps later quotes and jobs with `budgets` (the person's settings, #201). Jobs running now
    /// are checked against them too before they charge again.
    pub fn set_budgets(&self, session: &mut Session, budgets: Budgets) {
        *lock(&self.budget.budgets) = budgets;
        self.refresh_budget(session);
    }

    /// Holds every run, those under way too, to the jobs at once `settings` gives each ComfyUI
    /// server. What runs already carries on; jobs that wait look again.
    pub fn set_server_limits(&self, settings: &crate::settings::ProviderSettings) {
        for server in settings.comfy_servers() {
            let target = crate::provider_setup::comfy_instance(&server.name).and_then(|id| nodecraft_types::ProviderTarget::named("comfyui", id).ok());
            if let Some(target) = target {
                let _ = self.lanes.set_target_limit(&target, server.max_jobs());
            }
        }
    }

    /// What this session, everything and `project` have spent so far, as reported (not the
    /// admission bound).
    pub fn spent(&self, project: Option<nodecraft_types::ProjectId>) -> Spent {
        let mut spent = lock(&self.budget.log).reported_spent_in(&self.budget.session, project);
        self.spent_elsewhere().count_in(&mut spent, project);
        spent
    }

    /// Whether any run is waiting or running.
    pub fn is_busy(&self) -> bool {
        !self.runs.is_empty()
            || !self.resumes.live.is_empty()
            || !lock(&self.inbox).waiting.is_empty()
            || self.held_preparation.is_busy()
            || lock(&self.results).is_saving()
    }
    /// What another project taking `project`'s place would leave waiting for it: the jobs still
    /// going or followed, and the results held.
    pub fn left_for(&self, project: ProjectId) -> LeftFor {
        let waiting = lock(&self.inbox).waiting.iter().filter(|run| run.prepared.project() == project).count();
        // A run between two of its jobs has none, and still goes on.
        let going = self.runs.iter().filter(|active| active.project == project).map(|active| active.live.len().max(1));
        let followed = self.parked.iter().chain(self.resumes.live.values().map(|(entry, _)| entry)).filter(|entry| entry.project == project).count();
        let jobs = going.fold(waiting.saturating_add(followed), usize::saturating_add);
        LeftFor { jobs, held: lock(&self.results).count_for(project) }
    }
    /// Local paid-result work must finish before a normal window close drops its runtime.
    /// Remote inference alone is resumable and does not require holding the window open.
    pub fn is_preparing_results(&self) -> bool {
        self.held_preparation.is_busy()
            || lock(&self.results).is_saving()
            || self.resumes.is_preparing()
            || self.runs.iter().any(|active| {
                active.preparation.is_busy() || lock(&active.mailbox).deliveries.values().any(|delivery| delivery.preparing || delivery.prepared.is_some())
            })
    }

    /// Whether a `run.estimate` is waiting or being answered.
    pub fn is_estimating(&self) -> bool {
        self.estimates.is_busy()
    }

    /// The nodes with work queued or running, for "running" badges.
    pub fn running(&self) -> BTreeSet<(CanvasId, NodeId)> {
        let resumed = self.resumes.live.values().map(|(entry, _)| (entry.canvas, entry.node));
        self.runs.iter().flat_map(|active| active.live.values().map(move |node| (active.canvas, *node))).chain(resumed).collect()
    }

    /// The runs of `project`'s steps that aren't done.
    fn going(&self, project: ProjectId) -> crate::run_cmds::Going {
        let run_of = |key: &str| nodecraft_exec::run::run_of_key(key).map(|(run, _)| run);
        let mut going = crate::run_cmds::Going::default();
        for active in self.runs.iter().filter(|active| active.project == project) {
            let own = run_of(&format!("nodecraft:{}:0", active.id));
            for job in active.live.keys() {
                let Some(JobSpec::Generate { node, .. }) = active.run.work(*job) else { continue };
                // One asked for again is charged to the run that sent it first.
                let first = active.jobs.live.get(job).and_then(|view| view.charged_as.as_ref()).and_then(|(_, key)| run_of(key));
                going.steps.extend(own.into_iter().chain(first).map(|run| (*node, run)));
            }
        }
        let followed = self.resumes.live.values().map(|(entry, _)| entry).chain(&self.parked);
        for entry in followed.filter(|entry| entry.project == project) {
            let Some(run) = run_of(&entry.key) else { continue };
            if entry.technique.is_some() {
                going.runs.insert(run);
            } else {
                going.steps.insert((entry.node, run));
            }
        }
        going
    }

    /// What the last pump brought that a person who looks elsewhere may want to be called back for.
    pub fn news(&self) -> &[RunNews] {
        &self.news
    }

    /// Every job: those that ended recently (oldest first), then those queued or running, in
    /// the order their runs started.
    pub fn jobs(&self) -> Vec<JobView> {
        let resumed = self.resumes.jobs.live.values().cloned();
        self.recent.iter().cloned().chain(resumed).chain(self.runs.iter().flat_map(|active| active.jobs.live.values().cloned())).collect()
    }

    /// Asks one job to stop. A queued job is dropped without being sent; a running one is asked to
    /// cancel, and may still finish (and be recorded) or be billed. When its step has
    /// nothing else to go on with, its card is stopped with it, as [`Self::stop_card`] does: what
    /// waits on it isn't sent even if the provider finishes the job. One of several items or
    /// variations is stopped alone. Its end arrives through [`Self::pump`].
    pub fn cancel(&mut self, key: JobKey) -> Result<(), Error> {
        let gone = || Error::new(ErrorKind::NotFound, "that job has already ended");
        if key.run == resume::RESUMED_RUN {
            if !self.resumes.cancel(key.job) {
                return Err(gone());
            }
            self.followed.stop();
            self.journal_changed = true;
            return Ok(());
        }
        let active = self.runs.iter_mut().find(|active| active.seq == key.run).ok_or_else(gone)?;
        let node = stop_job(active, key.job).ok_or_else(gone)?;
        if node.is_some() {
            active.story.stop();
        }
        if let Some(node) = node
            && active.run.ends_step(key.job)
        {
            let progress = active.run.stop_card(node, CANCELLED);
            active.stops.push(progress);
            stop_sending(active);
        }
        Ok(())
    }

    /// Stops one card for the rest of every run it is in: its jobs are asked to stop as
    /// [`Self::cancel`] does, none of its later steps is sent, and neither is any card that waits
    /// on it. Independent cards carry on, and results already made are kept. The notices arrive
    /// through [`Self::pump`]. Returns whether there was anything to stop.
    pub fn stop_card(&mut self, canvas: CanvasId, node: NodeId) -> bool {
        // A run accepted but not started stops it before it sends anything.
        let mut any = self.accepted().stop_card(canvas, node) > 0;
        any |= self.stop_started(canvas, node);
        any
    }

    /// [`Self::stop_card`] for the runs that have started and the restored jobs.
    fn stop_started(&mut self, canvas: CanvasId, node: NodeId) -> bool {
        let mut any = false;
        for active in self.runs.iter_mut().filter(|active| active.canvas == canvas) {
            let progress = active.run.stop_card(node, CANCELLED);
            if progress != Progress::default() {
                active.stops.push(progress);
                active.story.stop();
                any = true;
            }
        }
        // Its own jobs, sent or not.
        let live = self.runs.iter().flat_map(|active| active.jobs.live.values()).chain(self.resumes.jobs.live.values());
        let own = live.filter(|view| (view.canvas, view.node) == (canvas, node) && !view.cancel_requested);
        let keys: Vec<JobKey> = own.map(|view| view.key).collect();
        for key in keys {
            any |= self.cancel(key).is_ok();
        }
        // And those of the cards waiting on it, as far as they would still send something.
        for active in self.runs.iter_mut().filter(|active| active.canvas == canvas) {
            any |= stop_sending(active);
        }
        any | self.stop_parked(|entry| entry.canvas == canvas && entry.node == node)
    }

    /// Remembers that the restored jobs `which` picks, not followed yet, were stopped; whether
    /// there was one.
    fn stop_parked(&mut self, which: impl Fn(&Submitted) -> bool) -> bool {
        let mut any = false;
        for entry in self.parked.iter_mut().filter(|entry| !entry.stopped && which(entry)) {
            entry.stopped = true;
            any = true;
        }
        self.journal_changed |= any;
        any
    }

    /// The cards of started runs that have no job yet, waiting for another card's result.
    pub fn waiting_cards(&self) -> BTreeSet<(CanvasId, NodeId)> {
        self.cards_left(|left| &left.waiting)
    }

    /// The cards running now that something not sent yet waits for: another card, or a
    /// technique's own next step. Stopping one keeps that from being sent.
    pub fn holding_cards(&self) -> BTreeSet<(CanvasId, NodeId)> {
        self.cards_left(|left| &left.holding)
    }

    fn cards_left(&self, which: impl Fn(&CardsLeft) -> &BTreeSet<NodeId>) -> BTreeSet<(CanvasId, NodeId)> {
        self.runs.iter().flat_map(|active| which(&active.left).iter().map(|node| (active.canvas, *node))).collect()
    }

    /// Forgets the jobs that ended. What [`Self::possibly_charged`] reports is kept.
    pub fn clear_finished(&mut self) {
        self.recent.clear();
    }

    /// The cards with a job that was or may have been charged and kept no result, until each runs
    /// again (#163) or a person found that none of it was billed; unlike [`Self::jobs`], never forgotten
    /// by "clear finished" or by older views giving way to newer ones.
    pub fn possibly_charged(&self) -> &BTreeSet<(CanvasId, NodeId)> {
        self.charged.cards()
    }

    /// The cards with a job nobody knows about yet, until each runs again: a person has to settle what it
    /// cost. Not only [`Self::possibly_charged`] ones: a provider may have refused a job without proving
    /// that it took nothing.
    pub fn open_charges(&self) -> &BTreeSet<(CanvasId, NodeId)> {
        self.charged.open()
    }

    /// The cards that had such charges until it turned out that nothing of it was billed:
    /// what the failure of their last run says about a charge is past. Until each runs again.
    pub fn found_uncharged(&self) -> &BTreeSet<(CanvasId, NodeId)> {
        self.charged.cleared()
    }

    /// The results the run that last told how `node` fared put on it, and that run's number. A run
    /// that ends short of all it was asked for (#480) both records a result and fails.
    pub fn made(&self, canvas: CanvasId, node: NodeId) -> Option<(u64, &[GenerationId])> {
        self.made.of(canvas, node)
    }

    /// Stops every run: runs not yet started are dropped, queued jobs are cancelled, running ones
    /// are asked to cancel, and nothing they unlock is sent. A job that finishes anyway is still
    /// recorded. The notices arrive through [`Self::pump`].
    pub fn cancel_all(&mut self) {
        let waiting = self.accepted().drop_all();
        self.held.extend(dropped(waiting));
        self.cancel_started();
    }

    /// Stops every run that has started, as [`Self::cancel_all`] does.
    fn cancel_started(&mut self) {
        for active in &mut self.runs {
            let progress = stop(active);
            active.stops.push(progress);
            active.story.stop_all();
            for view in active.jobs.live.values_mut() {
                view.cancel_requested = true;
            }
        }
        let resumed: Vec<JobId> = self.resumes.live.keys().copied().collect();
        for job in resumed {
            self.journal_changed |= self.resumes.cancel(job);
            self.followed.stop();
        }
    }

    /// Starts accepted runs and absorbs finished work. UI thread; never blocks on a provider.
    pub fn pump(&mut self, session: &mut Session) -> Vec<RunNotice> {
        self.pump_with(session, true)
    }
    /// The last pump before [`Self::shut_down`], when quitting (#367): records work that has
    /// finished (results that waited for a save, say) and starts nothing. From here on nothing
    /// new is sent either, so recording a result can't send a paid job downstream; an accepted
    /// run still waiting stays unstarted, as at any quit.
    pub fn pump_for_quit(&mut self, session: &mut Session) -> Vec<RunNotice> {
        lock(&self.journal).closing = true;
        self.pump_with(session, false)
    }
    fn pump_with(&mut self, session: &mut Session, start: bool) -> Vec<RunNotice> {
        let mut notices = std::mem::take(&mut self.held);
        self.tell_given_up(session, &mut notices);
        self.news.clear();
        // Cancels asked through `run.cancel` (#167), as the queue panel's would be. One that ended
        // meanwhile has nothing left to stop.
        let (cancels, many) = {
            let mut board = lock(&self.job_board);
            notices.extend(dropped(std::mem::take(&mut board.dropped)));
            (std::mem::take(&mut board.cancels), std::mem::take(&mut board.cancel_all))
        };
        for key in cancels {
            let _ = self.cancel(key);
        }
        for scope in many {
            match scope {
                // What was accepted before it was dropped then; what was accepted since is new.
                None => {
                    self.cancel_started();
                    let project = session.document().id();
                    self.stop_parked(|entry| entry.project == project);
                }
                Some((canvas, node)) => {
                    self.stop_started(canvas, node);
                }
            }
        }
        // Every accepted run starts now, before this pump records anything (see `Inbox`).
        if start {
            loop {
                let next = lock(&self.inbox).waiting.pop_front();
                let Some(prepared) = next else { break };
                if let Err(error) = self.start(session, prepared, &mut notices) {
                    notices.push(RunNotice::Refused { reason: error.message });
                    self.news.push(RunNews::refused());
                }
            }
        }
        let mut settled = false;
        let mut journal_changed = std::mem::take(&mut lock(&self.journal).changed);
        // While a background save writes, recording a result (or adopting its media) would wait
        // for the disk on this, the UI thread (#367). Finished work stays in its mailbox, held by
        // nobody, and is absorbed on the first pump after the save settles; nothing is refused
        // or held for it. What touches no document still goes on: a submitted job's handle is
        // journalled (so a crash meanwhile follows it instead of sending it again) and progress
        // reports reach the queue panel.
        let deferred = session.file_status().operation.is_some();
        let recent = &mut self.recent;
        let mut any_ended = false;
        let charged = &mut self.charged;
        let made = &mut self.made;
        let finished = &mut self.finished;
        let times = &mut self.times;
        let mut timed = false;
        let news = &mut self.news;
        let clock = self.runtime.now_ms();
        let project = session.document().id();
        self.runs.retain_mut(|active| {
            if deferred {
                journal_changed |= unfinished::stop_kept(active);
                note_submitted(active);
                let mut mailbox = lock(&active.mailbox);
                // Absorbing again later is harmless: streamed text is taken as it is absorbed.
                active.jobs.absorb_reports(&mut mailbox.reports);
                drop(mailbox);
                tick(session, &mut active.jobs, times, clock);
                journal_changed |= std::mem::take(&mut active.journal_changed);
                return true;
            }
            // Read first: everything the driver reported before it returned is then absorbed.
            let ended = lock(&active.mailbox).ended;
            let (told, held) = (notices.len(), lock(&self.results).last());
            settled |= absorb(session, active, &mut notices, &self.runtime, &self.budget, &self.results);
            keep_made(made, active);
            journal_changed |= unfinished::stop_kept(active);
            journal_changed |= std::mem::take(&mut active.journal_changed);
            for view in &active.jobs.ended {
                if let (Some(provider), Some(model), Some(ms)) = (&view.provider, &view.model, view.took_ms(clock)) {
                    times.note(provider, model, ms);
                    timed = true;
                }
            }
            tick(session, &mut active.jobs, times, clock);
            any_ended |= !active.jobs.ended.is_empty();
            keep_recent(recent, charged, active.jobs.ended.drain(..));
            if ended {
                // A run torn down before its steps ended (its runtime stopped) holds what it had.
                let rest = take_by_step(active.seq, &mut active.awaiting, |_, _| true);
                hold_all(&self.results, rest, |_| "the run stopped before it was recorded".into());
                lock(&self.results).give_back_run(active.seq);
                notices.push(RunNotice::Finished { canvas: active.canvas });
            }
            let holds = lock(&self.results).last() != held;
            active.story.read(notices.get(told..).unwrap_or_default(), |node| active.run.is_stopped(node), holds, news);
            if ended {
                news.push(active.story.end(clock));
            }
            finished.extend(active.finished.drain(..).map(|(job, entry)| ((active.seq, job), entry)));
            if std::mem::take(&mut active.changed) {
                active.left = active.run.cards_left();
            }
            !ended
        });
        // A finished job's handle is let go of once its result is on disk, or its step has ended.
        let handles = self.finished.len();
        {
            let results = lock(&self.results);
            self.finished.retain(|key, _| results.needs_handle(*key));
        }
        journal_changed |= self.finished.len() != handles;
        if timed && let Some(store) = lock(&self.journal).store() {
            store.save_times(&self.times);
        }
        {
            let mut inbox = lock(&self.inbox);
            inbox.running = self.runs.len();
            inbox.media = self.runs.iter().fold(0u64, |files, run| files.saturating_add(run.media));
        }
        let (told, held) = (notices.len(), lock(&self.results).last());
        let (following, stopped) = self.resumes.stopped_cards();
        let (resumed, handled) = if deferred {
            (Vec::new(), self.resumes.note_submitted())
        } else {
            let busy = |canvas, node| is_going(&self.runs, canvas, node);
            self.resumes.absorb(session, &self.budget, &self.results, &mut self.made, &mut notices, &busy)
        };
        if following || self.followed.lost() {
            let holds = lock(&self.results).last() != held;
            let told = notices.get(told..).unwrap_or_default();
            self.followed.read(told, |node| stopped.contains(&node), holds, &mut self.news);
            if self.resumes.live.is_empty() {
                self.news.push(self.followed.end(clock));
                self.followed = news::Story::followed(resume::RESUMED_RUN);
            }
        }
        journal_changed |= handled;
        for ended in resumed {
            settled = true;
            journal_changed = true;
            match ended {
                resume::Ended::Kept(entry) => lock(&self.journal).keep_unfinished(unfinished::Unfinished::restored(*entry)),
                resume::Ended::Settled => {}
            }
        }
        any_ended |= !self.resumes.jobs.ended.is_empty();
        keep_recent(&mut self.recent, &mut self.charged, self.resumes.jobs.ended.drain(..));
        self.note_charges(any_ended);
        if !deferred {
            let busy = |canvas, node| is_going(&self.runs, canvas, node);
            act_on_held(session, &self.results, &mut self.made, &mut notices, &self.runtime, &mut self.held_preparation, &busy);
        }
        held::save_rest(&self.results, false);
        self.estimates.pump(session, &self.runtime, &mut notices);
        let decided = lock(&self.journal).reconciled;
        settled |= self.share(settled || any_ended || decided);
        if settled {
            lock(&self.journal).reconciled = false;
            self.refresh_budget(session);
        } else {
            self.sync_usage(session);
        }
        self.journal_changed |= journal_changed;
        let now = self.runtime.now_ms();
        let check = (!self.runs.is_empty() || !self.resumes.live.is_empty()) && now.saturating_sub(self.checked_at) >= SAVE_CHECK_MS;
        if self.journal_changed || settled || check {
            self.checked_at = now;
            notices.extend(self.save(false));
        }
        *lock(&self.mapping_running) = self.running();
        self.going(project).publish(session);
        self.publish_following();
        let waiting = self.parked.iter().filter(|entry| entry.project == project && !entry.stopped);
        let parked = waiting.map(|entry| ((entry.canvas, entry.node), entry.is_paid())).collect();
        let runs = self.runs.iter().map(|active| crate::run_job_cmds::Order {
            canvas: active.canvas,
            after: Arc::clone(&active.order),
            waiting: active.left.waiting.clone(),
            to_send: active.jobs.live.values().filter(|view| has_a_request_to_send(active, view)).map(|view| view.key).collect(),
        });
        let (jobs, runs) = (self.jobs(), runs.collect());
        lock(&self.job_board).publish(jobs, parked, runs);
        session.let_go_of_run_media();
        notices
    }

    /// Shares what may still settle a charge with the decision services (#298), and whether
    /// anything is going with the session.
    fn publish_following(&self) {
        let busy = !self.runs.is_empty() || !self.resumes.live.is_empty();
        let followed = self.parked.iter().chain(self.resumes.live.values().map(|(entry, _)| entry));
        // A run going on a canvas is what is said of it, whatever else is.
        let canvases = followed
            .map(|entry| ((entry.project, entry.canvas), CanvasUse::Followed))
            .chain(self.runs.iter().map(|active| ((active.project, active.canvas), CanvasUse::Running)))
            .collect();
        {
            let mut inbox = lock(&self.inbox);
            inbox.going = busy;
            inbox.canvases = canvases;
        }
        let keys = self
            .parked
            .iter()
            .chain(self.resumes.live.values().map(|(entry, _)| entry))
            .chain(self.runs.iter().flat_map(|active| active.journal.values()))
            .map(|entry| (entry.target.adapter().to_owned(), entry.target.instance(), entry.sent_key()))
            .collect();
        let asked = self.parked.iter().chain(self.resumes.live.values().map(|(entry, _)| entry)).filter_map(unfinished::Asked::of).collect();
        lock(&self.journal).following = Following { busy, keys, asked };
    }

    fn start(&mut self, session: &mut Session, accepted: AcceptedRun, notices: &mut Vec<RunNotice>) -> Result<(), Error> {
        let AcceptedRun { mut prepared, stopped } = accepted;
        let mut id = [0u8; 16];
        getrandom::fill(&mut id).map_err(|_| Error::new(ErrorKind::Internal, "run identity entropy is unavailable"))?;
        let options = RunOptions { id, first_job: 1, limits: self.run_limits, retry: self.retry };
        prepared.count_seeds(&self.seed_counts, session.document());
        let media = prepared.media();
        let (run, progress) = session.authorize_prepared_run(prepared, options)?;
        let canvas = run.canvas_id();
        let order = Arc::new(run.card_order());
        self.makings.begun(session, canvas, id, run.variations(), |card| order.values().any(|after| after.contains(&card)));
        // A provider's or server's own cap on jobs at once is counted over every run.
        let lane_limits = run.lane_limits().unwrap_or_default();
        for (target, limit) in run.target_limits() {
            self.lanes.set_target_limit(target, limit)?;
        }
        let mailbox: Arc<Mutex<Mailbox>> = Arc::default();
        let preparation = assets::Scope::default();
        #[cfg(test)]
        let preparation = {
            let mut preparation = preparation;
            preparation.hook = self.preparation_hook.clone();
            preparation
        };
        let prepare = preparation.worker();
        let sink = Arc::clone(&mailbox);
        let reports = Arc::clone(&mailbox);
        let provider = ProviderRunner::new(
            Arc::clone(&self.runtime),
            self.limits,
            Arc::new(move |job, delivery| {
                let delivery = assets::Delivery::new(delivery, job, &prepare);
                lock(&sink).deliveries.insert(job, delivery);
            }),
            Arc::new(move |job, sent: Sent<'_>, update: RunUpdate| {
                // Hashed here, on the job's thread, not under the lock nor on the UI thread.
                let preview = crate::run_jobs::Preview::of(&update);
                let mut mailbox = lock(&reports);
                if let Some(preview) = preview {
                    mailbox.reports.note_preview(job, sent.attempt, preview);
                }
                if let RunUpdate::Submitted(handle) = &update {
                    mailbox.submitted.push((job, sent.base.to_owned(), sent.generation, handle.clone()));
                }
                mailbox.reports.note(job, sent.attempt, &update);
            }),
        )
        .with_budget(self.budget.clone())
        .with_shared_spending(self.shared().cloned())
        .with_write_ahead(self.write_ahead());
        let seq = self.next_run;
        self.next_run = self.next_run.saturating_add(1);
        let templates: Arc<Mutex<BTreeMap<JobId, Submitted>>> = Arc::default();
        let provider = provider.with_stage(self.stage(seq, &templates));
        let actions = LocalActions::new(session.assets().clone()).with_video_tools(self.video_tools.clone());
        #[cfg(test)]
        let actions = actions.with_storage_wait(self.storage_wait);
        let actions = Arc::new(actions);
        let plugins = (!session.plugins().is_empty()).then(|| Arc::clone(session.plugins()));
        let routed = crate::plugin_runtime::Routed { local: actions.clone(), plugins: plugins.clone() };
        let said = Arc::clone(&mailbox);
        let sources =
            SourceRunner::default().with_actions(Arc::new(routed)).with_reports(Arc::new(move |job, report| lock(&said).reports.note_local(job, report)));
        let asset_source = Arc::new(session.assets().clone());
        let runner = Arc::new(Either {
            provider: Arc::new(provider),
            mailbox: Arc::clone(&mailbox),
            preparation: preparation.worker(),
            sources,
            local: Mutex::default(),
            paid_before: Mutex::default(),
            actions: Arc::clone(&actions),
            assets: Arc::clone(&asset_source),
            seals: Arc::default(),
        });
        let (driver, handle) = driver(Scheduler::sharing(lane_limits, &self.lanes));
        let mut active = Active {
            seq,
            project: session.document().id(),
            canvas,
            run,
            runner,
            actions,
            plugins,
            mailbox,
            asset_source,
            files: run_files::RunFiles::of(session),
            preparation,
            handle: Some(handle),
            provider_jobs: BTreeSet::new(),
            live: BTreeMap::new(),
            cancelled: false,
            stops: Vec::new(),
            order,
            left: CardsLeft::default(),
            changed: true,
            queued: BTreeSet::new(),
            skipped: BTreeSet::new(),
            made: BTreeMap::new(),
            jobs: RunJobs::default(),
            templates,
            shared: Arc::clone(&self.journal),
            journal: BTreeMap::new(),
            awaiting: BTreeMap::new(),
            journal_changed: false,
            headless: self.headless,
            id: id.iter().map(|byte| format!("{byte:02x}")).collect(),
            finished: Vec::new(),
            recalled: BTreeMap::new(),
            record_cut_short: self.record_cut_short,
            cut_short: Vec::new(),
            media,
            story: news::Story::begun(seq, self.runtime.now_ms()),
        };
        // Queue before the driver runs, so a job that can't be prepared is never sent.
        let mut started = Vec::new();
        if !stopped.is_empty() {
            active.story.stop();
        }
        let stops: Vec<Progress> = stopped.into_iter().map(|node| active.run.stop_card(node, CANCELLED)).collect();
        for progress in std::iter::once(progress).chain(stops) {
            advance(session, &mut active, progress, &mut started, &self.runtime, &self.budget, &self.results);
        }
        // A card that runs again starts afresh: what its earlier job may have cost is past.
        for node in active.live.values() {
            self.charged.starts((canvas, *node));
        }
        notices.push(RunNotice::Started { canvas, nodes: active.live.values().copied().collect::<BTreeSet<_>>().into_iter().collect() });
        keep_made(&mut self.made, &mut active);
        active.story.read(&started, |node| active.run.is_stopped(node), false, &mut self.news);
        notices.extend(started);
        keep_recent(&mut self.recent, &mut self.charged, active.jobs.ended.drain(..));
        self.charges_open = true;
        let events = Arc::clone(&active.mailbox);
        let ended = Ended(Arc::clone(&active.mailbox));
        let runner: Arc<dyn JobRunner> = active.runner.clone();
        let runtime = Arc::clone(&self.runtime);
        let task = driver.run(runner, Arc::clone(&self.runtime), move |event| lock(&events).events.push_back(event));
        runtime.spawn(Box::pin(async move {
            let _ended = ended;
            let _scheduler = task.await;
        }));
        self.runs.push(active);
        Ok(())
    }
}

/// Charges a restored job that can't be followed as unresolved, at what it was reserved at. A
/// free job has no charge; one that can't be settled stays an open estimate, which caps count.
fn settle_unresolved(budget: &JobBudget, entry: &Submitted) {
    let key = entry.sent_key();
    let mut log = lock(&budget.log);
    let Some(cost) = log.charge_target(&entry.target, &key).filter(|charge| charge.status == Charge::Estimate).map(|charge| charge.cost) else { return };
    let _ = log.settle_target(&entry.target, &key, cost, Charge::Unresolved);
}

/// [`settle_unresolved`] for one nobody asks for any more. Without a known price it had nothing in the log if
/// NodeCraft stopped while it was sent: it is noted now, or its card's next run would buy it again unwarned.
fn leave_open(budget: &JobBudget, entry: &Submitted) {
    settle_unresolved(budget, entry);
    if entry.is_lost() && entry.is_paid() && entry.estimate.is_none() {
        let job = nodecraft_exec::cost::UnpricedJob {
            at_ms: (budget.wall_clock_ms)(),
            session: budget.session.clone(),
            node: entry.node,
            provider: entry.target.adapter().to_owned(),
            instance: entry.target.instance(),
            project: Some(entry.project),
            model: entry.model.clone(),
            idempotency_key: entry.sent_key(),
            outcome: nodecraft_exec::cost::UnpricedOutcome::Unknown,
        };
        lock(&budget.log).note_lost(&entry.target, job);
    }
}

/// Whether the catalog's price for `provider`'s `model` is the most it can cost.
fn bounded(session: &Session, provider: &str, model: &str) -> bool {
    session.generation_catalog().is_ok_and(|generation| {
        let catalog = generation.run_catalog();
        catalog.catalog().models().any(|known| known.up_to && known.provider == provider && known.provider_model == model)
    })
}

/// Moves the clocks of a run's live jobs to `now`; one that just began learns what is usual for
/// its model.
fn tick(session: &Session, jobs: &mut RunJobs, times: &crate::run_times::RunTimes, now: u64) {
    for view in jobs.live.values_mut() {
        let running = view.timing.elapsed_ms.is_some();
        view.tick(now);
        if !running
            && view.timing.elapsed_ms.is_some()
            && let (Some(provider), Some(model)) = (&view.provider, &view.model)
        {
            let catalog = session.generation_catalog().ok().map(|generation| generation.run_catalog());
            let hint = catalog.as_ref().and_then(|catalog| {
                let named = |known: &&nodecraft_catalog::ModelDescriptor| known.provider == *provider && known.provider_model == *model && known.latency_s > 0;
                catalog.catalog().models().find(named).map(|known| u64::from(known.latency_s).saturating_mul(1000))
            });
            view.timing.typical_ms = times.typical_ms(provider, model, hint);
        }
    }
}

/// Marks the run's driver as returned when dropped: when the task ends, or when a runtime that is
/// shutting down drops it unfinished.
struct Ended(Arc<Mutex<Mailbox>>);
impl Drop for Ended {
    fn drop(&mut self) {
        lock(&self.0).ended = true;
    }
}

/// Most bytes of stopped text answers kept across the recent jobs, waiting for Keep (#504).
const MAX_KEPT_PARTIALS: usize = 4 * nodecraft_providers::MAX_STREAMED_TEXT;

/// Adds jobs that ended to `recent`, dropping the oldest past [`MAX_RECENT`]. A card shows only
/// its newest job's stopped answer, so older ones of that node are dropped, and the oldest go
/// once they add up to more than [`MAX_KEPT_PARTIALS`].
fn keep_recent(recent: &mut VecDeque<JobView>, charged: &mut doubtful::Doubtful, ended: impl Iterator<Item = JobView>) {
    for view in ended {
        // Every ended view passes here before `recent` can drop it.
        charged.ended(&view);
        if recent.len() >= MAX_RECENT {
            // Cards that were never sent give way first: they say nothing about money.
            recent.remove(recent.iter().position(|old| old.skipped).unwrap_or(0));
        }
        if view.partial.is_some() {
            recent.iter_mut().filter(|old| old.canvas == view.canvas && old.node == view.node).for_each(|old| old.partial = None);
        }
        recent.push_back(view);
    }
    let mut kept = 0usize;
    for view in recent.iter_mut().rev() {
        let len = view.partial.as_ref().map_or(0, |text| text.len());
        kept = kept.saturating_add(len);
        if kept > MAX_KEPT_PARTIALS {
            view.partial = None;
        }
    }
}

/// Tells `made` what `active` put on its cards since the last time.
fn keep_made(made: &mut made::Made, active: &mut Active) {
    for (node, results) in std::mem::take(&mut active.made) {
        made.told((active.canvas, node), active.seq, &active.id, results);
    }
}

/// Cancels everything `active` has queued and stops it sending more. Returns what that did to the
/// run, to be reported as any other progress.
fn stop(active: &mut Active) -> Progress {
    active.preparation.cancel_all();
    active.cancelled = true;
    if let Some(handle) = &active.handle {
        // Control commands have reserved capacity; a closed driver has nothing left to cancel.
        let _ = handle.cancel(CancelScope::All);
    }
    remember_stopped(active, |_| true);
    active.run.stop_all(CANCELLED)
}

/// Asks live job `job` to stop. Its card when it was asked now, `Some(None)` when it had been
/// before, and `None` when it has ended.
fn stop_job(active: &mut Active, job: JobId) -> Option<Option<NodeId>> {
    active.preparation.cancel(job);
    let view = active.jobs.live.get_mut(&job)?;
    if view.cancel_requested {
        return Some(None);
    }
    active.handle.as_ref()?.cancel(CancelScope::Jobs(vec![job])).ok()?;
    view.cancel_requested = true;
    let node = view.node;
    remember_stopped(active, |stopped| stopped == job);
    Some(Some(node))
}

/// Whether live job `view` would still send a request: one that waits for its turn, or to try
/// again, unless its provider has it and it is only asked about. [`JobView::sent`] doesn't say:
/// an earlier run, or an earlier attempt, may have sent one.
fn has_a_request_to_send(active: &Active, view: &JobView) -> bool {
    !view.sent || (!matches!(view.state, JobState::Running { .. }) && !active.runner.provider.has_handle(view.key.job))
}

/// Keeps the cards stopped in `active` from sending anything more. A job of theirs that would is
/// stopped now. One whose request is out, or that its provider has, goes on; its runner sends no
/// other for it. Returns whether it stopped one.
fn stop_sending(active: &mut Active) -> bool {
    let stopped = active.jobs.live.values().filter(|view| !view.cancel_requested && active.run.is_stopped(view.node));
    let stopped: Vec<(JobId, bool)> = stopped.map(|view| (view.key.job, has_a_request_to_send(active, view))).collect();
    let mut any = false;
    for (job, unsent) in stopped {
        active.runner.provider.withdraw(job);
        any |= unsent && stop_job(active, job).is_some();
    }
    any
}

/// Marks the jobs `which` picks as stopped in what is saved of them, so a restart doesn't undo it.
fn remember_stopped(active: &mut Active, which: impl Fn(JobId) -> bool) {
    for (_, entry) in lock(&active.templates).iter_mut().filter(|(job, _)| which(**job)) {
        entry.stopped = true;
    }
    for (_, entry) in active.journal.iter_mut().filter(|(job, _)| which(**job)) {
        entry.stopped = true;
        active.journal_changed = true;
    }
    // What an earlier run left of it, which is kept again if this one never asks for it.
    for (_, job) in active.recalled.iter_mut().filter(|(job, _)| which(**job)) {
        job.entry.stopped = true;
    }
    for (_, entry) in lock(&active.shared).staging.iter_mut().filter(|((run, job), _)| *run == active.seq && which(*job)) {
        entry.stopped = true;
        active.journal_changed = true;
    }
}

/// Says that `node`'s card was stopped. One that never got a job is shown among the jobs that
/// ended, once.
fn stopped(active: &mut Active, node: NodeId) -> RunNotice {
    let canvas = active.canvas;
    if active.queued.contains(&node) {
        return RunNotice::Cancelled { canvas, node };
    }
    if active.skipped.insert(node)
        && let Some(job) = active.run.spare_job_id()
    {
        active.jobs.ended.push(JobView::new(JobKey { run: active.seq, job }, canvas, node, true));
    }
    RunNotice::Stopped { canvas, node }
}

/// Puts the budget the host charges against, and what it has spent (in the open project too),
/// where quotes read them.
fn refresh(session: &mut Session, budget: &JobBudget) {
    let budgets: Budgets = lock(&budget.budgets).clone();
    let project = session.document().id();
    let log = {
        let mut log = lock(&budget.log);
        // What the person calls the project: its file. One that was never saved has no name yet.
        if let Some(nodecraft_format::StorageLocation::Path(path)) = &session.file_status().location
            && let Some(name) = path.file_stem()
        {
            log.name_project(project, &name.to_string_lossy());
        }
        Arc::new(log.clone())
    };
    session.swap_resource(Some(BudgetState::from_usage(budgets, &log, &budget.session, Some(project))));
    session.swap_resource(Some(UsageSnapshot(log)));
}

/// Reports what `progress` finished or failed (recording each finished step), then registers and
/// schedules its new jobs and cancels what it cancels. A job that can't be prepared (its media is
/// missing or too large) fails on its own before anything is sent, and what that unlocks is
/// handled in turn.
fn advance(
    session: &mut Session,
    active: &mut Active,
    progress: Progress,
    notices: &mut Vec<RunNotice>,
    runtime: &Arc<dyn Runtime>,
    budget: &JobBudget,
    held: &Mutex<held::Held>,
) {
    let canvas = active.canvas;
    active.changed = true;
    let mut pending = VecDeque::from([progress]);
    while let Some(progress) = pending.pop_front() {
        // Results the step let go first (a sibling in a failed fanned item, or a job that finished
        // after its step had ended), so a partial record can't take them along. The step's card
        // reports its own outcome.
        hold_dropped(active, &progress.dropped, held);
        // Then results: a partial one (#480) is recorded, and its step then reports why it is
        // partial. A technique node's record takes its inner steps' results along (#615).
        // On a canvas that lays variations out as cards (#808), every variation but the last (the
        // one the run passes on) goes on a card of its own.
        let as_cards = session.document().canvases().get(&canvas).is_some_and(nodecraft_graph::Canvas::variation_cards);
        let mut later: BTreeMap<NodeId, usize> = BTreeMap::new();
        for result in &progress.finished {
            *later.entry(result.node).or_default() += 1;
        }
        // What is held of the items a technique's partial result lacks, said with why it lacks them.
        let mut unfinished: BTreeMap<NodeId, Kept> = BTreeMap::new();
        for result in progress.finished {
            let run = &active.run;
            let node = result.node;
            let left = later.get_mut(&node).map_or(0, |n| {
                *n = n.saturating_sub(1);
                *n
            });
            let card = (as_cards && left > 0 && run.variation_jobs(node, result.generation.id).is_some())
                .then(|| crate::variation_cmds::card_id(result.generation.id));
            // One of several variations (#81) takes only its own jobs' results.
            let variation = run.variation_jobs(node, result.generation.id);
            let behind = |job: JobId, a: &Awaiting| match &variation {
                Some(jobs) => jobs.contains(&job),
                None => run.owner(a.step) == node && (a.step == node || !run.is_running(a.step)),
            };
            let unused = run.unused_jobs(node, &result.generation);
            let id = result.generation.id;
            let notice = record(session, &active.files, canvas, result, card);
            let made = active.made.entry(node).or_default();
            if card.is_none() && matches!(notice, RunNotice::Recorded { .. }) {
                made.push(id);
            }
            notices.push(match notice {
                RunNotice::Failed { canvas, node, reason, unsent } => {
                    let kept = hold_all(held, take_by_step(active.seq, &mut active.awaiting, behind), |_| reason.clone());
                    let reason = kept.map_or(reason.clone(), |kept| format!("{reason}; {}", kept.note(active.headless)));
                    RunNotice::Failed { canvas, node, reason, unsent }
                }
                // Recorded: the step's results, and its inner steps', were used, but for those of
                // batch items it lacks. Paid ones wait for the run that makes these.
                notice => {
                    let left = |job: JobId, a: &Awaiting| unused.contains(&job) && behind(job, a) && a.result.as_ref().is_none_or(|result| !result.free);
                    if let Some(kept) = hold_all(held, take_by_step(active.seq, &mut active.awaiting, left), |_| UNFINISHED_ITEM.into()) {
                        unfinished.insert(node, kept);
                    }
                    used(held, take_by_step(active.seq, &mut active.awaiting, behind));
                    notice
                }
            });
        }
        // A step can still fail after its paid result was admitted (assembling or checking it):
        // that result is held too, and so are those of a failed technique node's inner steps.
        for failure in progress.failed {
            active.made.entry(failure.node).or_default();
            let run = &active.run;
            let failed = |step: NodeId| run.owner(step) == failure.node && !run.is_running(step) && (run.has_failed(step) || run.has_failed(failure.node));
            let awaiting = take_by_step(active.seq, &mut active.awaiting, |_, a| failed(a.step));
            // An inner step that finished says its technique failed, and why.
            let reason = |step: NodeId| if run.has_failed(step) { failure.reason.clone() } else { format!("its technique failed: {}", failure.reason) };
            let kept = hold_all(held, awaiting, reason).map(|kept| kept.and(unfinished.remove(&failure.node))).or_else(|| unfinished.remove(&failure.node));
            let unsent = !active.queued.contains(&failure.node);
            notices.push(match (failure.reason == CANCELLED, kept) {
                // Cancelled with results already in: they are held, and the card shows the cancel.
                (true, _) => stopped(active, failure.node),
                (false, Some(kept)) => {
                    let reason = format!("{}; {}", failure.reason, kept.note(active.headless));
                    RunNotice::Failed { canvas, node: failure.node, reason, unsent }
                }
                (false, None) => RunNotice::Failed { canvas, node: failure.node, reason: failure.reason, unsent },
            });
        }
        for node in progress.stopped {
            active.made.entry(node).or_default();
            notices.push(stopped(active, node));
        }
        // A stopped card's jobs are never sent, whatever made them ready.
        let (unsent, jobs): (Vec<_>, Vec<_>) = progress
            .jobs
            .into_iter()
            .partition(|spec| active.cancelled || active.run.work(spec.id).is_some_and(|work| active.run.is_stopped(active.run.owner(node_of(work)))));
        for spec in unsent {
            active.run.job_unanswered(spec.id);
            active.run.job_not_sent(spec.id);
            pending.push_back(active.run.job_cancelled(session.kinds(), spec.id, CANCELLED));
        }
        let Some(handle) = active.handle.as_ref() else { continue };
        if !progress.cancel.is_empty() {
            let _ = handle.cancel(CancelScope::Jobs(progress.cancel));
        }
        let handle = handle.clone();
        let mut ready = Vec::new();
        for mut spec in jobs {
            match prepare(session, active, budget, held, &mut spec) {
                Ok(()) => ready.push(spec),
                Err(reason) => {
                    lock(held).give_back((active.seq, spec.id), None);
                    let recalled = active.recalled.remove(&spec.id);
                    unfinished::never_asked(active, spec.id, recalled);
                    active.live.remove(&spec.id);
                    end_without_result(active, spec.id, JobState::Failed { reason: reason.clone(), cause: None });
                    pending.push_back(active.run.job_failed(session.kinds(), spec.id, &reason));
                }
            }
        }
        if ready.is_empty() {
            continue;
        }
        let ids: Vec<JobId> = ready.iter().map(|spec| spec.id).collect();
        // `add` enqueues on construction; a refusal arrives later and fails those jobs in `pump`.
        let verdict = handle.add(ready);
        let mailbox = Arc::clone(&active.mailbox);
        runtime.spawn(Box::pin(async move {
            let reason = match verdict.await {
                Ok(Ok(())) => return,
                Ok(Err(error)) => format!("the run could not queue this job: {error}"),
                Err(error) => format!("the run could not queue this job: {error}"),
            };
            lock(&mailbox).rejected.extend(ids.into_iter().map(|job| (job, reason.clone())));
        }));
    }
}

/// The step a job works for.
fn node_of(work: &JobSpec) -> NodeId {
    match work {
        JobSpec::Generate { node, .. } | JobSpec::Source { node, .. } | JobSpec::Action { node, .. } => *node,
    }
}

/// Registers one job with the runner that will run it. A model job an earlier run left unfinished
/// becomes that job, under its key: followed, not bought again.
fn prepare(
    session: &Session,
    active: &mut Active,
    budget: &JobBudget,
    held: &Mutex<held::Held>,
    spec: &mut nodecraft_exec::scheduler::JobSpec,
) -> Result<(), String> {
    let work = active.run.work(spec.id).ok_or("the job has no work")?.clone();
    let work = &work;
    let (run, canvas) = (active.seq, active.canvas);
    let view = |node: NodeId| JobView::new(JobKey { run, job: spec.id }, canvas, node, false);
    match work {
        JobSpec::Generate { node, outputs, .. } => {
            // An inlined step's jobs show, and report, as its technique node's (#94).
            let step = *node;
            let node = active.run.owner(step);
            active.queued.insert(node);
            active.live.insert(spec.id, node);
            active.jobs.live.insert(spec.id, view(node));
            active.jobs.queue(spec.id, &spec.lane);
            if unfinished::on_its_way(session, active, node, spec.id) {
                return Err(ON_ITS_WAY.into());
            }
            let recalled = unfinished::recall(session, active, budget, node, spec);
            if recalled.is_none() && node != step && take_up(session, active, held, node, spec, outputs) {
                return Ok(());
            }
            if recalled.is_none() {
                unfinished::leave_decided(active, budget, spec);
            }
            // The key it was sent with, where its reply was lost: it is asked for with that one alone.
            let asked_before = recalled.as_ref().filter(|job| job.entry.is_lost()).map(|job| job.entry.sent_with);
            let (launches, answered) = recalled.as_ref().map_or((0, 0), |job| (job.entry.launches, job.entry.answered));
            let (handle, staged) = recalled
                .as_ref()
                .map_or((None, None), |job| (Some(job.entry.handle.clone()).filter(|handle| !handle.remote_id.is_empty()), job.entry.staged.clone()));
            if let Some(job) = recalled {
                active.recalled.insert(spec.id, job);
            }
            // The provider may have taken it in an earlier run, whatever it answers now.
            if active.run.is_sent_again(spec.id)
                && let Some(view) = active.jobs.live.get_mut(&spec.id)
            {
                (view.sent, view.reported_sent) = (true, true);
            }
            let queued = active.run.queued_job_with_media(spec.id, &spec.idempotency_key, active.files.store()).map_err(|e| e.message)?;
            let price = queued.charged_price();
            let estimate = price.and_then(|price| price.estimate);
            if let Some(view) = active.jobs.live.get_mut(&spec.id) {
                view.provider = Some(queued.provider.target().adapter().to_owned());
                view.model = Some(queued.job.model.clone());
                view.estimate = estimate;
                view.charged_as = Some((queued.provider.target().clone(), spec.idempotency_key.clone()));
                view.up_to = estimate.is_some() && bounded(session, queued.provider.target().adapter(), &queued.job.model);
            }
            let template = Submitted {
                project: active.project,
                canvas,
                node,
                target: queued.provider.target().clone(),
                key: spec.idempotency_key.clone(),
                generation: 0,
                handle: JobHandle { remote_id: String::new(), data: serde_json::Value::Null },
                model: queued.job.model.clone(),
                estimate,
                priced: price.is_some(),
                routes: outputs.clone(),
                recipe: active.run.resume_recipe(session.kinds(), spec.id),
                launches,
                answered,
                staged: None,
                stopped: false,
                ended: false,
                sent_with: asked_before.flatten(),
                elsewhere: false,
                plugin: session.plugins().provider(queued.provider.target().adapter()).map(|p| crate::run_journal::PluginGrant::of(&p.stamp)),
                request: active.run.job_request(spec.id),
                technique: (node != step).then(|| crate::run_journal::InTechnique { item: active.run.item_of(spec.id) }),
            };
            if let Some(view) = active.jobs.live.get_mut(&spec.id) {
                view.priced = template.is_paid();
            }
            let (runner, key) = (&active.runner.provider, spec.idempotency_key.clone());
            if let Some(handle) = handle {
                runner.restore_target_generation(&queued.provider, key, 0, handle.clone()).map_err(|e| e.message)?;
                active.journal.insert(spec.id, Submitted { handle, ..template.clone() });
                active.journal_changed = true;
            } else if let Some(staged) = staged {
                runner.restore_target_staged(&queued.provider, key, 0, staged.clone()).map_err(|e| e.message)?;
                lock(&active.shared).staging.insert((active.seq, spec.id), Submitted { staged: Some(staged), ..template.clone() });
                active.journal_changed = true;
            }
            lock(&active.templates).insert(spec.id, template);
            active.preparation.register(spec.id, Arc::clone(&active.asset_source), outputs.clone());
            active.runner.provider.register(spec.id, queued);
            if let Some(sent_with) = asked_before
                && !active.runner.provider.sent_earlier(spec.id, &spec.idempotency_key, 0, sent_with)
            {
                active.runner.provider.forget(spec.id);
                return Err(give_up::ANOTHER_KEY.into());
            }
            active.provider_jobs.insert(spec.id);
        }
        JobSpec::Source { node, .. } | JobSpec::Action { node, .. } => {
            let node = active.run.owner(*node);
            active.queued.insert(node);
            active.live.insert(spec.id, node);
            active.jobs.live.insert(spec.id, view(node));
            active.jobs.queue(spec.id, &spec.lane);
            active.actions.see_inputs(work, active.files.store());
            active.runner.sources.register(spec.id, work.clone());
            lock(&active.runner.local).insert(spec.id);
        }
    }
    Ok(())
}

/// Gives `spec`, a job of a card inside technique `node`, a held result that is what it asks for
/// ([`held::Held::lend`]): its result is there at once, nothing is sent and nothing is charged.
/// Whether there was one.
fn take_up(
    session: &Session,
    active: &mut Active,
    held: &Mutex<held::Held>,
    node: NodeId,
    spec: &mut nodecraft_exec::scheduler::JobSpec,
    routes: &[GenerateOutput],
) -> bool {
    let Ok(target) = active.run.binding(spec.id).map(|binding| binding.target().clone()) else { return false };
    let Some(asks) = active.run.job_asks(spec.id).cloned() else { return false };
    let wanted = held::Wanted {
        project: active.project,
        canvas: active.canvas,
        node,
        plugin: session.plugins().provider(target.adapter()).map(|p| crate::run_journal::PluginGrant::of(&p.stamp)),
        target,
        asks,
        item: active.run.item_of(spec.id),
    };
    let mut paid_under = None;
    let run = &mut active.run;
    let taken = lock(held).lend((active.seq, spec.id), &wanted, |key, drawn| {
        let taken = run.job_paid_before(spec.id, key, drawn);
        paid_under = taken.then(|| key.to_owned());
        taken
    });
    let Some(completed) = taken else { return false };
    spec.idempotency_key = paid_under.unwrap_or_default();
    if let Some(view) = active.jobs.live.get_mut(&spec.id) {
        view.provider = Some(wanted.target.adapter().to_owned());
        view.paid_before = true;
    }
    active.preparation.register(spec.id, Arc::clone(&active.asset_source), routes.to_vec());
    let completion = crate::jobs::CompletionDelivery { completed, accounting: CompletionAccounting::NotBudgeted };
    let delivery = assets::Delivery::new(completion, spec.id, &active.preparation.worker());
    lock(&active.mailbox).deliveries.insert(spec.id, delivery);
    lock(&active.runner.paid_before).insert(spec.id);
    active.provider_jobs.insert(spec.id);
    true
}

/// Absorbs one run's messages; returns whether a paid job settled.
fn absorb(
    session: &mut Session,
    active: &mut Active,
    notices: &mut Vec<RunNotice>,
    runtime: &Arc<dyn Runtime>,
    budget: &JobBudget,
    held: &Mutex<held::Held>,
) -> bool {
    // Before the events, so a job that ended this frame is dropped from the journal after.
    note_submitted(active);
    for progress in std::mem::take(&mut active.stops) {
        advance(session, active, progress, notices, runtime, budget, held);
    }
    let (events, rejected, mut reports) = {
        let mut mailbox = lock(&active.mailbox);
        (std::mem::take(&mut mailbox.events), std::mem::take(&mut mailbox.rejected), std::mem::take(&mut mailbox.reports))
    };
    // Before the events, so a job cancelled this frame knows whether the provider had it; again
    // after, so a job that started this frame shows its progress.
    active.jobs.absorb_reports(&mut reports);
    let mut settled = false;
    for (job, reason) in rejected {
        end_without_result(active, job, JobState::Failed { reason: reason.clone(), cause: None });
        unfinished::let_go(active, job);
        settled |= finish(active, job);
        let progress = active.run.job_failed(session.kinds(), job, &reason);
        advance(session, active, progress, notices, runtime, budget, held);
    }
    for event in events {
        let progress = match event {
            Event::Done { job } => {
                let outputs = outputs(session, active, job, held);
                settled |= finish(active, job);
                if let Ok((made, _)) = &outputs {
                    active.jobs.made(job, made);
                }
                active.jobs.end(job, ended(&outputs));
                match outputs {
                    Ok((outputs, usage)) => {
                        if let Some(units) = usage.billable_units {
                            active.run.job_billed(job, units);
                        }
                        if let Some(milliseconds) = usage.execution_ms {
                            active.run.job_execution_ms(job, milliseconds);
                        }
                        active.run.job_done(session.kinds(), job, outputs)
                    }
                    Err(reason) => active.run.job_failed(session.kinds(), job, &reason),
                }
            }
            Event::Failed { job, error } => match unaccounted(active, job, budget) {
                // The provider finished and billed; only writing the charge failed.
                Some(charge) => {
                    let node = active.live.get(&job).copied();
                    let outputs = outputs(session, active, job, held);
                    settled |= finish(active, job);
                    if let Ok((made, _)) = &outputs {
                        active.jobs.made(job, made);
                    }
                    active.jobs.end(job, ended(&outputs));
                    if let Err(reason) = charge {
                        notices.extend(node.map(|node| RunNotice::Unaccounted { canvas: active.canvas, node, reason }));
                        let progress = stop(active);
                        active.stops.push(progress);
                    }
                    match outputs {
                        Ok((outputs, usage)) => {
                            if let Some(units) = usage.billable_units {
                                active.run.job_billed(job, units);
                            }
                            if let Some(milliseconds) = usage.execution_ms {
                                active.run.job_execution_ms(job, milliseconds);
                            }
                            active.run.job_done(session.kinds(), job, outputs)
                        }
                        Err(reason) => active.run.job_failed(session.kinds(), job, &reason),
                    }
                }
                None => {
                    hold_completed(active, job, held, "its result worker ended before recording");
                    let left = unfinished::let_go(active, job);
                    settled |= finish(active, job);
                    end_without_result(active, job, JobState::Failed { reason: error.clone(), cause: None });
                    let reason = match left {
                        Some(left) => crate::run_jobs::with_note(&error, left.note(active.headless)),
                        None => error,
                    };
                    active.run.job_failed(session.kinds(), job, &reason)
                }
            },
            Event::Cancelled { job } => {
                hold_completed(active, job, held, CANCELLED_HELD);
                unfinished::let_go(active, job);
                settled |= finish(active, job);
                end_without_result(active, job, JobState::Cancelled);
                active.run.job_cancelled(session.kinds(), job, CANCELLED)
            }
            Event::Skipped { job, .. } => {
                unfinished::let_go(active, job);
                settled |= finish(active, job);
                if active.cancelled {
                    // Stopped by the run's own cancel, not by a failure.
                    end_without_result(active, job, JobState::Cancelled);
                    active.run.job_cancelled(session.kinds(), job, CANCELLED)
                } else {
                    let reason = format!("{} because an earlier job failed", nodecraft_exec::run::SKIPPED);
                    end_without_result(active, job, JobState::Failed { reason: reason.clone(), cause: None });
                    active.run.job_failed(session.kinds(), job, &reason)
                }
            }
            Event::Started { job, attempt } => {
                active.jobs.started(job, attempt);
                continue;
            }
            Event::Retrying { job, next_attempt, error, .. } => {
                active.jobs.retrying(job, next_attempt, &error);
                continue;
            }
            Event::LaneHeld { lane, held } => {
                active.jobs.lane_held(&lane, held);
                continue;
            }
            Event::Queued { .. } => continue,
        };
        advance(session, active, progress, notices, runtime, budget, held);
        for progress in std::mem::take(&mut active.stops) {
            advance(session, active, progress, notices, runtime, budget, held);
        }
    }
    // A stopped card's attempt that failed was its last: there is no next one to wait for.
    stop_sending(active);
    notices.append(&mut active.cut_short);
    active.jobs.absorb_reports(&mut reports);
    notices.extend(active.jobs.notes.drain(..).map(|(canvas, node, reason)| RunNotice::Partial { canvas, node, reason }));
    let_go_of_ended(active, held);
    // What is still waiting belongs to a step that isn't done: on disk until it is.
    for (job, waiting) in &active.awaiting {
        let key = (active.seq, *job);
        // One that was held already is on disk as that.
        let Some(result) = &waiting.result else { continue };
        if !lock(held).has_spare(key) {
            // The handle of a job that ended is on its way from `finish` to [`RunHost::finished`].
            let handle = active.finished.iter().any(|(finished, _)| finished == job);
            let room = held::Room::of_spare(waiting.paid, handle);
            held::spare(held, key, as_part(&active.id, waiting.step, *job, result.clone()), room);
        }
    }
    if active.run.is_finished() {
        // Dropping the last handle lets the driver drain and return.
        active.handle = None;
    }
    settled
}

/// Ends `job` for the panel, and tells the run when nothing was sent for it: then it is none of the
/// calls its card's result took.
fn end_without_result(active: &mut Active, job: JobId, state: JobState) {
    active.jobs.end(job, state);
    if active.jobs.ended.iter().rev().find(|view| view.key.job == job).is_some_and(|view| !view.sent) {
        active.run.job_not_sent(job);
    }
}

/// Moves the handles the provider issued into the run's journal.
fn note_submitted(active: &mut Active) {
    let submitted = std::mem::take(&mut lock(&active.mailbox).submitted);
    for (job, key, generation, handle) in submitted {
        let Some(template) = lock(&active.templates).get(&job).cloned() else { continue };
        // Followed by its handle from here on, not sent again; its staged copy goes once the
        // handle is saved.
        active.journal.insert(job, Submitted { key, generation, handle, sent_with: None, ..template });
        active.journal_changed = true;
    }
}

/// How a finished job ended for the panel: done, or failed when its outputs couldn't be kept.
fn ended<T>(outputs: &Result<T, String>) -> JobState {
    match outputs {
        Ok(_) => JobState::Done,
        Err(reason) => JobState::Failed { reason: reason.clone(), cause: None },
    }
}

/// For a model job whose output arrived but whose charge failed to write: retries the write once
/// and says whether it took. `None` for every other failure.
fn unaccounted(active: &Active, job: JobId, budget: &JobBudget) -> Option<Result<(), String>> {
    let mut mailbox = lock(&active.mailbox);
    let delivery = mailbox.deliveries.get_mut(&job)?;
    let CompletionAccounting::Failed(failure) = &mut delivery.completion.accounting else { return None };
    let charged = match failure.retry.as_mut() {
        Some(retry) => retry.retry(budget).map_err(|error| format!("the charge couldn't be recorded: {error:?}")),
        None => Err(format!("the charge couldn't be recorded: {}", failure.message)),
    };
    Some(charged)
}

/// Lets go of a job that ended. A model job's reservation is settled (charged as unresolved when
/// it may have been billed, released when it provably wasn't); returns whether it was one.
fn finish(active: &mut Active, job: JobId) -> bool {
    active.preparation.forget(job);
    active.media = active.media.saturating_sub(active.run.work(job).map_or(0, crate::run_cmds::media_of_job));
    active.live.remove(&job);
    lock(&active.templates).remove(&job);
    active.journal_changed |= lock(&active.shared).staging.remove(&(active.seq, job)).is_some();
    if let Some(entry) = active.journal.remove(&job) {
        active.journal_changed = true;
        // Finished, and its step isn't done with its result: the handle stays saved until that is.
        if active.awaiting.contains_key(&job) {
            active.finished.push((job, entry));
        }
    }
    lock(&active.runner.local).remove(&job);
    let provider = active.provider_jobs.contains(&job);
    if provider {
        if !active.runner.provider.was_called(job) {
            active.jobs.never_sent(job);
        }
        active.runner.provider.forget(job);
    }
    provider
}

/// A finished job's outputs and provider-reported usage evidence (#437, #339).
type Finished = (Vec<(String, nodecraft_types::Value)>, nodecraft_providers::Usage);

/// A local job's outputs, taken before `import` runs: one whose import fails still leaves
/// nothing behind in the run's held outputs (#254). A local job costs nothing, so its result
/// is let go with the error.
fn local_outputs(
    sources: &nodecraft_exec::run::Outputs,
    job: JobId,
    import: impl FnOnce() -> Result<(), String>,
) -> Result<Vec<(String, nodecraft_types::Value)>, String> {
    let outputs = take_outputs(sources, job);
    import()?;
    Ok(outputs)
}

/// A finished job's outputs, with any assets it made imported into the project. A model job's
/// result that can't be converted, imported or fitted to its node's ports is held (#369); one
/// that converts waits in `awaiting` until its step is recorded. One its provider cut short is
/// held too, unless the host records those.
fn outputs(session: &mut Session, active: &mut Active, job: JobId, held: &Mutex<held::Held>) -> Result<Finished, String> {
    if !active.provider_jobs.contains(&job) {
        let runner = Arc::clone(&active.runner);
        let outputs = local_outputs(&runner.sources.outputs, job, || {
            active.files.keep_staged(&runner.actions, &runner.seals)?;
            run_files::check_grant(active, job)
        })?;
        active.files.share(session, outputs.iter().map(|(_, value)| value))?;
        return Ok((outputs, nodecraft_providers::Usage::default()));
    }
    let assets::Delivery { completion: mut delivery, prepared, .. } = lock(&active.mailbox).deliveries.remove(&job).ok_or("the model's result went missing")?;
    active.jobs.arrived(job);
    let Some(JobSpec::Generate { node: step, outputs: routes, .. }) = active.run.work(job) else { return Err("the job is not a model call".into()) };
    let step = *step;
    let cut_short = delivery.completed.cut_short.take();
    let partial = cut_short.is_some();
    let template = lock(&active.templates).get(&job).cloned();
    let (converted, notice) = match cut_short {
        Some(reason) if !active.record_cut_short => (Err(reason), None),
        cut_short => {
            let converted = convert(session, &active.run, &mut active.files, job, routes, &delivery.completed, prepared);
            let notice = cut_short.clone().map(|reason| RunNotice::CutShort { canvas: active.canvas, node: active.run.owner(step), reason });
            // Kept with the result: if that ends up held after all, it still says so.
            delivery.completed.cut_short = cut_short;
            (converted, notice)
        }
    };
    if converted.is_ok() {
        active.cut_short.extend(notice);
        if partial {
            active.run.job_cut_short(job);
        }
    }
    let by = (active.seq, job);
    if lock(held).is_lent(by) {
        return match converted {
            Ok(outputs) => {
                active.awaiting.insert(job, Awaiting { step, result: None, paid: false });
                Ok((outputs, delivery.completed.usage))
            }
            Err(reason) => {
                lock(held).give_back(by, Some(&reason));
                Err(format!("{reason}; {}", held_note(active.headless, true)))
            }
        };
    }
    let Some(template) = template else { return converted.map(|outputs| (outputs, delivery.completed.usage)) };
    let sent = sent_key(active, job, &template);
    let kept = |reason: String, completed: Completed| {
        let mut result = completed_result(template.clone(), sent.clone(), reason, completed);
        if partial {
            result.mark_cut_short();
        }
        result
    };
    match converted {
        Ok(outputs) => {
            let usage = delivery.completed.usage;
            // A result with nothing in it is nothing to hold.
            if !outputs.is_empty() {
                active.awaiting.insert(job, Awaiting { step, result: Some(kept(String::new(), delivery.completed)), paid: template.is_paid() });
            }
            Ok((outputs, usage))
        }
        Err(reason) => {
            let mut result = kept(reason.clone(), delivery.completed);
            // What can't be used isn't given to another run.
            result.jobs.iter_mut().for_each(|job| job.asked = None);
            held::hold(held, result);
            Err(format!("{reason}; {}", held_note(active.headless, template.is_paid())))
        }
    }
}

/// The key the provider got for `job`: the one its handle is saved under, or the run's own for a
/// job answered at once.
fn sent_key(active: &Active, job: JobId, template: &Submitted) -> String {
    active.journal.get(&job).unwrap_or(template).sent_key()
}

fn hold_completed(active: &mut Active, job: JobId, held: &Mutex<held::Held>, reason: &str) {
    let Some(delivery) = lock(&active.mailbox).deliveries.remove(&job) else { return };
    active.jobs.arrived(job);
    if lock(held).give_back((active.seq, job), None) {
        return;
    }
    let Some(entry) = lock(&active.templates).get(&job).cloned() else { return };
    let sent = sent_key(active, job, &entry);
    held::hold(held, completed_result(entry, sent, reason.into(), delivery.completion.completed));
}

/// The result of a job that finished, as it is held. For one of a card inside a technique what it asked
/// for is kept with it, so that a later run of the technique takes it up. Not where something of it is
/// missing: a person decides about that.
fn completed_result(entry: Submitted, sent: String, reason: String, completed: Completed) -> held::HeldResult {
    let whole = completed.cut_short.is_none() && completed.notice.is_none();
    let jobs = entry.technique.map(|crate::run_journal::InTechnique { item }| {
        let request = entry.request.clone().filter(|_| whole && entry.is_paid());
        crate::held_store::HeldJob {
            outputs: u32::try_from(completed.outputs.len()).unwrap_or(u32::MAX),
            key: sent.clone(),
            item,
            billable_units: completed.usage.billable_units,
            execution_ms: completed.usage.execution_ms,
            asked: request.map(|request| crate::held_store::HeldAsked { target: entry.target.clone(), plugin: entry.plugin.clone(), request }),
        }
    });
    held::HeldResult {
        jobs: jobs.into_iter().collect(),
        free: !entry.is_paid(),
        project: entry.project,
        canvas: entry.canvas,
        node: entry.node,
        provider: entry.target.adapter().to_owned(),
        model: entry.model,
        reason,
        completed,
        routes: entry.routes,
        recipe: entry.recipe,
        items: Vec::new(),
        part: None,
        sent: vec![sent],
    }
}

/// `result` as the spare of `job`, a part of `step`'s result in run `run`.
fn as_part(run: &str, step: NodeId, job: JobId, result: held::HeldResult) -> held::HeldResult {
    let part = crate::held_store::HeldPart { run: run.to_owned(), step, job: job.0 };
    held::HeldResult { reason: held::INTERRUPTED.into(), part: Some(part), ..result }
}

/// Saves the results that arrived and weren't absorbed yet, when the host quits. They stay in the
/// mailbox: a host pumped again still absorbs them, and lets the saved copies go.
fn spare_delivered(active: &Active, held: &Mutex<held::Held>) {
    let delivered: Vec<(JobId, Completed)> =
        lock(&active.mailbox).deliveries.iter().map(|(job, delivery)| (*job, delivery.completion.completed.clone())).collect();
    for (job, completed) in delivered {
        let Some(JobSpec::Generate { node: step, .. }) = active.run.work(job) else { continue };
        let Some(entry) = lock(&active.templates).get(&job).cloned() else { continue };
        if completed.outputs.is_empty() {
            continue;
        }
        let sent = sent_key(active, job, &entry);
        let room = held::Room::of_spare(entry.is_paid(), active.journal.contains_key(&job));
        held::spare(held, (active.seq, job), as_part(&active.id, *step, job, completed_result(entry, sent, String::new(), completed)), room);
    }
}

/// One step's results.
#[derive(Default)]
struct Taken {
    /// Those this run paid for, as one, and the jobs they came from.
    result: Option<held::HeldResult>,
    jobs: Vec<held::SpareKey>,
    /// The jobs that got what an earlier run paid for, which is still held.
    lent: Vec<held::SpareKey>,
}

/// What is held of a card, for what the card says.
#[derive(Clone, Copy)]
struct Kept {
    /// Some of it was paid for.
    paid: bool,
    /// The card's next run uses all of it.
    reuse: bool,
}

impl Kept {
    fn and(self, other: Option<Self>) -> Self {
        other.map_or(self, |other| Self { paid: self.paid || other.paid, reuse: self.reuse && other.reuse })
    }

    fn note(self, headless: bool) -> &'static str {
        if self.reuse && !headless { "what its cards made before that is held, and running this card again uses it" } else { held_note(headless, self.paid) }
    }
}

/// Holds `results`, one per step, each saying the `reason` for its step; `None` when there were
/// none. What was held before is given back.
fn hold_all(held: &Mutex<held::Held>, results: BTreeMap<NodeId, Taken>, reason: impl Fn(NodeId) -> String) -> Option<Kept> {
    results.into_iter().fold(None, |kept, (step, taken)| hold_taken(held, taken, reason(step)).map(|more| more.and(kept)).or(kept))
}

fn hold_taken(held: &Mutex<held::Held>, taken: Taken, reason: String) -> Option<Kept> {
    let lent = (!taken.lent.is_empty()).then_some(Kept { paid: true, reuse: true });
    for by in taken.lent {
        lock(held).give_back(by, None);
    }
    let Some(result) = taken.result else { return lent };
    let kept = Kept { paid: !result.free, reuse: result.is_reusable() };
    held::hold_spared(held, held::HeldResult { reason, ..result }, taken.jobs);
    Some(kept.and(lent))
}

/// Lets go of `results`, which were recorded, with what was saved of them.
fn used(held: &Mutex<held::Held>, results: BTreeMap<NodeId, Taken>) {
    let mut held = lock(held);
    for taken in results.into_values() {
        held.drop_spares(&taken.jobs);
        held.used_up(&taken.lent);
    }
}

/// Takes the awaiting results of run `seq` that `matches`, one held result per step: one job's
/// result as it came, or several jobs' outputs in job order (placed or discarded, never retried
/// alone).
fn take_by_step(seq: u64, awaiting: &mut BTreeMap<JobId, Awaiting>, matches: impl Fn(JobId, &Awaiting) -> bool) -> BTreeMap<NodeId, Taken> {
    let jobs: Vec<JobId> = awaiting.iter().filter(|(job, a)| matches(**job, a)).map(|(job, _)| *job).collect();
    let mut steps: BTreeMap<NodeId, Taken> = BTreeMap::new();
    for job in jobs {
        let Some(Awaiting { step, result, .. }) = awaiting.remove(&job) else { continue };
        let taken = steps.entry(step).or_default();
        let Some(result) = result else {
            taken.lent.push((seq, job));
            continue;
        };
        taken.jobs.push((seq, job));
        match &mut taken.result {
            Some(merged) => merged.merge(result),
            None => taken.result = Some(result),
        }
    }
    steps
}

/// Holds the awaiting results of `dropped` jobs, one per step.
fn hold_dropped(active: &mut Active, dropped: &[JobId], held: &Mutex<held::Held>) {
    if dropped.is_empty() {
        return;
    }
    let run = &active.run;
    let results = take_by_step(active.seq, &mut active.awaiting, |job, _| dropped.contains(&job));
    hold_all(held, results, |step| if run.is_running(step) { "another job of its item didn't finish" } else { "it finished after its step had ended" }.into());
}

/// Lets go of the awaiting results of steps that ended. An inlined step's results wait until its
/// technique node ends too (#615), because that node's record may still be refused, which holds
/// them. Results whose step or technique node failed without taking them (it reported another
/// step's failure) are held. A recorded technique node used the rest.
fn let_go_of_ended(active: &mut Active, held: &Mutex<held::Held>) {
    let run = &active.run;
    let ended = |step: NodeId| !run.is_running(step) && run.has_ended(run.owner(step));
    for (step, taken) in take_by_step(active.seq, &mut active.awaiting, |_, a| ended(a.step)) {
        let owner = run.owner(step);
        let reason = if run.has_failed(step) {
            "its step failed"
        } else if run.has_failed(owner) && run.is_stopped(owner) {
            "its card was stopped"
        } else if run.has_failed(owner) {
            "its technique failed"
        } else {
            let mut held = lock(held);
            held.drop_spares(&taken.jobs);
            held.used_up(&taken.lent);
            continue;
        };
        hold_taken(held, taken, reason.into());
    }
}

/// Converts a model job's result by `routes`, checks it fits its node's ports, and imports its
/// assets.
fn convert(
    session: &mut Session,
    run: &AuthorizedRun,
    files: &mut run_files::RunFiles,
    job: JobId,
    routes: &[GenerateOutput],
    completed: &Completed,
    prepared: Option<Result<assets::Prepared, String>>,
) -> Result<Vec<(String, nodecraft_types::Value)>, String> {
    let prepared = assets::ready(routes, completed, prepared)?;
    run.admit_outputs(job, prepared.outputs())?;
    files.keep(session, prepared)
}

/// Whether one of `runs` still works on `node`. Such a card gets nothing else meanwhile: the run
/// records its own result.
fn is_going(runs: &[Active], canvas: CanvasId, node: NodeId) -> bool {
    runs.iter().any(|active| active.canvas == canvas && active.order.contains_key(&node) && !active.run.has_ended(node))
}

/// Retries or places the held results asked for since the last pump. A result is let go only
/// once that worked; otherwise it stays held and the failure is reported.
#[allow(clippy::too_many_arguments)]
fn act_on_held(
    session: &mut Session,
    results: &Mutex<held::Held>,
    made: &mut made::Made,
    notices: &mut Vec<RunNotice>,
    runtime: &Arc<dyn Runtime>,
    preparation: &mut assets::Actions,
    busy: &dyn Fn(CanvasId, NodeId) -> bool,
) {
    let pending = lock(results).pending();
    for held in pending {
        let (id, action, result) = (held.id, held.action, Arc::clone(&held.result));
        let (canvas, node) = (result.canvas, result.node);
        let items = result.batch_items();
        if action == HeldAction::Retry && !items.is_empty() && session.document().id() == result.project && busy(canvas, node) {
            continue;
        }
        let routes = match action {
            HeldAction::Place => held::every_modality(),
            HeldAction::Retry | HeldAction::Use => result.routes.clone(),
        };
        let prepared = if session.document().id() == result.project {
            match preparation.poll(id, session.assets(), &routes, Arc::clone(&result), runtime) {
                std::task::Poll::Pending => continue,
                std::task::Poll::Ready(result) => Some(result),
            }
        } else {
            preparation.cancel(id);
            None
        };
        let outcome = match (action, &result.recipe) {
            _ if session.document().id() != result.project => Err("its project isn't open".to_owned()),
            (HeldAction::Retry, _) if !items.is_empty() => {
                land::record_items(session, (canvas, node), &result.routes, &items, &result.sent, &result.completed, prepared).map(Some)
            }
            (HeldAction::Retry, Some(recipe)) => {
                resume::record_prepared(session, (canvas, node), &result.routes, recipe, &result.sent, &result.completed, prepared, !held.quiet).map(Some)
            }
            (HeldAction::Retry, None) => Err("its step needs other jobs' results too".to_owned()),
            (HeldAction::Place, _) => held::place_prepared(session, &result, prepared).map(|()| None),
            // Not asked of the canvas: a run has it.
            (HeldAction::Use, _) => continue,
        };
        if let Ok(Some(generation)) = &outcome {
            made.came((canvas, node), result.sent.first().map(String::as_str), made::Came::Kept, Some(*generation));
        }
        let tried = match &outcome {
            Ok(_) => Ok(()),
            Err(reason) => Err(reason.as_str()),
        };
        let done = lock(results).settle(&held, tried);
        if tried.is_ok() && action == HeldAction::Retry {
            // What the earlier cards of its technique made for it is on the card with it.
            let recipes = result.recipe.iter().chain(result.items.iter().map(|item| &item.recipe));
            let mut results = lock(results);
            recipes.for_each(|recipe| results.recorded_with(result.project, canvas, recipe));
        }
        // The rest of a large batch comes next; what couldn't go on its card by itself is listed.
        if !done || (held.quiet && outcome.is_err()) {
            continue;
        }
        notices.push(match (outcome, action) {
            (Ok(_), HeldAction::Retry) => RunNotice::Recorded { canvas, node },
            (Ok(_), HeldAction::Place | HeldAction::Use) => RunNotice::Placed { canvas, node },
            (Err(reason), _) => {
                let paid = if result.free { "" } else { "paid " };
                RunNotice::Failed { canvas, node, reason: format!("{reason}; the {paid}result is still held"), unsent: false }
            }
        });
    }
}

/// Whether `made` joins the history of `node` without being shown ([`crate::cache::stays`]).
fn beside(session: &Session, canvas: CanvasId, node: NodeId, made: &nodecraft_graph::Generation) -> bool {
    session.document().canvases().get(&canvas).is_some_and(|on| crate::cache::stays(on, session.kinds(), node, made))
}

/// Records one finished step on its card.
fn record(session: &mut Session, files: &run_files::RunFiles, canvas: CanvasId, result: StepResult, card: Option<NodeId>) -> RunNotice {
    let node = result.node;
    if let Err(reason) = files.admit(session, &result.generation) {
        return RunNotice::Failed { canvas, node, reason, unsent: false };
    }
    let mut entry = match card {
        Some(card) => json!({"node": node, "card": card}),
        None => json!({"node": node, "keep": beside(session, canvas, node, &result.generation)}),
    };
    if let Some(entry) = entry.as_object_mut() {
        entry.insert("generation".into(), json!(result.generation));
    }
    let params = json!({"canvas": canvas, "results": [entry]});
    match session.dispatch("run.record", &params) {
        Ok(_) => RunNotice::Recorded { canvas, node },
        Err(error) => RunNotice::Failed { canvas, node, reason: format!("the result could not be saved: {}", error.message), unsent: false },
    }
}
