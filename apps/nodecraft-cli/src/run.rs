//! `run`: runs a project's stale or chosen nodes headlessly and exports what they make.
//!
//! The run is the canvas's own: the engine's `run.quote` prices it and `run.start` takes the
//! quote's token, so the budgets and the consent the app checks are checked here too. A paid or
//! partly priced run starts only with `--yes`; the CLI never asks on a terminal, so a script can't
//! hang on a prompt. Jobs run on a small tokio runtime, as the app's do, and the CLI waits for
//! them. Results are exported with `history.export` and never replace a file; the project file
//! itself is left unchanged.
//!
//! Nothing that was paid for goes with the process while it can be written: a run past its deadline
//! still returns what finished ([`Ran`]), and a paid result that couldn't go on its card is written
//! beside the others ([`keep`]).
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use nodecraft_engine::Session;
use nodecraft_engine::commands::Services;
use nodecraft_engine::jobs::JobBudget;
use nodecraft_engine::run_host::{HeldOutputs, RunHost, RunNotice};
use nodecraft_engine::run_jobs::JobKey;
use nodecraft_engine::spending::SharedSpending;
use nodecraft_engine::spending::record::SpendingRecord;
use nodecraft_exec::cost::{Budgets, UsageLog};
use nodecraft_exec::driver::{Runtime, TaskFuture};
use nodecraft_types::{CanvasId, Error, ErrorKind, Money, NodeId, Value as Output};
use serde_json::{Value, json};

/// How often the CLI collects what the run did.
const PUMP_EVERY: Duration = Duration::from_millis(20);
/// Results of one list output exported at most: several variations of a full batch.
pub const MAX_ITEMS: usize = 4096;
/// Characters of a card's title kept in an exported file's name.
const MAX_TITLE: usize = 40;
/// Numbered names tried for one result when its name is taken (`-2` up to this).
const MAX_TAKEN: usize = 99;

/// The engine's runtime over the CLI's tokio runtime.
struct Tokio {
    handle: tokio::runtime::Handle,
    start: Instant,
}

impl Runtime for Tokio {
    fn spawn(&self, task: TaskFuture<()>) {
        self.handle.spawn(task);
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        // Spawned, so the timer belongs to the runtime whichever thread asks; dropped, it stops.
        let timer = Timer(self.handle.spawn(tokio::time::sleep(Duration::from_millis(ms))));
        Box::pin(async move {
            let mut timer = timer;
            let _ = (&mut timer.0).await;
        })
    }
    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// A sleep's timer task, aborted when the sleep is dropped unfinished.
struct Timer(tokio::task::JoinHandle<()>);
impl Drop for Timer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Steps whose results lack something are still recorded; each says what is missing from it, after
/// why its charge couldn't be recorded, if that failed.
fn tell_partial(steps: &mut [Value], partial: &[(NodeId, String)]) {
    for (node, reason) in partial {
        for step in steps.iter_mut().filter(|step| step["node"] == json!(node) && matches!(step["status"].as_str(), Some("recorded" | "unaccounted"))) {
            step["reason"] = match step["reason"].as_str() {
                Some(said) => json!(format!("{said}; {reason}")),
                None => json!(reason),
            };
        }
    }
}

/// What the person running the CLI agreed to spend.
#[derive(Clone, Copy, Debug, Default)]
pub struct Consent {
    /// `--yes`: a priced, partly priced or unpriced run may start.
    pub spend: bool,
}

/// What runs have spent and may spend. Runners given the same one are held to its budgets
/// together: `serve` keeps one for its lifetime (#635).
#[derive(Clone, Default)]
pub struct Spend {
    pub log: Arc<Mutex<UsageLog>>,
    pub budgets: Arc<Mutex<Budgets>>,
    /// What this computer's NodeCraft programs spend together, and the caps saved for all of them
    /// (#1239). `None` counts this program alone.
    record: Option<Arc<SpendingRecord>>,
    /// The saved caps can't even be looked for, so nothing that costs money may run.
    homeless: bool,
}

/// NodeCraft's settings folder, or why it can't be known which caps are saved in it.
fn settings_folder() -> Result<PathBuf, Error> {
    nodecraft_engine::settings::settings_dir().ok_or_else(|| {
        Error::new(
            ErrorKind::Budget,
            "NodeCraft's settings folder can't be found, so it isn't known which spending caps are saved; set NODECRAFT_CONFIG_DIR, or pass `--ignore-budgets` to run without them",
        )
    })
}

impl Spend {
    /// Spending held to the caps saved in the app's Budgets, together with every other NodeCraft
    /// program on this computer, and written down for them. `ignore` is `--ignore-budgets`: the
    /// saved caps aren't applied, and what is spent is written down all the same.
    pub fn saved(ignore: bool) -> Result<Self, Error> {
        match settings_folder() {
            Ok(dir) => Self::in_folder(&dir, ignore),
            Err(_) => Ok(Self { homeless: !ignore, ..Self::default() }),
        }
    }

    /// [`Self::saved`] in the settings folder `dir`.
    pub fn in_folder(dir: &Path, ignore: bool) -> Result<Self, Error> {
        Ok(Self { record: Some(Arc::new(SpendingRecord::guest(dir, !ignore)?)), ..Self::default() })
    }

    /// Caps what this launch may spend (`--max-total`), beside the saved caps.
    pub fn cap_launch(&self, most: Money) {
        self.budgets.lock().unwrap_or_else(PoisonError::into_inner).launch = Some(most);
    }

    /// Refuses a run that costs something, or may, while the saved caps can't be read.
    pub fn check_caps(&self, quote: &Value) -> Result<(), Error> {
        if !costs(quote) {
            return Ok(());
        }
        if self.homeless {
            return settings_folder().map(|_| ());
        }
        let Some(record) = &self.record else { return Ok(()) };
        record
            .caps(&Budgets::default())
            .map(|_| ())
            .map_err(|error| Error::new(error.kind, format!("{}; repair that file, or pass `--ignore-budgets` to run without them", error.message)))
    }

    /// Says on stderr, once, that spending couldn't be written down, or what others did couldn't be read.
    fn tell_trouble(&self) {
        if let Some(problem) = self.record.as_ref().and_then(|record| record.take_trouble()) {
            let _ = writeln!(
                std::io::stderr(),
                "warning: {problem}. NodeCraft's programs on this computer may not count what each other spent, or say what may be charged again"
            );
        }
    }
}

/// Whether `quote` costs money, or may: its price isn't fully known.
fn costs(quote: &Value) -> bool {
    let charged = quote["totals"].as_object().into_iter().flatten().any(|(_, total)| total["micros"].as_u64() != Some(0));
    charged || quote["complete"] != true || quote["steps"].as_array().into_iter().flatten().any(|step| step["unpriced"].is_string())
}

/// Checks what `session` quotes against the saved caps and what every program spent, changing
/// nothing: for `quote`, which runs nothing. What earlier runs may have been charged for without a result is
/// told in the quote too. Says on stderr why it can't, if so.
pub fn show_caps(session: &mut Session) {
    show_caps_in(session, settings_folder());
}

/// [`show_caps`] with the settings folder given.
pub fn show_caps_in(session: &mut Session, folder: Result<PathBuf, Error>) {
    match folder.as_ref().map(|dir| SpendingRecord::look_back(dir)) {
        Ok(Ok(last_runs)) => last_runs.show(session),
        Ok(Err(error)) => {
            let _ = writeln!(std::io::stderr(), "warning: it isn't known whether an earlier run may already have been charged: {}", error.message);
        }
        // Said below.
        Err(_) => {}
    }
    let caps = folder.and_then(|dir| Ok((nodecraft_engine::settings::budgets_at(&dir)?.budgets(), SpendingRecord::look(&dir))));
    match caps {
        Ok((budgets, spent)) => {
            match spent {
                Ok(spent) => drop(session.swap_resource(Some(spent))),
                Err(error) if budgets.counts_everywhere() => {
                    let _ = writeln!(std::io::stderr(), "warning: a run would be refused: {}", error.message);
                }
                Err(_) => {}
            }
            session.swap_resource(Some(nodecraft_engine::run_cmds::BudgetState { budgets, spent: Default::default() }));
        }
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "warning: a run that costs money would be refused: {}", error.message);
        }
    }
}

/// Once a run's deadline passes and it is cancelled, how long its jobs are given to stop.
pub const CANCEL_GRACE: Duration = Duration::from_secs(30);

/// Why a run past its deadline didn't end as asked.
pub const TIMED_OUT: &str =
    "the run took longer than it may and was cancelled; what finished is kept, and jobs a provider had already accepted may still be charged";

/// What a run did.
pub struct Ran {
    /// Each step's outcome: `node`, `status` and why. `unfinished` means its job wouldn't stop in
    /// time, so the provider may still finish it and charge for it.
    pub steps: Vec<Value>,
    /// Paid results that couldn't go on their cards, for [`keep`].
    pub held: Vec<HeldOutputs>,
    /// Its deadline passed before everything was done.
    pub timed_out: bool,
}

impl Ran {
    /// The cards with a result: one whose charge couldn't be recorded has its result all the
    /// same, and a reused one was given it.
    pub fn made(&self) -> Vec<NodeId> {
        let kept = self.steps.iter().filter(|step| matches!(step["status"].as_str(), Some("recorded" | "unaccounted" | "reused")));
        kept.filter_map(|step| step["node"].as_str()?.parse().ok()).collect::<BTreeSet<NodeId>>().into_iter().collect()
    }

    /// How it went, with `results` exported: `done`; `timed_out`; `partial` when something was
    /// made but not everything, or not everything is where it belongs; or `failed`.
    pub fn status(&self, results: &[Value]) -> &'static str {
        if self.timed_out {
            "timed_out"
        } else if self.held.is_empty() && self.all_recorded() && !results.iter().any(|result| result["status"] == "failed") {
            "done"
        } else if self.held.is_empty() && self.made().is_empty() {
            "failed"
        } else {
            "partial"
        }
    }

    fn all_recorded(&self) -> bool {
        self.steps.iter().all(|step| matches!(step["status"].as_str(), Some("recorded" | "reused")))
    }
}

/// The run host and the runtime its jobs run on.
pub struct Runner {
    host: RunHost,
    spend: Spend,
    tokio: Option<tokio::runtime::Runtime>,
    /// Told how much of a sound has arrived while it streams (#1070).
    progress: Option<Progress>,
    /// [`CANCEL_GRACE`], unless a test can't wait that long.
    grace: Duration,
}

/// Where a runner says how much of a sound has arrived: one line at a time.
pub type Progress = Box<dyn FnMut(&str) + Send>;

/// The least time between two progress lines about one job.
const PROGRESS_EVERY: Duration = Duration::from_secs(1);

impl Runner {
    /// A runner whose commands are registered in `services`; give them to the session, then
    /// [`Self::install`] it.
    pub fn new(services: &mut Services, session_id: String) -> Result<Self, Error> {
        Self::with_runs(services, session_id, true, Spend::default())
    }

    /// [`Self::new`], asking providers that can for the sound so far while it arrives (#1070),
    /// as the apps do to play it, and telling `progress` how much has come, at most once a
    /// second a job. The previews are bounded by the provider's own stream limits.
    pub fn with_progress(services: &mut Services, session_id: String, spend: &Spend, progress: Progress) -> Result<Self, Error> {
        let mut runner = Self::build(session_id, spend.clone(), true)?;
        runner.register(services, true)?;
        runner.progress = Some(progress);
        Ok(runner)
    }

    /// A runner held to `spend`'s budgets, together with every other runner given it.
    pub fn with_spend(services: &mut Services, session_id: String, spend: &Spend) -> Result<Self, Error> {
        Self::with_runs(services, session_id, true, spend.clone())
    }

    /// A host that can ask prices but cannot submit paid work (standalone MCP and `quote`).
    pub fn estimates_only(services: &mut Services, session_id: String) -> Result<Self, Error> {
        Self::with_runs(services, session_id, false, Spend::default())
    }

    fn with_runs(services: &mut Services, session_id: String, runs: bool, spend: Spend) -> Result<Self, Error> {
        let runner = Self::build(session_id, spend, false)?;
        runner.register(services, runs)?;
        Ok(runner)
    }

    fn register(&self, services: &mut Services, runs: bool) -> Result<(), Error> {
        if runs {
            self.host.register(services)?;
            self.host.register_ownership(services)?;
            self.host.register_resolution(services)?;
        }
        self.host.register_estimates(services)
    }

    fn build(session_id: String, spend: Spend, previews: bool) -> Result<Self, Error> {
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("nodecraft-runs")
            .enable_all()
            .build()
            .map_err(|e| Error::new(ErrorKind::Unsupported, format!("can't start the run threads: {e}")))?;
        let runtime = Arc::new(Tokio { handle: tokio.handle().clone(), start: Instant::now() });
        let budget = JobBudget {
            log: Arc::clone(&spend.log),
            budgets: Arc::clone(&spend.budgets),
            session: session_id,
            wall_clock_ms: Arc::new(|| {
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            }),
        };
        // Held results end with the CLI, so one cut short is kept with the others and said to be.
        let mut host = RunHost::new(runtime, budget).with_previews(previews).headless().with_cut_short_recorded();
        if let Some(record) = &spend.record {
            host.share_spending(Arc::<SpendingRecord>::clone(record));
        }
        Ok(Self { host, spend, tokio: Some(tokio), progress: None, grace: CANCEL_GRACE })
    }

    /// Says on stderr, before anything is sent, what a run at `quote` pays for a second time, and what isn't
    /// known of that. A report comes only when it is over.
    pub fn warn(&self, quote: &Value) {
        self.spend.tell_trouble();
        if let Some(again) = crate::quote::pays_again(quote) {
            let _ = writeln!(std::io::stderr(), "warning: {again}");
        }
    }

    /// Dispatches the shared estimate command and waits for its own terminal host notice.
    /// The engine finishes partial answers after 60 seconds; the outer deadline also bounds a
    /// broken host. No run is started, no consent is accepted, and no generation is submitted.
    pub fn estimate(&mut self, session: &mut Session, params: &Value) -> Result<Value, Error> {
        crate::estimates::guarded(|| self.estimate_inner(session, params))
    }

    fn estimate_inner(&mut self, session: &mut Session, params: &Value) -> Result<Value, Error> {
        if self.host.is_busy() {
            return Err(Error::new(ErrorKind::Busy, "finish the active run before asking for provider prices"));
        }
        let accepted = session.dispatch("run.estimate", params)?;
        let request = accepted.get("request").and_then(Value::as_u64).ok_or_else(|| Error::new(ErrorKind::Internal, "the estimate returned no request id"))?;
        Ok(self.wait_estimate(session, request, Duration::from_secs(62)))
    }

    fn wait_estimate(&mut self, session: &mut Session, request: u64, timeout: Duration) -> Value {
        let started = Instant::now();
        loop {
            for notice in self.host.pump(session) {
                match notice {
                    RunNotice::Estimated { request: done, canvas, quoted, unquoted } if done == request => {
                        return json!({"accepted": true, "request": request, "status": "estimated", "canvas": canvas, "quoted": quoted, "unquoted": unquoted});
                    }
                    RunNotice::NotEstimated { request: done, reason } if done == request => {
                        return json!({"accepted": true, "request": request, "status": "not_estimated", "reason": reason});
                    }
                    _ => {}
                }
            }
            if started.elapsed() >= timeout {
                return json!({"accepted": true, "request": request, "status": "not_estimated", "reason": "the price request did not finish within the headless wait limit"});
            }
            std::thread::sleep(PUMP_EVERY);
        }
    }

    /// Refreshes estimates/expiry for a headless host that has no background frame pump.
    pub fn refresh_estimates(&mut self, session: &mut Session) {
        let _ = self.host.pump(session);
    }

    /// Deterministic clock injection for the idle-MCP expiry contract; no real waiting or keys.
    #[cfg(test)]
    pub(crate) fn test_estimates(services: &mut Services, runtime: Arc<dyn Runtime>) -> Result<Self, Error> {
        let host = RunHost::new(
            runtime,
            JobBudget {
                log: Arc::new(Mutex::new(UsageLog::default())),
                budgets: Arc::new(Mutex::new(Budgets::default())),
                session: "clock-fixture".into(),
                wall_clock_ms: Arc::new(|| 0),
            },
        );
        host.register_estimates(services)?;
        Ok(Self { host, spend: Spend::default(), tokio: None, progress: None, grace: CANCEL_GRACE })
    }

    /// Hands the run host's budget state to `session`; call after the providers are routed.
    pub fn install(&self, session: &mut Session) {
        self.host.install(session);
    }

    /// Gives jobs `grace` to stop once the deadline passed, instead of [`CANCEL_GRACE`].
    pub fn with_grace(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    /// Fresh command services for another isolated row, on this runner's budget/runtime.
    pub fn services(&self) -> Result<Services, Error> {
        let mut services = Services::default();
        self.host.register(&mut services)?;
        self.host.register_ownership(&mut services)?;
        self.host.register_resolution(&mut services)?;
        self.host.register_estimates(&mut services)?;
        Ok(services)
    }

    pub fn key_test_host(&self, http: Arc<dyn nodecraft_providers::Http>) -> Result<nodecraft_engine::key_test::KeyTestHost, Error> {
        let runtime = self.tokio.as_ref().ok_or_else(|| Error::new(ErrorKind::Unsupported, "provider checks need the CLI runtime"))?;
        let providers: nodecraft_engine::key_test::ProviderSettingsSource = Arc::new(|| vec![nodecraft_engine::settings::peek().providers]);
        Ok(nodecraft_engine::key_test::KeyTestHost {
            runtime: Arc::new(Tokio { handle: runtime.handle().clone(), start: Instant::now() }),
            http,
            providers: Some(providers),
        })
    }

    /// Runs `targets` with their stale upstream (every stale card when empty) once `quote`'s
    /// price is agreed to, and waits until the run ends. Returns each step's outcome; a step whose
    /// provider cut its result short is listed as `recorded` and again as `cut_short`.
    #[cfg(test)]
    pub fn run(&mut self, session: &mut Session, canvas: CanvasId, targets: &[NodeId], quote: &Value, consent: Consent) -> Result<Vec<Value>, Error> {
        self.run_within(session, canvas, targets, quote, consent, None).map(|ran| ran.steps)
    }

    /// Runs `targets` with their stale upstream (every stale card when empty) once `quote`'s
    /// price is agreed to, and waits until the run ends. Once `deadline` passes it is cancelled
    /// and its jobs are given [`CANCEL_GRACE`] to stop; what had finished is returned all the
    /// same. An error means nothing was run.
    ///
    /// A runner whose run didn't stop in time is done: it follows and sends nothing more, so the
    /// next run needs another, on the same [`Spend`].
    pub fn run_within(
        &mut self,
        session: &mut Session,
        canvas: CanvasId,
        targets: &[NodeId],
        quote: &Value,
        consent: Consent,
        deadline: Option<Instant>,
    ) -> Result<Ran, Error> {
        let accept = accept(quote, consent)?;
        self.spend.check_caps(quote)?;
        let params = if targets.is_empty() {
            json!({"canvas": canvas, "mode": "all_stale", "accept": accept})
        } else {
            json!({"canvas": canvas, "mode": "with_upstream", "nodes": targets, "accept": accept})
        };
        let started = session.dispatch("run.start", &params)?;
        // Nodes given a result already made for the same inputs (#91) don't run.
        let mut steps: Vec<Value> =
            started.get("reused").and_then(Value::as_array).into_iter().flatten().map(|node| json!({"node": node, "status": "reused"})).collect();
        let mut partial: Vec<(NodeId, String)> = Vec::new();
        let mut finished = false;
        let mut cancelled: Option<Instant> = None;
        let mut told: BTreeMap<JobKey, (usize, Instant)> = BTreeMap::new();
        loop {
            for notice in self.host.pump(session) {
                match notice {
                    // Estimates were awaited before this run; only manual placement raises `Placed`.
                    RunNotice::Started { .. }
                    | RunNotice::Unsaved { .. }
                    | RunNotice::Placed { .. }
                    | RunNotice::Estimated { .. }
                    | RunNotice::NotEstimated { .. } => {}
                    RunNotice::Recorded { node, .. } => steps.push(json!({"node": node, "status": "recorded"})),
                    RunNotice::Partial { node, reason, .. } => partial.push((node, reason)),
                    RunNotice::Failed { node, reason, .. } => steps.push(json!({"node": node, "status": "failed", "reason": reason})),
                    RunNotice::CutShort { node, reason, .. } => steps.push(json!({"node": node, "status": "cut_short", "reason": reason})),
                    RunNotice::Cancelled { node, .. } | RunNotice::Stopped { node, .. } => steps.push(json!({"node": node, "status": "cancelled"})),
                    RunNotice::Unaccounted { node, reason, .. } => steps.push(json!({"node": node, "status": "unaccounted", "reason": reason})),
                    // Cancelling at the deadline refuses a run still waiting to start.
                    RunNotice::Refused { .. } if cancelled.is_some() => return Ok(self.ended(steps, &partial, true)),
                    RunNotice::Refused { reason } => return Err(Error::new(ErrorKind::Conflict, format!("the run didn't start: {reason}"))),
                    // The rest of this batch is still read, so no outcome is lost.
                    RunNotice::Finished { canvas: done } => finished |= done == canvas,
                }
            }
            if finished || !self.host.is_busy() {
                let mut ran = self.ended(steps, &partial, false);
                // Everything may have finished all the same, cancelled too late.
                ran.timed_out = cancelled.is_some() && (ran.steps.is_empty() || !ran.all_recorded());
                return Ok(ran);
            }
            self.tell_progress(canvas, &mut told);
            let now = Instant::now();
            match (deadline, cancelled) {
                (Some(deadline), None) if now >= deadline => {
                    self.host.cancel_all();
                    cancelled = Some(now);
                }
                (_, Some(at)) if now.saturating_duration_since(at) >= self.grace => {
                    let reason = "it didn't stop in time; the provider may still finish it and charge for it";
                    steps.extend(self.host.stop_following().into_iter().map(|(_, node)| json!({"node": node, "status": "unfinished", "reason": reason})));
                    return Ok(self.ended(steps, &partial, true));
                }
                _ => {}
            }
            std::thread::sleep(PUMP_EVERY);
        }
    }
}

impl Runner {
    /// What the run did, with the paid results it couldn't put on their cards: the host lets go of
    /// them, so they never stop a later run.
    fn ended(&mut self, mut steps: Vec<Value>, partial: &[(NodeId, String)], timed_out: bool) -> Ran {
        tell_partial(&mut steps, partial);
        let held = self.host.held_outputs();
        for result in &held {
            self.host.let_go_held(result.id);
        }
        Ran { steps, held, timed_out }
    }

    /// Says how much of each sound on `canvas` has arrived, when it grew and the job wasn't
    /// told about in the last [`PROGRESS_EVERY`]. `told` holds what each job was last told.
    fn tell_progress(&mut self, canvas: CanvasId, told: &mut BTreeMap<JobKey, (usize, Instant)>) {
        let Some(progress) = &mut self.progress else { return };
        let now = Instant::now();
        for job in self.host.jobs() {
            let Some(preview) = job.preview.as_ref().filter(|_| job.canvas == canvas) else { continue };
            let arrived = preview.bytes.len();
            if due(told.get(&job.key).copied(), arrived, now) {
                told.insert(job.key, (arrived, now));
                progress(&format!("{}: {} KiB of sound so far", job.node, arrived / 1024));
            }
        }
    }
}

/// Whether a job last told `told` (bytes, when) should be told it now has `arrived` bytes: the
/// first time, and then only once it grew and [`PROGRESS_EVERY`] passed.
fn due(told: Option<(usize, Instant)>, arrived: usize, now: Instant) -> bool {
    told.is_none_or(|(last, at)| arrived > last && now.saturating_duration_since(at) >= PROGRESS_EVERY)
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.host.shut_down();
        if let Some(tokio) = self.tokio.take() {
            tokio.shutdown_timeout(Duration::from_secs(1));
        }
        self.spend.tell_trouble();
    }
}

/// The `accept` a quote takes, or why it can't be accepted as given.
fn accept(quote: &Value, consent: Consent) -> Result<Value, Error> {
    let refused = |message: String| Error::new(ErrorKind::Budget, message);
    let token = quote["token"].as_str().ok_or_else(|| Error::new(ErrorKind::Internal, "the quote has no token"))?;
    if quote["allowed"].as_bool() != Some(true) {
        let mut reasons: Vec<&str> =
            ["blocked", "blocks"].iter().flat_map(|key| quote[*key].as_array().into_iter().flatten()).filter_map(Value::as_str).collect();
        // Only a full project is in the way: no budget can help.
        let kind = if reasons.is_empty() && quote["no_room"].is_string() { ErrorKind::Conflict } else { ErrorKind::Budget };
        reasons.extend(quote["no_room"].as_str());
        return Err(Error::new(kind, format!("the run isn't allowed: {}", reasons.join("; "))));
    }
    let steps = quote["steps"].as_array().map_or(&[][..], Vec::as_slice);
    if quote["steps_total"].as_u64().is_some_and(|total| u64::try_from(steps.len()).is_ok_and(|n| n != total)) {
        return Err(refused("the run has more steps than its quote lists; run fewer nodes with `--node`".into()));
    }
    let mut amounts = serde_json::Map::new();
    let mut charged = false;
    for (code, total) in quote["totals"].as_object().into_iter().flatten() {
        let micros = total["micros"].as_u64().ok_or_else(|| Error::new(ErrorKind::Internal, "the quote's total is unreadable"))?;
        charged |= micros > 0;
        amounts.insert(code.clone(), json!(micros));
    }
    let mut unpriced = 0u64;
    for step in steps.iter().filter(|step| step["unpriced"].is_string()) {
        // A step whose job count is unknown counts as one job, as it does for its price.
        unpriced = unpriced.saturating_add(step["jobs"].as_u64().unwrap_or(1));
    }
    let complete = quote["complete"].as_bool() == Some(true);
    if (charged || !complete || unpriced > 0) && !consent.spend {
        return Err(refused("the run costs money or its price isn't fully known; check `quote`, then pass `--yes` to run it".into()));
    }
    let mut accept = json!({"token": token, "amounts": amounts});
    if !complete {
        accept["partial"] = json!(true);
    }
    if unpriced > 0 {
        accept["unpriced_jobs"] = json!(unpriced);
    }
    Ok(accept)
}

pub fn check_consent(quote: &Value, consent: Consent) -> Result<(), Error> {
    accept(quote, consent).map(|_| ())
}

/// The `--out` folder, resolved; checked before anything runs, so a typo costs nothing.
pub fn out_folder(out: &Path) -> Result<PathBuf, Error> {
    let out = std::fs::canonicalize(out).map_err(|_| Error::new(ErrorKind::NotFound, "the `--out` folder doesn't exist"))?;
    if !out.is_dir() {
        return Err(Error::new(ErrorKind::InvalidInput, "`--out` must be a folder"));
    }
    Ok(out)
}

/// Exports the active media results of `nodes` into the folder `out` (from [`out_folder`]),
/// never replacing a file: a taken name gets a number. Returns each file written or why it
/// wasn't, and the text results, which have no file. One failed file doesn't stop the rest.
pub fn export(session: &mut Session, canvas: CanvasId, nodes: &[NodeId], out: &Path) -> Result<Vec<Value>, Error> {
    let graph = session.document().canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "no such canvas"))?;
    let mut planned = Vec::new();
    let mut texts = Vec::new();
    for id in nodes {
        let Some(node) = graph.nodes().get(id) else { continue };
        let Some(generation) = node.active.and_then(|active| node.history.iter().find(|g| g.id == active)) else { continue };
        // A result recorded for another port layout can't be matched to its ports.
        if node.outputs.len() != generation.outputs.len() {
            continue;
        }
        let stem = stem(&node.title, &node.kind, *id);
        for (port, value) in node.outputs.iter().zip(&generation.outputs) {
            match value {
                Output::Media(asset) => {
                    planned.push((*id, generation.id, port.name.clone(), None, name(&stem, &port.name, None), extension(asset.mime.essence())))
                }
                Output::List(items) => {
                    let media: Vec<_> = nodecraft_engine::history_cmds::list_items(items, !generation.items.is_empty()).enumerate().take(MAX_ITEMS).collect();
                    for (item, value) in media {
                        if let Output::Media(asset) = value {
                            planned.push((
                                *id,
                                generation.id,
                                port.name.clone(),
                                Some(item),
                                name(&stem, &port.name, Some(item)),
                                extension(asset.mime.essence()),
                            ));
                        }
                    }
                }
                Output::Text(text) => texts.push(json!({"node": id, "port": port.name, "text": text})),
                _ => {}
            }
        }
    }
    let mut written = Vec::new();
    for (node, generation, port, item, name, extension) in planned {
        let mut params = json!({"canvas": canvas, "id": node, "generation": generation, "port": port, "overwrite": false});
        if let Some(item) = item {
            params["item"] = json!(item);
        }
        let mut outcome = Err(Error::new(ErrorKind::Conflict, "every name for this result is taken"));
        for taken in 1..=MAX_TAKEN {
            let numbered = if taken == 1 { String::new() } else { format!("-{taken}") };
            let path = out.join(format!("{name}{numbered}.{extension}"));
            params["path"] = json!(path);
            match session.dispatch("history.export", &params) {
                Err(error) if error.kind == ErrorKind::Conflict => continue,
                done => {
                    outcome = done.map(|done| (path, done));
                    break;
                }
            }
        }
        written.push(match outcome {
            Ok((path, done)) => {
                let mut result = json!({"node": node, "port": port, "item": item, "path": path, "bytes": done["bytes"]});
                if let Some(old) = done.get("old_recipe").filter(|old| !old.is_null()) {
                    result["old_recipe"] = old.clone();
                }
                result
            }
            Err(error) => json!({"node": node, "port": port, "item": item, "status": "failed", "reason": error.message}),
        });
    }
    written.extend(texts);
    Ok(written)
}

/// Keeps the results that couldn't go on their cards: writes each output to a file of its own
/// in `out`, never replacing one, and says why it isn't on its card. Texts and links are in the
/// report as well. Without a folder there is nowhere to put a file, which the report says.
pub fn keep(session: &Session, canvas: CanvasId, held: &[HeldOutputs], out: Option<&Path>) -> Vec<Value> {
    use nodecraft_providers::Output as Made;
    let graph = session.document().canvases().get(&canvas);
    let mut numbers: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut kept = Vec::new();
    for result in held {
        let stem = match graph.and_then(|graph| graph.nodes().get(&result.node)) {
            Some(node) => stem(&node.title, &node.kind, result.node),
            None => stem("", "card", result.node),
        };
        let mut outputs = Vec::new();
        for output in &result.outputs {
            let number = numbers.entry(result.node).or_default();
            *number = number.saturating_add(1);
            let (mut entry, extension, bytes): (Value, &str, &[u8]) = match output {
                Made::Text(text) => (json!({"text": text}), "txt", text.as_bytes()),
                Made::Url { url, mime } => (json!({"url": url, "mime": mime}), "url.txt", url.as_bytes()),
                Made::Bytes { mime, bytes } => (json!({"mime": mime}), extension(essence(mime)), bytes),
            };
            match out.map(|out| write_new(out, &format!("{stem}-held-{number}"), extension, bytes)) {
                Some(Ok(path)) => {
                    entry["path"] = json!(path);
                    entry["bytes"] = json!(bytes.len());
                }
                Some(Err(error)) => {
                    entry["status"] = json!("failed");
                    entry["reason"] = json!(error.message);
                }
                None if matches!(output, Made::Bytes { .. }) => {
                    entry["status"] = json!("not_kept");
                    entry["reason"] = json!("there was nowhere to write it; give `--out <folder>` to keep files");
                }
                None => {}
            }
            outputs.push(entry);
        }
        kept.push(
            json!({"node": result.node, "provider": result.provider, "model": result.model, "reason": result.reason, "paid": result.paid, "outputs": outputs}),
        );
    }
    kept
}

/// A media type without its parameters.
fn essence(mime: &str) -> &str {
    mime.split(';').next().unwrap_or(mime).trim()
}

/// Writes `bytes` to a new file in `out` called `name`, numbered if that is taken.
fn write_new(out: &Path, name: &str, extension: &str, bytes: &[u8]) -> Result<PathBuf, Error> {
    let failed = |error: std::io::Error| Error::new(ErrorKind::Internal, format!("the file couldn't be written: {}", error.kind()));
    for taken in 1..=MAX_TAKEN {
        let numbered = if taken == 1 { String::new() } else { format!("-{taken}") };
        let path = out.join(format!("{name}{numbered}.{extension}"));
        let mut file = match std::fs::File::create_new(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(failed(error)),
        };
        if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            drop(file);
            // Half a file would look like a result.
            let _ = std::fs::remove_file(&path);
            return Err(failed(error));
        }
        return Ok(path);
    }
    Err(Error::new(ErrorKind::Conflict, "every name for this result is taken"))
}

/// A file name's start for a card: its title (or kind) made safe, and its id's first characters
/// so two cards with one title don't collide.
fn stem(title: &str, kind: &str, id: NodeId) -> String {
    let named = if title.trim().is_empty() { kind } else { title };
    let id = id.to_string();
    format!("{}-{}", slug(named), id.get(..8).unwrap_or(&id))
}

/// `text`'s ASCII letters and digits, lowercased, with each other run as one `-`.
fn slug(text: &str) -> String {
    let mut safe = String::new();
    for c in text.chars().take(MAX_TITLE) {
        if c.is_ascii_alphanumeric() {
            safe.push(c.to_ascii_lowercase());
        } else if !safe.ends_with('-') {
            safe.push('-');
        }
    }
    safe.trim_matches('-').to_owned()
}

/// A result's file name, less its extension and any number added when it is taken.
fn name(stem: &str, port: &str, item: Option<usize>) -> String {
    let port = slug(port);
    let port = if port.is_empty() { "out".to_owned() } else { port };
    let item = item.map(|item| format!("-{}", item.saturating_add(1))).unwrap_or_default();
    format!("{stem}-{port}{item}")
}

/// The usual extension of a result of type `mime`.
fn extension(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "video/quicktime" => "mov",
        "audio/mpeg" => "mp3",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "model/gltf-binary" => "glb",
        "model/gltf+json" => "gltf",
        "model/obj" => "obj",
        "application/pdf" => "pdf",
        _ => "bin",
    }
}

/// What a run did, in words.
pub fn report_text(report: &Value) -> String {
    let mut out = String::new();
    for step in report["steps"].as_array().into_iter().flatten() {
        let node = step["node"].as_str().unwrap_or_default();
        match step["reason"].as_str() {
            Some(reason) => out.push_str(&format!("{node}: {}: {reason}\n", step["status"].as_str().unwrap_or_default())),
            None => out.push_str(&format!("{node}: {}\n", step["status"].as_str().unwrap_or_default())),
        }
    }
    for result in report["results"].as_array().into_iter().flatten() {
        if let Some(path) = result["path"].as_str() {
            out.push_str(&format!("wrote {path}\n"));
            if result["old_recipe"] == "left" {
                out.push_str("  a recipe file with this name was already there; it may describe another image\n");
            }
        } else if let Some(reason) = result["reason"].as_str() {
            out.push_str(&format!("{}: not exported: {reason}\n", result["node"].as_str().unwrap_or_default()));
        } else if let Some(text) = result["text"].as_str() {
            out.push_str(&format!("{}:\n{text}\n", result["node"].as_str().unwrap_or_default()));
        }
    }
    for held in report["held"].as_array().into_iter().flatten() {
        let node = held["node"].as_str().unwrap_or_default();
        let paid = if held["paid"] == false { "" } else { "paid " };
        out.push_str(&format!("{node}: a {paid}result isn't on its card: {}\n", held["reason"].as_str().unwrap_or_default()));
        for output in held["outputs"].as_array().into_iter().flatten() {
            if let Some(path) = output["path"].as_str() {
                out.push_str(&format!("wrote {path}\n"));
                continue;
            }
            if let Some(reason) = output["reason"].as_str() {
                out.push_str(&format!("{node}: not kept: {reason}\n"));
            }
            for key in ["text", "url"] {
                if let Some(text) = output[key].as_str() {
                    out.push_str(&format!("{node}:\n{text}\n"));
                }
            }
        }
    }
    match report["status"].as_str() {
        Some("timed_out") => out.push_str(&format!("Timed out: {TIMED_OUT}.\n")),
        Some("partial") => out.push_str("Only part of the run finished; see above.\n"),
        _ => {}
    }
    if out.is_empty() {
        out.push_str("Nothing needed running.\n");
    }
    format!("{}{}", crate::estimates::summary(&report["estimate"]), out)
}

#[cfg(test)]
mod tests;
