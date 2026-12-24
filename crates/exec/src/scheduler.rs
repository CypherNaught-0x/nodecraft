//! The job scheduler: a deterministic state machine with no I/O and no clock of its own.
//!
//! It decides which jobs start (dependencies done, per-lane and global concurrency free, retry
//! backoff elapsed), records how they end, retries transient failures with backoff under a stable
//! idempotency key (so a retried provider call never charges twice), skips jobs whose inputs
//! failed, and cancels cooperatively. [`crate::driver`] runs it on an async runtime; tests drive
//! it directly with a fake clock.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;

use crate::lanes::{Permit, Share, SharedLanes};

mod storage;
pub use storage::StorageLimits;
use storage::{StoredSpec, Usage};

/// Cap on jobs held by one scheduler (a batch of batches must not exhaust memory).
pub const MAX_JOBS: usize = 100_000;
/// Cap on dependencies of one job.
pub const MAX_DEPS: usize = 4_096;

/// A job's id, unique within a scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub u64);

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "job {}", self.0)
    }
}

/// What a job runs on, for concurrency limits. Provider targets use canonical opaque lanes;
/// `local` is reserved by the run executor for deterministic work. Generic lane text is not
/// endpoint ownership authority.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Lane(pub String);

impl std::borrow::Borrow<str> for Lane {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Lane {
    pub fn for_target(target: &nodecraft_types::ProviderTarget) -> Result<Self, nodecraft_types::Error> {
        Ok(Self(target.lane_name()?))
    }
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }
}

/// How often and how patiently a job is retried after transient failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Attempts in total, the first included (1 = never retry). 0 is treated as 1.
    pub max_attempts: u32,
    /// Delay before the first retry; doubles per attempt.
    pub base_delay_ms: u64,
    /// Longest delay between attempts.
    pub max_delay_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self { max_attempts: 3, base_delay_ms: 1_000, max_delay_ms: 60_000 }
    }
}

impl RetryPolicy {
    pub const NEVER: Self = Self { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 };

    /// Delay before attempt `next_attempt` (2 for the first retry), with deterministic jitter of
    /// up to −25 % so retries of a batch don't hit a provider in lockstep.
    pub fn delay_ms(&self, next_attempt: u32, jitter_seed: u64) -> u64 {
        let doublings = next_attempt.saturating_sub(2).min(62);
        let delay = self.base_delay_ms.saturating_mul(1u64 << doublings).min(self.max_delay_ms);
        let quarter = delay / 4;
        let jitter = if quarter == 0 { 0 } else { splitmix(jitter_seed ^ u64::from(next_attempt)) % (quarter + 1) };
        delay - jitter
    }
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// A job to schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSpec {
    pub id: JobId,
    /// Jobs whose outputs this one needs.
    pub deps: Vec<JobId>,
    pub lane: Lane,
    pub retry: RetryPolicy,
    /// Sent to the provider with every attempt so a retry never charges twice. The planner makes
    /// it unique per run and job (`nodecraft:<run uuid>:<job>`); keep it ASCII and under 64
    /// characters, which every provider accepts.
    pub idempotency_key: String,
}

/// Concurrency limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Jobs running at once across all lanes.
    pub global: usize,
    /// Jobs running at once on a lane without its own entry in `per_lane`.
    pub default_per_lane: usize,
    /// Lanes with their own limit. A scheduler that shares its lanes ([`Scheduler::sharing`])
    /// counts these over every run; the other limits hold within each run.
    pub per_lane: HashMap<Lane, usize>,
}

impl Default for Limits {
    fn default() -> Self {
        Self { global: 16, default_per_lane: 4, per_lane: HashMap::new() }
    }
}

impl Limits {
    /// Configure concurrency using a typed target; no lane parsing grants routing authority.
    pub fn set_target_limit(&mut self, target: &nodecraft_types::ProviderTarget, limit: usize) -> Result<(), nodecraft_types::Error> {
        let lane = Lane::for_target(target)?;
        self.per_lane
            .try_reserve(1)
            .map_err(|_| nodecraft_types::Error::new(nodecraft_types::ErrorKind::Budget, "provider lane configuration cannot be allocated"))?;
        self.per_lane.insert(lane, limit);
        Ok(())
    }
    #[cfg(test)]
    fn lane(&self, lane: &str) -> usize {
        self.per_lane.get(lane).copied().unwrap_or(self.default_per_lane).max(1)
    }
}

/// Where a job is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    /// Waiting for dependencies.
    Waiting,
    /// Dependencies done; waiting for a free slot.
    Ready,
    /// Failed transiently; retried once `until_ms` has passed.
    Backoff {
        until_ms: u64,
        attempt: u32,
    },
    Running {
        attempt: u32,
        cancel_requested: bool,
    },
    Done,
    Failed {
        error: String,
    },
    Cancelled,
    /// Not run because a dependency failed, was cancelled or was skipped.
    Skipped {
        because: JobId,
    },
}

impl JobState {
    pub fn is_finished(&self) -> bool {
        matches!(self, Self::Done | Self::Failed { .. } | Self::Cancelled | Self::Skipped { .. })
    }
}

/// An instruction to start a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub job: JobId,
    pub lane: Lane,
    /// 1 for the first attempt.
    pub attempt: u32,
    /// The same for every attempt of this job in this run: providers pass it on so a retry
    /// after a lost reply doesn't create (and charge for) a second generation.
    pub idempotency_key: String,
}

/// How an attempt ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// `transient` errors (timeouts, rate limits, busy servers, network) are retried.
    Failed {
        error: String,
        transient: bool,
    },
    Cancelled,
}

/// Which jobs to cancel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelScope {
    All,
    /// These jobs and everything downstream of them.
    Jobs(Vec<JobId>),
}

/// Something that happened, for the queue panel and status cards. `LaneHeld` says whether jobs ready
/// on `lane` wait because other schedulers' jobs have its shared slots: said when it changes, and a
/// job that starts ends the wait for itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Queued { job: JobId },
    Started { job: JobId, attempt: u32 },
    Retrying { job: JobId, next_attempt: u32, delay_ms: u64, error: String },
    Done { job: JobId },
    Failed { job: JobId, error: String },
    Cancelled { job: JobId },
    Skipped { job: JobId, because: JobId },
    LaneHeld { lane: Lane, held: bool },
}

/// Errors from misuse of the scheduler API (never from jobs; those are [`Outcome`]s).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SchedulerError {
    /// Invalid lower-only storage configuration.
    InvalidStorageLimits,
    /// Incoming allocated buffers exceed the separate hard spare-capacity policy.
    InputCapacityBudget,
    DependencyBudget,
    MetadataBudget,
    LaneBudget,
    KeyBudget,
    TooManyRequeueEntries,
    DuplicateJob(JobId),
    UnknownDependency {
        job: JobId,
        dep: JobId,
    },
    Cycle(JobId),
    TooManyJobs {
        limit: usize,
    },
    TooManyDeps {
        job: JobId,
        limit: usize,
    },
    UnknownJob(JobId),
    NotRunning(JobId),
    /// Only failed, cancelled and skipped jobs can be requeued.
    NotFinished(JobId),
    /// A requeued job's input failed too; requeue it in the same call.
    InputNotRequeued {
        job: JobId,
        dep: JobId,
    },
}

impl fmt::Display for SchedulerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidStorageLimits => f.write_str("invalid scheduler storage limits"),
            Self::InputCapacityBudget => f.write_str("scheduler input allocation capacity budget exceeded"),
            Self::DependencyBudget => f.write_str("scheduler dependency storage budget exceeded"),
            Self::MetadataBudget => f.write_str("scheduler job metadata budget exceeded"),
            Self::LaneBudget => f.write_str("scheduler lane byte budget exceeded"),
            Self::KeyBudget => f.write_str("scheduler idempotency key byte budget exceeded"),
            Self::TooManyRequeueEntries => f.write_str("too many scheduler requeue entries"),
            Self::DuplicateJob(j) => write!(f, "{j} was added twice"),
            Self::UnknownDependency { job, dep } => write!(f, "{job} depends on {dep}, which isn't scheduled"),
            Self::Cycle(j) => write!(f, "{j} depends on itself through a cycle"),
            Self::TooManyJobs { limit } => write!(f, "more than {limit} jobs"),
            Self::TooManyDeps { job, limit } => write!(f, "{job} has more than {limit} dependencies"),
            Self::UnknownJob(j) => write!(f, "{j} isn't scheduled"),
            Self::NotRunning(j) => write!(f, "{j} isn't running"),
            Self::NotFinished(j) => write!(f, "{j} hasn't failed, so it can't be retried"),
            Self::InputNotRequeued { job, dep } => write!(f, "{job} needs {dep}, which failed too; retry both"),
        }
    }
}

impl std::error::Error for SchedulerError {}

#[derive(Debug)]
struct Job {
    spec: StoredSpec,
    state: JobState,
    /// Order of addition; ready jobs start in this order.
    seq: u64,
    /// Attempts started so far.
    attempts: u32,
    pending_deps: usize,
    dependents: BTreeSet<JobId>,
}

/// Counts of jobs by state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub waiting: usize,
    pub ready: usize,
    pub backoff: usize,
    pub running: usize,
    pub done: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub skipped: usize,
}

impl Summary {
    pub fn unfinished(&self) -> usize {
        self.waiting + self.ready + self.backoff + self.running
    }
}

/// See the module docs.
#[derive(Debug)]
pub struct Scheduler {
    limits: Limits,
    storage_limits: StorageLimits,
    storage_used: Usage,
    jobs: HashMap<JobId, Job>,
    /// Ready jobs per lane, by addition order. Lanes are few (one per provider or server), so
    /// starting a job looks at each lane's head only: no scan over all jobs.
    ready: HashMap<Box<str>, BTreeMap<u64, JobId>>,
    /// Jobs in backoff by the time they become ready.
    backoff: BTreeSet<(u64, u64, JobId)>,
    running_total: usize,
    running_per_lane: HashMap<Box<str>, usize>,
    unfinished: usize,
    paused: bool,
    next_seq: u64,
    events: VecDeque<Event>,
    share: Option<Share>,
    /// The shared slots running jobs hold.
    permits: HashMap<JobId, Permit>,
    /// What the shared lanes stood at when a ready job was last held back by them.
    held_back_at: Option<u64>,
    /// The lanes held back by other schedulers' jobs, as last told in [`Event::LaneHeld`].
    behind_others: BTreeSet<Box<str>>,
    #[cfg(test)]
    dependency_inspections: std::cell::Cell<usize>,
}

/// Longest backoff between attempts, whatever the policy says.
pub const MAX_RETRY_DELAY_MS: u64 = 60 * 60 * 1000;

impl Scheduler {
    pub fn new(limits: Limits) -> Self {
        Self::make(limits, StorageLimits::default())
    }

    /// A scheduler whose lanes with their own limit are counted together with those of every
    /// other scheduler sharing `lanes`.
    pub fn sharing(limits: Limits, lanes: &SharedLanes) -> Self {
        Self { share: Some(lanes.join()), ..Self::new(limits) }
    }

    /// Lower-only job-spec storage budgets, independent of concurrency configuration.
    pub fn with_storage_limits(limits: Limits, storage: StorageLimits) -> Result<Self, SchedulerError> {
        if !storage.valid() {
            return Err(SchedulerError::InvalidStorageLimits);
        }
        Ok(Self::make(limits, storage))
    }

    fn make(limits: Limits, storage_limits: StorageLimits) -> Self {
        Self {
            storage_limits,
            storage_used: Usage::default(),
            limits: Limits { global: limits.global.max(1), ..limits },
            jobs: HashMap::new(),
            ready: HashMap::new(),
            backoff: BTreeSet::new(),
            running_total: 0,
            running_per_lane: HashMap::new(),
            unfinished: 0,
            paused: false,
            next_seq: 0,
            events: VecDeque::new(),
            share: None,
            permits: HashMap::new(),
            held_back_at: None,
            behind_others: BTreeSet::new(),
            #[cfg(test)]
            dependency_inspections: std::cell::Cell::new(0),
        }
    }

    /// Adds jobs. Dependencies may name jobs added earlier (finished or not) or in the same call.
    /// All or nothing: on error nothing is added.
    pub fn add(&mut self, specs: Vec<JobSpec>) -> Result<(), SchedulerError> {
        if self.jobs.len().saturating_add(specs.len()) > MAX_JOBS {
            return Err(SchedulerError::TooManyJobs { limit: MAX_JOBS });
        }
        crate::payload::outer(specs.capacity())?;
        crate::payload::add(&specs)?;
        let retained = self.storage_limits.preflight(self.storage_used, &specs)?;
        let mut new_ids = HashSet::new();
        for s in &specs {
            if self.jobs.contains_key(&s.id) || !new_ids.insert(s.id) {
                return Err(SchedulerError::DuplicateJob(s.id));
            }
            if s.deps.len() > MAX_DEPS {
                return Err(SchedulerError::TooManyDeps { job: s.id, limit: MAX_DEPS });
            }
        }
        for s in &specs {
            if let Some(dep) = s.deps.iter().find(|d| !self.jobs.contains_key(d) && !new_ids.contains(d)) {
                return Err(SchedulerError::UnknownDependency { job: s.id, dep: *dep });
            }
        }
        let topo = topological(&specs, &new_ids)?;

        self.storage_used = retained;
        // Valid. Insert in the given order (that order decides who starts first) …
        for spec in specs {
            let id = spec.id;
            let seq = self.next_seq;
            self.next_seq = self.next_seq.saturating_add(1);
            let mut deps = spec.deps.clone();
            deps.sort_unstable();
            deps.dedup();
            let mut pending = 0;
            for d in &deps {
                if new_ids.contains(d) {
                    pending += 1;
                } else if let Some(dep) = self.jobs.get_mut(d)
                    && !dep.state.is_finished()
                {
                    pending += 1;
                    dep.dependents.insert(id);
                }
            }
            self.jobs.insert(id, Job { spec: spec.into(), state: JobState::Waiting, seq, attempts: 0, pending_deps: pending, dependents: BTreeSet::new() });
            self.unfinished += 1;
            self.events.push_back(Event::Queued { job: id });
        }
        // … wire dependencies between new jobs …
        for id in &topo {
            let mut deps: Vec<JobId> = self.jobs.get(id).map(|j| j.spec.deps.iter().copied().filter(|d| new_ids.contains(d)).collect()).unwrap_or_default();
            deps.sort_unstable();
            deps.dedup();
            for d in deps {
                if let Some(dep) = self.jobs.get_mut(&d) {
                    dep.dependents.insert(*id);
                }
            }
        }
        // … then, in dependency order, skip jobs whose input already failed and release the rest.
        for id in topo {
            self.settle(id);
        }
        Ok(())
    }

    /// For a waiting job: skip it if an input finished unsuccessfully, make it ready if all are done.
    fn settle(&mut self, id: JobId) {
        let Some(job) = self.jobs.get(&id) else { return };
        if job.state != JobState::Waiting {
            return;
        }
        let pending = job.pending_deps;
        let blocked = job
            .spec
            .deps
            .iter()
            .find(|d| {
                #[cfg(test)]
                self.dependency_inspections.set(self.dependency_inspections.get().saturating_add(1));
                self.jobs.get(d).is_some_and(|dj| dj.state.is_finished() && dj.state != JobState::Done)
            })
            .copied();
        if let Some(b) = blocked {
            self.finish(id, JobState::Skipped { because: b });
        } else if pending == 0 {
            self.set_state(id, JobState::Ready);
        }
    }

    /// Stops (`true`) or resumes starting jobs; running ones carry on. The budget check pauses the
    /// queue when spending reaches a cap.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// `lane`'s own limit, which is counted over every scheduler that shares it.
    fn shared_limit(&self, lane: &str) -> Option<usize> {
        let own = self.limits.per_lane.get(lane).copied();
        self.share.as_ref().map_or(own, |share| share.limit(lane, own))
    }

    /// Starts every job that can start at `now_ms`, oldest first, within the limits. A full lane
    /// doesn't hold up jobs on other lanes.
    pub fn start_ready(&mut self, now_ms: u64) -> Vec<Start> {
        while self.backoff.first().is_some_and(|(until, _, _)| *until <= now_ms) {
            // Popping first guarantees progress even if the job were missing.
            let Some((_, _, id)) = self.backoff.pop_first() else { break };
            self.set_state(id, JobState::Ready);
        }
        let mut started = Vec::new();
        // Read before asking for slots, so one freed in between is not missed.
        let version = self.share.as_ref().map(Share::version);
        let mut held_back: BTreeSet<Box<str>> = BTreeSet::new();
        while !self.paused && self.running_total < self.limits.global {
            // The oldest head among lanes with a free slot.
            let pick = self
                .ready
                .iter()
                .filter(|(lane, q)| {
                    !q.is_empty()
                        && !held_back.contains(*lane)
                        && self.running_per_lane.get(*lane).copied().unwrap_or(0) < self.shared_limit(lane).unwrap_or(self.limits.default_per_lane).max(1)
                })
                .filter_map(|(lane, q)| q.first_key_value().map(|(seq, id)| (*seq, *id, lane)))
                .min();
            let Some((_, id, lane)) = pick else { break };
            // A lane without a limit is counted too, so one set later counts what runs already.
            if let Some(share) = &self.share {
                match share.take(lane, self.shared_limit(lane).map_or(usize::MAX, |limit| limit.max(1))) {
                    Some(permit) => drop(self.permits.insert(id, permit)),
                    None => {
                        held_back.insert(lane.clone());
                        continue;
                    }
                }
            }
            let Some(job) = self.jobs.get_mut(&id) else { break };
            job.attempts = job.attempts.saturating_add(1);
            let attempt = job.attempts;
            let lane = Lane::new(job.spec.lane.as_ref());
            let idempotency_key = job.spec.idempotency_key.to_string();
            self.set_state(id, JobState::Running { attempt, cancel_requested: false });
            self.events.push_back(Event::Started { job: id, attempt });
            started.push(Start { job: id, lane, attempt, idempotency_key });
        }
        if let Some(share) = &self.share {
            share.wait_for(&held_back);
            // A lane full of this scheduler's own jobs never got as far as asking for a slot: one
            // that asked and got none is held back by others.
            for lane in held_back.iter().chain(&self.behind_others) {
                let held = held_back.contains(lane);
                if held != self.behind_others.contains(lane) {
                    self.events.push_back(Event::LaneHeld { lane: Lane::new(lane.as_ref()), held });
                }
            }
        }
        self.held_back_at = version.filter(|_| !held_back.is_empty());
        self.behind_others = held_back;
        started
    }

    /// Resolves when a job the shared lanes held back may start; call [`Self::start_ready`]
    /// then. Never resolves while none is held back.
    pub fn slot_freed(&self) -> impl Future<Output = ()> + use<> {
        let changed = self.share.as_ref().zip(self.held_back_at).map(|(share, version)| share.changed_since(version));
        async move {
            match changed {
                Some(changed) => changed.await,
                None => std::future::pending().await,
            }
        }
    }

    /// Records how a running job's attempt ended, at `now_ms`.
    pub fn report(&mut self, id: JobId, outcome: Outcome, now_ms: u64) -> Result<(), SchedulerError> {
        let job = self.jobs.get(&id).ok_or(SchedulerError::UnknownJob(id))?;
        let JobState::Running { attempt, cancel_requested } = job.state else {
            return Err(SchedulerError::NotRunning(id));
        };
        let retry = job.spec.retry;
        match outcome {
            Outcome::Done => {
                self.finish(id, JobState::Done);
                let dependents: Vec<JobId> = self.jobs.get(&id).map(|j| j.dependents.iter().copied().collect()).unwrap_or_default();
                for d in dependents {
                    if let Some(dj) = self.jobs.get_mut(&d)
                        && dj.state == JobState::Waiting
                    {
                        dj.pending_deps = dj.pending_deps.saturating_sub(1);
                        // Successful inputs cannot introduce a blocked dependency. Check the
                        // full list only when the final normalized prerequisite completes.
                        if dj.pending_deps == 0 {
                            self.settle(d);
                        }
                    }
                }
            }
            Outcome::Cancelled => self.finish(id, JobState::Cancelled),
            Outcome::Failed { .. } if cancel_requested => self.finish(id, JobState::Cancelled),
            Outcome::Failed { error, transient } => {
                if transient && attempt < retry.max_attempts.max(1) {
                    let next_attempt = attempt.saturating_add(1);
                    let seed = self.jobs.get(&id).map_or(0, |j| hash_str(&j.spec.idempotency_key));
                    let delay_ms = retry.delay_ms(next_attempt, seed).min(MAX_RETRY_DELAY_MS);
                    self.set_state(id, JobState::Backoff { until_ms: now_ms.saturating_add(delay_ms), attempt: next_attempt });
                    self.events.push_back(Event::Retrying { job: id, next_attempt, delay_ms, error });
                } else {
                    self.finish(id, JobState::Failed { error });
                }
            }
        }
        Ok(())
    }

    /// Cancels jobs and everything downstream of them. Jobs that haven't started are cancelled at
    /// once; the returned running jobs must be told to stop, and end when they report back.
    pub fn cancel(&mut self, scope: CancelScope) -> Vec<JobId> {
        let roots: Vec<JobId> = match scope {
            CancelScope::All => self.jobs.iter().filter(|(_, j)| !j.state.is_finished()).map(|(id, _)| *id).collect(),
            CancelScope::Jobs(ids) => ids.into_iter().filter(|id| self.jobs.contains_key(id)).collect(),
        };
        // Everything downstream of the roots, iteratively (no recursion on hostile graphs).
        let mut targets: Vec<JobId> = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = roots;
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            targets.push(id);
            if let Some(j) = self.jobs.get(&id) {
                stack.extend(j.dependents.iter().copied());
            }
        }
        targets.sort_by_key(|id| self.jobs.get(id).map_or(u64::MAX, |j| j.seq));
        // Every target is cancelled by the user, so all of them are labelled Cancelled (none
        // Skipped); their downstream is in the target set already.
        let mut running = Vec::new();
        for id in targets {
            let Some(job) = self.jobs.get_mut(&id) else { continue };
            match &mut job.state {
                JobState::Running { cancel_requested, .. } => {
                    if !*cancel_requested {
                        *cancel_requested = true;
                        running.push(id);
                    }
                }
                s if s.is_finished() => {}
                _ => {
                    // No downstream propagation: the downstream is in `targets` and gets
                    // Cancelled itself rather than Skipped.
                    self.set_state(id, JobState::Cancelled);
                    self.events.push_back(Event::Cancelled { job: id });
                }
            }
        }
        running
    }

    /// Puts failed, cancelled and skipped jobs back in the queue (the queue panel's "retry"),
    /// with fresh attempts and a **new idempotency key** each, so the provider starts a new
    /// generation instead of replaying the failed one. Their inputs must be done, unfinished, or
    /// requeued in the same call (pass skipped downstream jobs along with the failed one).
    pub fn requeue(&mut self, jobs: &[(JobId, String)]) -> Result<(), SchedulerError> {
        if jobs.len() > MAX_JOBS {
            return Err(SchedulerError::TooManyRequeueEntries);
        }
        // Validate all submitted keys, including overwritten duplicate IDs, before map allocation.
        let mut source_bytes = 0usize;
        for (_, key) in jobs {
            self.storage_limits.key(key.len())?;
            source_bytes = source_bytes.checked_add(key.len()).ok_or(SchedulerError::MetadataBudget)?;
            if source_bytes > self.storage_limits.metadata_bytes {
                return Err(SchedulerError::MetadataBudget);
            }
        }
        let targets: HashSet<JobId> = jobs.iter().map(|(id, _)| *id).collect();
        let keys: HashMap<JobId, &String> = jobs.iter().map(|(id, k)| (*id, k)).collect();
        for id in &targets {
            let job = self.jobs.get(id).ok_or(SchedulerError::UnknownJob(*id))?;
            if !job.state.is_finished() || job.state == JobState::Done {
                return Err(SchedulerError::NotFinished(*id));
            }
            if let Some(dep) =
                job.spec.deps.iter().find(|d| !targets.contains(d) && self.jobs.get(d).is_some_and(|dj| dj.state.is_finished() && dj.state != JobState::Done))
            {
                return Err(SchedulerError::InputNotRequeued { job: *id, dep: *dep });
            }
        }
        // Last duplicate key wins, as before. Subtract and add once per distinct target.
        let mut metadata = self.storage_used.metadata;
        for id in &targets {
            if let Some(job) = self.jobs.get(id) {
                metadata = metadata.saturating_sub(job.spec.idempotency_key.len());
            }
        }
        for key in keys.values() {
            metadata = metadata.checked_add(key.len()).ok_or(SchedulerError::MetadataBudget)?;
        }
        self.storage_limits.check(Usage { metadata, ..self.storage_used })?;
        let mut order: Vec<JobId> = targets.iter().copied().collect();
        order.sort_by_key(|id| self.jobs.get(id).map_or(u64::MAX, |j| j.seq));
        self.storage_used.metadata = metadata;
        for id in &order {
            if let Some(job) = self.jobs.get_mut(id) {
                job.state = JobState::Waiting;
                job.attempts = 0;
                if let Some(key) = keys.get(id) {
                    job.spec.idempotency_key = key.as_str().into();
                }
                self.unfinished += 1;
                self.events.push_back(Event::Queued { job: *id });
            }
        }
        for id in &order {
            let deps: Vec<JobId> = self.jobs.get(id).map(|j| j.spec.deps.to_vec()).unwrap_or_default();
            let mut pending = 0;
            let mut unique = deps;
            unique.sort_unstable();
            unique.dedup();
            for d in unique {
                if let Some(dep) = self.jobs.get_mut(&d)
                    && dep.state != JobState::Done
                {
                    pending += 1;
                    dep.dependents.insert(*id);
                }
            }
            if let Some(job) = self.jobs.get_mut(id) {
                job.pending_deps = pending;
            }
        }
        for id in order {
            self.settle(id);
        }
        Ok(())
    }

    /// Drops finished jobs from memory (a long session's queue). Their ids can't be named as
    /// dependencies afterwards.
    pub fn forget_finished(&mut self) {
        let previous_len = self.jobs.len();
        self.jobs.retain(|_, j| !j.state.is_finished());
        if self.jobs.len() == previous_len {
            return;
        }
        // Remaining jobs must not point at forgotten ones: an id may be reused by a new job. An
        // unfinished job's finished inputs are all Done (a failed one would have skipped it), so
        // dropping them from `deps` loses nothing.
        let live: HashSet<JobId> = self.jobs.keys().copied().collect();
        for job in self.jobs.values_mut() {
            job.dependents.retain(|d| live.contains(d));
            if job.spec.deps.iter().any(|d| !live.contains(d)) {
                job.spec.deps = job.spec.deps.iter().copied().filter(|d| live.contains(d)).collect();
            }
        }
        self.storage_used = Usage::default();
        for job in self.jobs.values() {
            self.storage_used.dependencies += job.spec.deps.len();
            self.storage_used.metadata += job.spec.lane.len() + job.spec.idempotency_key.len();
        }
    }

    /// The earliest time a job in backoff becomes ready; wake the driver then.
    pub fn next_wakeup_ms(&self) -> Option<u64> {
        if self.paused { None } else { self.backoff.first().map(|(until, _, _)| *until) }
    }

    /// Events since the last call, oldest first.
    pub fn drain_events(&mut self) -> Vec<Event> {
        self.events.drain(..).collect()
    }

    pub fn state(&self, id: JobId) -> Option<&JobState> {
        self.jobs.get(&id).map(|j| &j.state)
    }

    pub fn summary(&self) -> Summary {
        let mut s = Summary::default();
        for j in self.jobs.values() {
            match j.state {
                JobState::Waiting => s.waiting += 1,
                JobState::Ready => s.ready += 1,
                JobState::Backoff { .. } => s.backoff += 1,
                JobState::Running { .. } => s.running += 1,
                JobState::Done => s.done += 1,
                JobState::Failed { .. } => s.failed += 1,
                JobState::Cancelled => s.cancelled += 1,
                JobState::Skipped { .. } => s.skipped += 1,
            }
        }
        s
    }

    /// True when no job is waiting, ready, backing off or running.
    pub fn is_idle(&self) -> bool {
        self.unfinished == 0
    }

    /// Moves a job to `state`, keeping the ready queues, backoff set and counters in step. The
    /// only place job states change.
    fn set_state(&mut self, id: JobId, state: JobState) {
        let Some(job) = self.jobs.get_mut(&id) else { return };
        let lane = job.spec.lane.clone();
        match job.state {
            JobState::Ready => {
                if let Some(q) = self.ready.get_mut(&lane) {
                    q.remove(&job.seq);
                    if q.is_empty() {
                        self.ready.remove(&lane);
                    }
                }
            }
            JobState::Backoff { until_ms, .. } => {
                self.backoff.remove(&(until_ms, job.seq, id));
            }
            JobState::Running { .. } => {
                self.permits.remove(&id);
                self.running_total = self.running_total.saturating_sub(1);
                if let Some(n) = self.running_per_lane.get_mut(&lane) {
                    *n = n.saturating_sub(1);
                    if *n == 0 {
                        self.running_per_lane.remove(&lane);
                    }
                }
            }
            _ => {}
        }
        let was_finished = job.state.is_finished();
        match state {
            JobState::Ready => {
                self.ready.entry(lane).or_default().insert(job.seq, id);
            }
            JobState::Backoff { until_ms, .. } => {
                self.backoff.insert((until_ms, job.seq, id));
            }
            JobState::Running { .. } => {
                self.running_total += 1;
                *self.running_per_lane.entry(lane).or_insert(0) += 1;
            }
            _ => {}
        }
        if state.is_finished() && !was_finished {
            self.unfinished = self.unfinished.saturating_sub(1);
        }
        job.state = state;
    }

    /// Ends a job with a final state, emits its event, and skips what can no longer run.
    fn finish(&mut self, id: JobId, state: JobState) {
        let event = match &state {
            JobState::Done => Event::Done { job: id },
            JobState::Failed { error } => Event::Failed { job: id, error: error.clone() },
            JobState::Cancelled => Event::Cancelled { job: id },
            JobState::Skipped { because } => Event::Skipped { job: id, because: *because },
            _ => return,
        };
        let successful = state == JobState::Done;
        self.set_state(id, state);
        self.events.push_back(event);
        if !successful {
            self.skip_downstream(id);
        }
    }

    /// Marks every waiting job downstream of `id` as skipped, iteratively.
    fn skip_downstream(&mut self, id: JobId) {
        let mut stack: Vec<(JobId, JobId)> = self.jobs.get(&id).map(|j| j.dependents.iter().map(|d| (*d, id)).collect()).unwrap_or_default();
        while let Some((d, because)) = stack.pop() {
            let Some(job) = self.jobs.get(&d) else { continue };
            if job.state.is_finished() || matches!(job.state, JobState::Running { .. }) {
                continue;
            }
            self.set_state(d, JobState::Skipped { because });
            self.events.push_back(Event::Skipped { job: d, because });
            if let Some(j) = self.jobs.get(&d) {
                stack.extend(j.dependents.iter().map(|x| (*x, d)));
            }
        }
    }
}

/// Kahn's algorithm over the new jobs (existing jobs can't depend on new ones, so a cycle can
/// only run through them). Returns them in dependency order.
fn topological(specs: &[JobSpec], new_ids: &HashSet<JobId>) -> Result<Vec<JobId>, SchedulerError> {
    let mut indegree: HashMap<JobId, usize> = HashMap::new();
    let mut users: HashMap<JobId, Vec<JobId>> = HashMap::new();
    for s in specs {
        let deps: HashSet<&JobId> = s.deps.iter().filter(|d| new_ids.contains(d)).collect();
        indegree.insert(s.id, deps.len());
        for d in deps {
            users.entry(*d).or_default().push(s.id);
        }
    }
    let mut queue: Vec<JobId> = specs.iter().map(|s| s.id).filter(|id| indegree.get(id) == Some(&0)).collect();
    queue.reverse();
    let mut topo = Vec::with_capacity(specs.len());
    while let Some(id) = queue.pop() {
        topo.push(id);
        for u in users.get(&id).into_iter().flatten() {
            if let Some(n) = indegree.get_mut(u) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    queue.push(*u);
                }
            }
        }
    }
    if topo.len() != specs.len() {
        let stuck = indegree.iter().filter(|(_, n)| **n > 0).map(|(id, _)| *id).min().unwrap_or(JobId(0));
        return Err(SchedulerError::Cycle(stuck));
    }
    Ok(topo)
}

fn hash_str(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: u64, deps: &[u64], lane: &str) -> JobSpec {
        JobSpec {
            id: JobId(id),
            deps: deps.iter().map(|d| JobId(*d)).collect(),
            lane: Lane::new(lane),
            retry: RetryPolicy::NEVER,
            idempotency_key: format!("nodecraft:run1:{id}"),
        }
    }

    fn ids(starts: &[Start]) -> Vec<u64> {
        starts.iter().map(|s| s.job.0).collect()
    }

    fn sched() -> Scheduler {
        Scheduler::new(Limits::default())
    }

    fn tiny_job(id: u64, deps: &[u64]) -> JobSpec {
        JobSpec { idempotency_key: String::from("k"), ..job(id, deps, "a") }
    }

    fn bounded(storage: StorageLimits) -> Scheduler {
        Scheduler::with_storage_limits(Limits::default(), storage).unwrap()
    }

    fn assert_rejected_unchanged(s: &mut Scheduler, jobs: Vec<JobSpec>, expected: SchedulerError) {
        // Includes indexes, counters, sequence, events and charged storage, not just job count.
        let before = format!("{s:?}");
        assert_eq!(s.add(jobs), Err(expected));
        assert_eq!(format!("{s:?}"), before);
    }

    #[test]
    fn aggregate_storage_exact_limits_duplicates_and_atomic_rejection() {
        let limits = StorageLimits { dependencies: 2, metadata_bytes: 6, lane_bytes: 3, key_bytes: 3 };
        let mut s = bounded(limits);
        s.add(vec![tiny_job(1, &[])]).unwrap();
        s.add(vec![tiny_job(2, &[1, 1])]).unwrap();
        assert_eq!(s.storage_used, Usage { dependencies: 2, metadata: 4 });
        assert_eq!(s.jobs.get(&JobId(1)).unwrap().dependents.len(), 1);
        assert_rejected_unchanged(&mut s, vec![tiny_job(3, &[1])], SchedulerError::DependencyBudget);
        s.add(vec![tiny_job(3, &[])]).unwrap();
        assert_eq!(s.storage_used.metadata, 6);
        assert_rejected_unchanged(&mut s, vec![tiny_job(4, &[])], SchedulerError::MetadataBudget);
        let mut invalid = tiny_job(4, &[]);
        invalid.lane = Lane::new("safe-lane-too-long");
        assert_rejected_unchanged(&mut s, vec![invalid], SchedulerError::LaneBudget);
        let mut invalid = tiny_job(4, &[]);
        invalid.idempotency_key = "safe-key-too-long".into();
        assert_rejected_unchanged(&mut s, vec![invalid], SchedulerError::KeyBudget);
        assert!(Scheduler::with_storage_limits(Limits::default(), StorageLimits { dependencies: usize::MAX, ..limits }).is_err());
    }

    #[test]
    fn spare_capacities_are_separate_from_logical_limits_and_storage_is_normalized() {
        let limits = StorageLimits { dependencies: 1, metadata_bytes: 22, lane_bytes: 1, key_bytes: 10 };
        let mut s = bounded(limits);
        let mut first = tiny_job(1, &[]);
        first.lane.0 = String::with_capacity(2048);
        first.lane.0.push('a');
        first.idempotency_key = String::with_capacity(2048);
        first.idempotency_key.push_str("0123456789");
        first.deps = Vec::with_capacity(5);
        s.add(vec![first]).unwrap();
        let mut second = tiny_job(2, &[1]);
        second.deps.reserve(10);
        second.idempotency_key = "abcdefghij".into();
        s.add(vec![second]).unwrap();
        assert_eq!(s.storage_used, Usage { dependencies: 1, metadata: 22 });
        assert_eq!(s.jobs.get(&JobId(1)).unwrap().spec.idempotency_key.as_ref(), "0123456789");
        assert_eq!(s.jobs.get(&JobId(2)).unwrap().spec.deps.as_ref(), &[JobId(1)]);
        s.cancel(CancelScope::All);
        let mut replacement = String::with_capacity(2048);
        replacement.push_str("new-key-01");
        s.requeue(&[(JobId(1), replacement), (JobId(2), "new-key-02".into())]).unwrap();
        assert_eq!(s.storage_used, Usage { dependencies: 1, metadata: 22 });
        assert_eq!(s.jobs.get(&JobId(1)).unwrap().spec.idempotency_key.as_ref(), "new-key-01");
    }

    #[test]
    fn hostile_capacity_rejection_is_atomic_and_count_precedes_inspection() {
        let mut s = sched();
        let mut hostile = tiny_job(1, &[]);
        hostile.idempotency_key = String::with_capacity(StorageLimits::HARD.key_bytes * crate::payload::CAPACITY_FACTOR + 1);
        assert_rejected_unchanged(&mut s, vec![hostile], SchedulerError::InputCapacityBudget);
        let mut hostile = tiny_job(1, &[]);
        hostile.idempotency_key = String::with_capacity(StorageLimits::HARD.key_bytes * crate::payload::CAPACITY_FACTOR + 1);
        let mut excessive = vec![tiny_job(1, &[]); MAX_JOBS + 1];
        excessive[0] = hostile;
        assert_rejected_unchanged(&mut s, excessive, SchedulerError::TooManyJobs { limit: MAX_JOBS });
    }

    #[test]
    fn push_built_ten_thousand_jobs_with_ninety_inputs_fit_logical_budget() {
        for pushed in [true, false] {
            let specs: Vec<JobSpec> = (0u64..10_000)
                .map(|id| {
                    let deps = if pushed {
                        let mut deps = Vec::new();
                        for dep in 0..id.min(90) {
                            deps.push(JobId(dep));
                        }
                        deps
                    } else {
                        (0..id.min(90)).map(JobId).collect()
                    };
                    JobSpec { deps, ..tiny_job(id, &[]) }
                })
                .collect();
            assert_eq!(specs.iter().map(|s| s.deps.len()).sum::<usize>(), 895_905);
            if pushed {
                assert!(specs.iter().map(|s| s.deps.capacity()).sum::<usize>() > StorageLimits::HARD.dependencies);
            }
            let mut s = sched();
            s.add(specs).unwrap();
            assert_eq!(s.storage_used, Usage { dependencies: 895_905, metadata: 20_000 });
            assert_eq!(s.jobs.len(), 10_000);
        }
    }

    #[test]
    fn forgetting_preserves_unaffected_dependency_allocations() {
        let mut s = sched();
        s.add(vec![tiny_job(1, &[]), tiny_job(2, &[1]), tiny_job(3, &[]), tiny_job(4, &[3])]).unwrap();
        let original = s.jobs.get(&JobId(2)).unwrap().spec.deps.as_ptr();
        s.forget_finished();
        assert_eq!(s.jobs.get(&JobId(2)).unwrap().spec.deps.as_ptr(), original);
        // Only the independent root 3 finishes; job 4 loses its input, job 2 keeps its box.
        s.start_ready(0);
        s.report(JobId(3), Outcome::Done, 0).unwrap();
        s.forget_finished();
        assert_eq!(s.jobs.get(&JobId(2)).unwrap().spec.deps.as_ptr(), original);
        assert!(s.jobs.get(&JobId(4)).unwrap().spec.deps.is_empty());
        assert_eq!(s.storage_used.dependencies, 1);
        s.forget_finished();
        assert_eq!(s.jobs.get(&JobId(2)).unwrap().spec.deps.as_ptr(), original);
    }

    #[test]
    fn requeue_storage_replacements_are_atomic_and_duplicate_last_key_wins() {
        let mut s = bounded(StorageLimits { dependencies: 2, metadata_bytes: 6, lane_bytes: 3, key_bytes: 3 });
        s.add(vec![tiny_job(1, &[]), tiny_job(2, &[1])]).unwrap();
        s.cancel(CancelScope::All);
        let before = format!("{s:?}");
        assert_eq!(s.requeue(&[(JobId(1), "xxx".into()), (JobId(2), "yyy".into())]), Err(SchedulerError::MetadataBudget));
        assert_eq!(format!("{s:?}"), before);
        assert_eq!(s.requeue(&[(JobId(1), "too-long".into()), (JobId(1), "k".into())]), Err(SchedulerError::KeyBudget));
        assert_eq!(format!("{s:?}"), before);
        // Input policy is diagnosed before unknown IDs or state, without mutating anything.
        assert_eq!(s.requeue(&[(JobId(999), "too-long".into())]), Err(SchedulerError::KeyBudget));
        assert_eq!(format!("{s:?}"), before);
        let excessive = vec![(JobId(1), String::new()); MAX_JOBS + 1];
        assert_eq!(s.requeue(&excessive), Err(SchedulerError::TooManyRequeueEntries));
        assert_eq!(format!("{s:?}"), before);
        s.requeue(&[(JobId(1), "xx".into()), (JobId(1), "z".into()), (JobId(2), "yyy".into())]).unwrap();
        assert_eq!(s.storage_used.metadata, 6);
        assert_eq!(s.jobs.get(&JobId(1)).unwrap().spec.idempotency_key.as_ref(), "z");
        assert_eq!(s.jobs.get(&JobId(1)).unwrap().dependents.len(), 1);
        assert_eq!(s.start_ready(0).first().unwrap().idempotency_key, "z");
    }

    #[test]
    fn forget_releases_forward_metadata_and_reverse_storage_across_child_waves() {
        let mut s = bounded(StorageLimits { dependencies: 8, metadata_bytes: 18, lane_bytes: 1, key_bytes: 1 });
        s.add(vec![tiny_job(1, &[])]).unwrap();
        for _ in 0..32 {
            s.add((2..=9).map(|id| tiny_job(id, &[1])).collect()).unwrap();
            assert_eq!(s.storage_used, Usage { dependencies: 8, metadata: 18 });
            assert_eq!(s.jobs.get(&JobId(1)).unwrap().dependents.len(), 8);
            s.cancel(CancelScope::Jobs((2..=9).map(JobId).collect()));
            s.forget_finished();
            assert_eq!(s.storage_used, Usage { dependencies: 0, metadata: 2 });
            assert!(s.jobs.get(&JobId(1)).unwrap().dependents.is_empty());
            s.drain_events();
        }
        s.add(vec![tiny_job(2, &[1, 1])]).unwrap();
        s.start_ready(0);
        s.report(JobId(1), Outcome::Done, 0).unwrap();
        s.forget_finished();
        assert_eq!(s.storage_used, Usage { dependencies: 0, metadata: 2 });
        assert!(s.jobs.get(&JobId(2)).unwrap().spec.deps.is_empty());
        s.add(vec![tiny_job(1, &[2])]).unwrap(); // forgotten ID safely reused
        assert_eq!(s.storage_used.dependencies, 1);
    }

    #[test]
    fn representative_ten_thousand_node_workflow_preserves_metadata_and_order() {
        let mut s = sched();
        let specs = (0u64..10_000)
            .map(|id| {
                let deps: Vec<u64> = (id.saturating_sub(8)..id).collect();
                JobSpec { idempotency_key: format!("nodecraft:public-run:{id}"), ..job(id, &deps, "comfy:http://public-gpu:8188") }
            })
            .collect();
        s.add(specs).unwrap();
        assert!(s.storage_used.dependencies < 80_000);
        let mut completed = 0;
        while !s.is_idle() {
            let starts = s.start_ready(0);
            assert!(!starts.is_empty());
            for start in starts {
                assert_eq!(start.job, JobId(completed));
                assert_eq!(start.idempotency_key, format!("nodecraft:public-run:{completed}"));
                assert_eq!(start.lane.0, "comfy:http://public-gpu:8188");
                s.report(start.job, Outcome::Done, 0).unwrap();
                completed += 1;
            }
            s.drain_events();
        }
        assert_eq!(completed, 10_000);
    }

    #[test]
    fn dependencies_run_in_order() {
        let mut s = sched();
        s.add(vec![job(3, &[2], "a"), job(1, &[], "a"), job(2, &[1], "a")]).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [1]);
        assert!(s.start_ready(0).is_empty());
        s.report(JobId(1), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [2]);
        s.report(JobId(2), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [3]);
        s.report(JobId(3), Outcome::Done, 0).unwrap();
        assert!(s.is_idle());
        assert_eq!(s.summary().done, 3);
        let events = s.drain_events();
        assert_eq!(events.iter().filter(|e| matches!(e, Event::Queued { .. })).count(), 3);
        assert_eq!(events.last(), Some(&Event::Done { job: JobId(3) }));
        assert!(s.drain_events().is_empty());
    }

    #[test]
    fn shared_fan_in_success_inspects_dependencies_only_on_final_prerequisite() {
        const ROOTS: u64 = 256;
        const SINKS: u64 = 4;
        let mut scheduler = Scheduler::new(Limits { global: ROOTS as usize, default_per_lane: ROOTS as usize, per_lane: HashMap::new() });
        // Duplicate input IDs are legal; pending counts and dependent notifications normalize them.
        let deps: Vec<u64> = (0..ROOTS).flat_map(|id| [id, id]).collect();
        let mut jobs: Vec<JobSpec> = (0..ROOTS).map(|id| job(id, &[], "roots")).collect();
        jobs.extend((ROOTS..ROOTS + SINKS).map(|id| job(id, &deps, "sinks")));
        scheduler.add(jobs).unwrap();
        assert_eq!(scheduler.start_ready(0).len(), ROOTS as usize);
        scheduler.dependency_inspections.set(0);
        for id in 0..ROOTS {
            scheduler.report(JobId(id), Outcome::Done, 0).unwrap();
            if id + 1 < ROOTS {
                assert_eq!(scheduler.summary().waiting, SINKS as usize);
                assert!(scheduler.start_ready(0).is_empty(), "fan-in cannot start early");
            }
        }
        // Count actual settle predicate inspections, excluding setup. One scan per sink,
        // linear in its stored dependency list, instead of a scan after every prerequisite.
        let inspections = scheduler.dependency_inspections.get();
        assert_eq!(inspections, deps.len() * SINKS as usize);
        assert_eq!(ids(&scheduler.start_ready(0)), (ROOTS..ROOTS + SINKS).collect::<Vec<_>>());
        for id in ROOTS..ROOTS + SINKS {
            scheduler.report(JobId(id), Outcome::Done, 0).unwrap();
        }
        assert!(scheduler.is_idle());
    }

    #[test]
    fn fan_in_waits_through_retry_then_releases_once() {
        let mut scheduler = sched();
        scheduler.add(vec![JobSpec { retry: RetryPolicy::default(), ..job(1, &[], "a") }, job(2, &[], "a"), job(3, &[1, 1, 2], "a")]).unwrap();
        assert_eq!(ids(&scheduler.start_ready(0)), [1, 2]);
        scheduler.report(JobId(2), Outcome::Done, 0).unwrap();
        scheduler.report(JobId(1), Outcome::Failed { error: "busy".into(), transient: true }, 0).unwrap();
        assert_eq!(scheduler.state(JobId(3)), Some(&JobState::Waiting));
        let wake = scheduler.next_wakeup_ms().unwrap();
        assert_eq!(ids(&scheduler.start_ready(wake)), [1]);
        scheduler.report(JobId(1), Outcome::Done, wake).unwrap();
        assert_eq!(ids(&scheduler.start_ready(wake)), [3]);
        assert!(scheduler.start_ready(wake).is_empty());
        scheduler.report(JobId(3), Outcome::Done, wake).unwrap();
        assert!(scheduler.is_idle());
        let events = scheduler.drain_events();
        assert_eq!(events.iter().filter(|event| matches!(event, Event::Started { job: JobId(3), .. })).count(), 1);
    }

    #[test]
    fn fan_in_failure_or_cancellation_still_skips_and_requeues() {
        for outcome in [Outcome::Failed { error: "blocked".into(), transient: false }, Outcome::Cancelled] {
            let mut scheduler = sched();
            scheduler.add(vec![job(1, &[], "a"), job(2, &[], "a"), job(3, &[1, 2], "a")]).unwrap();
            assert_eq!(ids(&scheduler.start_ready(0)), [1, 2]);
            scheduler.report(JobId(1), Outcome::Done, 0).unwrap();
            assert_eq!(scheduler.state(JobId(3)), Some(&JobState::Waiting));
            scheduler.report(JobId(2), outcome, 0).unwrap();
            assert_eq!(scheduler.state(JobId(3)), Some(&JobState::Skipped { because: JobId(2) }));
            assert!(scheduler.is_idle());
            scheduler.requeue(&[(JobId(2), "retry:2".into()), (JobId(3), "retry:3".into())]).unwrap();
            assert_eq!(scheduler.state(JobId(3)), Some(&JobState::Waiting));
            assert_eq!(ids(&scheduler.start_ready(0)), [2]);
            scheduler.report(JobId(2), Outcome::Done, 0).unwrap();
            assert_eq!(ids(&scheduler.start_ready(0)), [3]);
            scheduler.report(JobId(3), Outcome::Done, 0).unwrap();
            assert!(scheduler.is_idle());
        }
    }

    #[test]
    fn concurrency_limits_and_no_head_of_line_blocking() {
        let mut limits = Limits { global: 3, default_per_lane: 2, per_lane: HashMap::new() };
        limits.per_lane.insert(Lane::new("slow"), 1);
        let mut s = Scheduler::new(limits);
        s.add(vec![job(1, &[], "slow"), job(2, &[], "slow"), job(3, &[], "fast"), job(4, &[], "fast"), job(5, &[], "fast")]).unwrap();
        // slow takes one, the second slow job waits, fast fills the rest up to the global limit.
        assert_eq!(ids(&s.start_ready(0)), [1, 3, 4]);
        s.report(JobId(3), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [5]);
        s.report(JobId(1), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [2]);
    }

    fn sharing(limit: usize, lanes: &SharedLanes) -> Scheduler {
        Scheduler::sharing(Limits { per_lane: HashMap::from([(Lane::new("p"), limit)]), ..Limits::default() }, lanes)
    }

    #[test]
    fn a_lane_limit_holds_across_runs_that_share_it() {
        let lanes = SharedLanes::default();
        let (mut a, mut b) = (sharing(3, &lanes), sharing(3, &lanes));
        a.add((1..=5).map(|n| job(n, &[], "p")).collect()).unwrap();
        b.add(vec![job(1, &[], "p"), job(2, &[], "free"), job(3, &[], "p")]).unwrap();
        assert_eq!(ids(&a.start_ready(0)), [1, 2, 3]);
        assert_eq!(ids(&b.start_ready(0)), [2], "the provider's slots are taken; other lanes run");
        assert_eq!(b.summary().ready, 2, "queued, not failed");
        // The next free slot goes to the run that has none, then to whoever holds fewer.
        a.report(JobId(1), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&a.start_ready(0)), [] as [u64; 0]);
        assert_eq!(ids(&b.start_ready(0)), [1]);
        a.report(JobId(2), Outcome::Failed { error: "busy".into(), transient: true }, 0).unwrap();
        assert_eq!(ids(&b.start_ready(0)), [3], "a job waiting to be retried holds no slot");
        // A run that ends or is dropped gives its slots back.
        drop(b);
        assert_eq!(ids(&a.start_ready(0)), [4, 5]);
    }

    /// Whether `scheduler` last said that lane "p" waits for another run.
    fn told(scheduler: &mut Scheduler) -> Option<bool> {
        let said = scheduler.drain_events().into_iter().rev();
        said.filter_map(|event| match event {
            Event::LaneHeld { lane, held } if lane == Lane::new("p") => Some(held),
            _ => None,
        })
        .next()
    }

    #[test]
    fn a_run_says_when_its_jobs_wait_for_another_runs() {
        let lanes = SharedLanes::default();
        let (mut a, mut b) = (sharing(1, &lanes), sharing(1, &lanes));
        a.add(vec![job(1, &[], "p"), job(2, &[], "p")]).unwrap();
        b.add(vec![job(1, &[], "p")]).unwrap();
        assert_eq!(ids(&a.start_ready(0)), [1]);
        assert_eq!(told(&mut a), None, "its second job waits for its own first");
        assert!(b.start_ready(0).is_empty());
        assert_eq!(told(&mut b), Some(true));
        assert!(b.start_ready(0).is_empty());
        assert_eq!(told(&mut b), None, "said once");
        a.report(JobId(1), Outcome::Done, 0).unwrap();
        assert!(a.start_ready(0).is_empty());
        assert_eq!(told(&mut a), Some(true), "now it is the other's turn");
        assert_eq!(ids(&b.start_ready(0)), [1]);
        assert_eq!(told(&mut b), Some(false));
        // Cancelled, nothing of it waits any more.
        a.cancel(CancelScope::All);
        a.start_ready(0);
        assert_eq!(told(&mut a), Some(false));
    }

    #[test]
    fn a_limit_changed_while_runs_wait_holds_for_all_of_them() {
        let lanes = SharedLanes::default();
        let (mut a, mut b) = (sharing(1, &lanes), Scheduler::sharing(Limits::default(), &lanes));
        a.add((1..=6).map(|n| job(n, &[], "p")).collect()).unwrap();
        b.add((1..=6).map(|n| job(n, &[], "p")).collect()).unwrap();
        lanes.set_limit("p", Some(1));
        assert_eq!(ids(&a.start_ready(0)), [1]);
        assert!(b.start_ready(0).is_empty(), "a run that knew no limit keeps to it too");
        let mut freed = Box::pin(b.slot_freed());
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(freed.as_mut().poll(&mut cx).is_pending());
        lanes.set_limit("p", Some(1));
        assert!(freed.as_mut().poll(&mut cx).is_pending(), "nothing changed");
        lanes.set_limit("p", Some(3));
        assert!(freed.as_mut().poll(&mut cx).is_ready(), "a waiting run looks again");
        drop(freed);
        assert_eq!(ids(&b.start_ready(0)), [1, 2]);
        // Lowered: what runs carries on, and nothing starts until there is room.
        lanes.set_limit("p", Some(2));
        b.report(JobId(1), Outcome::Done, 0).unwrap();
        assert!(a.start_ready(0).is_empty() && b.start_ready(0).is_empty());
        b.report(JobId(2), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&b.start_ready(0)), [3]);
        // Taken away: each run keeps to the general limit of its own.
        lanes.set_limit("p", None);
        assert_eq!((a.start_ready(0).len(), b.start_ready(0).len()), (3, 3));
        // Set again, what runs already counts.
        lanes.set_limit("p", Some(0));
        a.report(JobId(1), Outcome::Done, 0).unwrap();
        assert!(a.start_ready(0).is_empty());
    }

    #[test]
    fn two_runs_that_need_the_same_two_providers_both_end() {
        // Each run's second job needs its first, on the other provider: with slots held while
        // waiting for the next one, the two would block each other for good.
        let lanes = SharedLanes::default();
        lanes.set_limit("p", Some(1));
        lanes.set_limit("q", Some(1));
        let (mut a, mut b) = (sharing(1, &lanes), sharing(1, &lanes));
        a.add(vec![job(1, &[], "p"), job(2, &[1], "q"), job(3, &[2], "p")]).unwrap();
        b.add(vec![job(1, &[], "q"), job(2, &[1], "p"), job(3, &[2], "q")]).unwrap();
        for _ in 0..12 {
            for run in [&mut a, &mut b] {
                for start in run.start_ready(0) {
                    run.report(start.job, Outcome::Done, 0).unwrap();
                }
            }
        }
        assert!(a.is_idle() && b.is_idle(), "{:?} {:?}", a.summary(), b.summary());
    }

    #[test]
    fn a_paused_or_cancelled_run_does_not_hold_up_another() {
        let lanes = SharedLanes::default();
        let (mut a, mut b) = (sharing(2, &lanes), sharing(2, &lanes));
        a.add((1..=4).map(|n| job(n, &[], "p")).collect()).unwrap();
        b.add(vec![job(1, &[], "p")]).unwrap();
        assert_eq!(a.start_ready(0).len(), 2);
        assert!(b.start_ready(0).is_empty());
        b.set_paused(true);
        assert!(b.start_ready(0).is_empty());
        a.report(JobId(1), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&a.start_ready(0)), [3]);
        b.set_paused(false);
        assert!(b.start_ready(0).is_empty());
        b.cancel(CancelScope::All);
        assert!(b.start_ready(0).is_empty());
        a.report(JobId(2), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&a.start_ready(0)), [4]);
    }

    #[test]
    fn transient_failures_retry_with_backoff_and_a_stable_key() {
        let mut s = sched();
        let retry = RetryPolicy { max_attempts: 3, base_delay_ms: 1000, max_delay_ms: 60_000 };
        s.add(vec![JobSpec { retry, ..job(1, &[], "fal") }, job(2, &[1], "fal")]).unwrap();
        let first = s.start_ready(0);
        assert_eq!(first[0].attempt, 1);
        s.report(JobId(1), Outcome::Failed { error: "rate limited".into(), transient: true }, 10).unwrap();
        let wake = s.next_wakeup_ms().unwrap();
        assert!((10 + 750..=10 + 1000).contains(&wake), "{wake}");
        assert!(s.start_ready(wake - 1).is_empty(), "not before the backoff ends");
        let second = s.start_ready(wake);
        assert_eq!((second[0].attempt, &second[0].idempotency_key), (2, &first[0].idempotency_key));
        s.report(JobId(1), Outcome::Failed { error: "timeout".into(), transient: true }, wake).unwrap();
        let third = s.start_ready(s.next_wakeup_ms().unwrap());
        assert_eq!(third[0].attempt, 3);
        s.report(JobId(1), Outcome::Failed { error: "timeout".into(), transient: true }, 0).unwrap();
        assert_eq!(s.state(JobId(1)), Some(&JobState::Failed { error: "timeout".into() }), "attempts exhausted");
        assert_eq!(s.state(JobId(2)), Some(&JobState::Skipped { because: JobId(1) }));
        assert!(s.is_idle());
        let retries = s.drain_events().into_iter().filter(|e| matches!(e, Event::Retrying { .. })).count();
        assert_eq!(retries, 2);
    }

    #[test]
    fn permanent_failure_skips_downstream_but_not_siblings() {
        let mut s = sched();
        s.add(vec![job(1, &[], "a"), job(2, &[1], "a"), job(3, &[2], "a"), job(4, &[], "a"), job(5, &[4, 3], "a")]).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [1, 4]);
        s.report(JobId(1), Outcome::Failed { error: "content blocked".into(), transient: false }, 0).unwrap();
        assert_eq!(s.state(JobId(2)), Some(&JobState::Skipped { because: JobId(1) }));
        assert_eq!(s.state(JobId(3)), Some(&JobState::Skipped { because: JobId(2) }));
        assert_eq!(s.state(JobId(5)), Some(&JobState::Skipped { because: JobId(3) }));
        s.report(JobId(4), Outcome::Done, 0).unwrap();
        assert!(s.is_idle());
        assert_eq!(s.summary(), Summary { done: 1, failed: 1, skipped: 3, ..Summary::default() });
    }

    #[test]
    fn cancellation() {
        let mut s = sched();
        s.add(vec![job(1, &[], "a"), job(2, &[1], "a"), job(3, &[], "b"), job(4, &[], "c")]).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [1, 3, 4]);
        // Cancelling a running job asks it to stop and cancels its downstream at once.
        assert_eq!(s.cancel(CancelScope::Jobs(vec![JobId(1)])), [JobId(1)]);
        assert_eq!(s.state(JobId(2)), Some(&JobState::Cancelled));
        assert_eq!(s.cancel(CancelScope::Jobs(vec![JobId(1)])), Vec::<JobId>::new(), "asked once");
        // A failure after a cancel request is a cancellation, not a retry.
        s.report(JobId(1), Outcome::Failed { error: "aborted".into(), transient: true }, 0).unwrap();
        assert_eq!(s.state(JobId(1)), Some(&JobState::Cancelled));
        // Work that finished despite the request counts as done.
        assert_eq!(s.cancel(CancelScope::All), [JobId(3), JobId(4)]);
        s.report(JobId(3), Outcome::Done, 0).unwrap();
        s.report(JobId(4), Outcome::Cancelled, 0).unwrap();
        assert_eq!(s.state(JobId(3)), Some(&JobState::Done));
        assert_eq!(s.state(JobId(4)), Some(&JobState::Cancelled));
        assert!(s.is_idle());
        assert!(s.cancel(CancelScope::Jobs(vec![JobId(99)])).is_empty());
    }

    #[test]
    fn cancel_all_labels_every_job_cancelled_whatever_the_order() {
        for specs in [vec![job(1, &[], "a"), job(2, &[1], "a")], vec![job(2, &[1], "a"), job(1, &[], "a")]] {
            let mut s = sched();
            s.add(specs).unwrap();
            assert!(s.cancel(CancelScope::All).is_empty());
            assert_eq!(s.state(JobId(1)), Some(&JobState::Cancelled));
            assert_eq!(s.state(JobId(2)), Some(&JobState::Cancelled));
        }
    }

    #[test]
    fn requeue_failed_and_skipped_jobs() {
        let mut s = sched();
        s.add(vec![job(1, &[], "a"), job(2, &[1], "a"), job(3, &[], "a")]).unwrap();
        s.start_ready(0);
        s.report(JobId(1), Outcome::Failed { error: "x".into(), transient: false }, 0).unwrap();
        s.report(JobId(3), Outcome::Done, 0).unwrap();
        let k = |id: u64| (JobId(id), format!("nodecraft:run1:{id}:retry1"));
        assert_eq!(s.requeue(&[k(2)]), Err(SchedulerError::InputNotRequeued { job: JobId(2), dep: JobId(1) }));
        assert_eq!(s.requeue(&[k(3)]), Err(SchedulerError::NotFinished(JobId(3))), "done jobs aren't retried");
        s.requeue(&[k(2), k(1)]).unwrap();
        assert_eq!(s.state(JobId(2)), Some(&JobState::Waiting));
        let st = s.start_ready(0);
        assert_eq!((ids(&st), st[0].attempt), (vec![1], 1), "fresh attempts");
        assert_eq!(st[0].idempotency_key, "nodecraft:run1:1:retry1", "a new key, so the provider starts afresh");
        s.report(JobId(1), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [2]);
        s.report(JobId(2), Outcome::Done, 0).unwrap();
        assert!(s.is_idle());
    }

    #[test]
    fn pause_and_forget() {
        let mut s = sched();
        s.add(vec![job(1, &[], "a"), job(2, &[], "a")]).unwrap();
        s.set_paused(true);
        assert!(s.start_ready(0).is_empty());
        s.set_paused(false);
        assert_eq!(ids(&s.start_ready(0)), [1, 2]);
        s.report(JobId(1), Outcome::Done, 0).unwrap();
        s.forget_finished();
        assert_eq!(s.state(JobId(1)), None);
        assert!(s.state(JobId(2)).is_some());
        assert!(matches!(s.add(vec![job(3, &[1], "a")]), Err(SchedulerError::UnknownDependency { .. })));
    }

    #[test]
    fn reusing_a_forgotten_id_is_safe() {
        let mut s = sched();
        s.add(vec![job(1, &[], "a"), job(3, &[], "b"), job(2, &[1], "a")]).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [1, 3]);
        s.cancel(CancelScope::Jobs(vec![JobId(2)]));
        s.forget_finished();
        s.add(vec![job(4, &[], "c"), job(2, &[4], "a")]).unwrap();
        // The old upstream (1) finishing or failing must not touch the new job 2.
        s.report(JobId(1), Outcome::Failed { error: "x".into(), transient: false }, 0).unwrap();
        assert_eq!(s.state(JobId(2)), Some(&JobState::Waiting));
        s.report(JobId(3), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [4]);
        s.report(JobId(4), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [2], "runs only after its own input");
    }

    #[test]
    fn reusing_the_id_of_a_forgotten_done_input_is_safe() {
        let mut s = sched();
        s.add(vec![job(1, &[], "a"), job(3, &[], "b"), job(2, &[1, 3], "c")]).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [1, 3]);
        s.report(JobId(1), Outcome::Done, 0).unwrap();
        s.forget_finished();
        s.add(vec![job(1, &[], "a")]).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [1]);
        s.report(JobId(1), Outcome::Failed { error: "unrelated".into(), transient: false }, 0).unwrap();
        s.report(JobId(3), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [2], "both real inputs are done; the new job 1 is unrelated");
    }

    /// 100k independent jobs through the driver's loop shape: must stay roughly linear.
    #[test]
    fn scales_to_many_jobs() {
        let n = 100_000u64;
        let mut s = sched();
        s.add((0..n).map(|i| job(i, &[], if i % 2 == 0 { "a" } else { "b" })).collect()).unwrap();
        let started_at = std::time::Instant::now();
        let mut running = Vec::new();
        let mut done = 0;
        while !s.is_idle() {
            running.extend(s.start_ready(0));
            let _ = s.next_wakeup_ms();
            if let Some(r) = running.pop() {
                s.report(r.job, Outcome::Done, 0).unwrap();
                done += 1;
            }
            s.drain_events();
        }
        assert_eq!(done, n);
        // Generous for debug builds on slow CI; the quadratic version took minutes.
        assert!(started_at.elapsed() < std::time::Duration::from_secs(30), "{:?}", started_at.elapsed());
    }

    #[test]
    fn cancelling_a_job_in_backoff() {
        let mut s = sched();
        s.add(vec![JobSpec { retry: RetryPolicy::default(), ..job(1, &[], "a") }]).unwrap();
        s.start_ready(0);
        s.report(JobId(1), Outcome::Failed { error: "busy".into(), transient: true }, 0).unwrap();
        assert!(s.cancel(CancelScope::All).is_empty());
        assert_eq!(s.state(JobId(1)), Some(&JobState::Cancelled));
        assert!(s.start_ready(u64::MAX).is_empty());
        assert_eq!(s.next_wakeup_ms(), None);
    }

    #[test]
    fn invalid_additions_change_nothing() {
        let mut s = sched();
        s.add(vec![job(1, &[], "a")]).unwrap();
        for bad in [
            vec![job(1, &[], "a")],
            vec![job(2, &[], "a"), job(2, &[], "a")],
            vec![job(2, &[7], "a")],
            vec![job(2, &[2], "a")],
            vec![job(2, &[3], "a"), job(3, &[2], "a")],
            vec![job(2, &[1], "a"), job(3, &[4], "a"), job(4, &[5], "a"), job(5, &[3], "a")],
        ] {
            assert!(s.add(bad.clone()).is_err(), "{bad:?}");
            assert_eq!(s.summary().unfinished(), 1);
        }
        assert_eq!(s.add(vec![job(2, &[2], "a")]), Err(SchedulerError::Cycle(JobId(2))));
        let too_many = JobSpec { deps: vec![JobId(1); MAX_DEPS + 1], ..job(9, &[], "a") };
        assert!(matches!(s.add(vec![too_many]), Err(SchedulerError::TooManyDeps { .. })));
        assert_eq!(s.report(JobId(1), Outcome::Done, 0), Err(SchedulerError::NotRunning(JobId(1))));
        assert_eq!(s.report(JobId(42), Outcome::Done, 0), Err(SchedulerError::UnknownJob(JobId(42))));
    }

    #[test]
    fn later_additions_see_finished_jobs() {
        let mut s = sched();
        s.add(vec![job(1, &[], "a"), job(2, &[], "a")]).unwrap();
        s.start_ready(0);
        s.report(JobId(1), Outcome::Done, 0).unwrap();
        s.report(JobId(2), Outcome::Failed { error: "x".into(), transient: false }, 0).unwrap();
        s.add(vec![job(3, &[1], "a"), job(4, &[2], "a"), job(5, &[4], "a"), job(6, &[3], "a")]).unwrap();
        assert_eq!(s.state(JobId(4)), Some(&JobState::Skipped { because: JobId(2) }));
        assert_eq!(s.state(JobId(5)), Some(&JobState::Skipped { because: JobId(4) }));
        assert_eq!(ids(&s.start_ready(0)), [3]);
        s.report(JobId(3), Outcome::Done, 0).unwrap();
        assert_eq!(ids(&s.start_ready(0)), [6]);
    }

    #[test]
    fn backoff_delays() {
        let p = RetryPolicy { max_attempts: 10, base_delay_ms: 1000, max_delay_ms: 8000 };
        for (attempt, full) in [(2, 1000), (3, 2000), (4, 4000), (5, 8000), (6, 8000)] {
            let d = p.delay_ms(attempt, 7);
            assert!((full * 3 / 4..=full).contains(&d), "attempt {attempt}: {d}");
        }
        let huge = RetryPolicy { max_attempts: u32::MAX, base_delay_ms: u64::MAX, max_delay_ms: u64::MAX };
        assert!(huge.delay_ms(u32::MAX, 1) > 0);
        assert_eq!(RetryPolicy::NEVER.delay_ms(2, 1), 0);
    }

    /// Random DAGs, limits and outcomes, checking the invariants after every step.
    #[test]
    fn random_runs_keep_the_invariants() {
        let mut seed = 0x1234_5678_9abc_def1_u64;
        let mut rnd = move |n: u64| {
            seed = splitmix(seed);
            seed % n.max(1)
        };
        for _ in 0..300 {
            let n = 1 + rnd(40);
            let lanes = ["a", "b", "c"];
            let mut limits = Limits { global: 1 + rnd(5) as usize, default_per_lane: 1 + rnd(3) as usize, per_lane: HashMap::new() };
            limits.per_lane.insert(Lane::new("a"), 1);
            let specs: Vec<JobSpec> = (0..n)
                .map(|i| {
                    let deps: Vec<JobId> = (0..i).filter(|_| rnd(5) == 0).map(JobId).collect();
                    let retry = RetryPolicy { max_attempts: 1 + rnd(3) as u32, base_delay_ms: rnd(50), max_delay_ms: 100 };
                    JobSpec { id: JobId(i), deps, lane: Lane::new(lanes[rnd(3) as usize]), retry, idempotency_key: format!("k{i}") }
                })
                .collect();
            let mut s = Scheduler::new(limits.clone());
            // Half the jobs up front, the rest while the first ones run.
            let split = specs.len() / 2;
            s.add(specs[..split].to_vec()).unwrap();
            let mut late = Some(specs[split..].to_vec());
            let mut now = 0u64;
            let mut running: Vec<Start> = Vec::new();
            let mut keys: HashMap<JobId, String> = HashMap::new();
            let mut steps = 0;
            while !s.is_idle() || late.is_some() {
                steps += 1;
                assert!(steps < 10_000, "no progress");
                for st in s.start_ready(now) {
                    // Dependencies are done before a job starts.
                    let spec = &specs[st.job.0 as usize];
                    assert!(spec.deps.iter().all(|d| s.state(*d) == Some(&JobState::Done)));
                    assert_eq!(keys.entry(st.job).or_insert_with(|| st.idempotency_key.clone()), &st.idempotency_key);
                    running.push(st);
                }
                // Limits hold.
                assert!(running.len() <= limits.global);
                for lane in lanes {
                    let on = running.iter().filter(|r| r.lane.0 == lane).count();
                    assert!(on <= limits.lane(lane), "lane {lane}: {on}");
                }
                if steps == 3
                    && let Some(rest) = late.take()
                {
                    s.add(rest).unwrap();
                }
                match rnd(12) {
                    0 => {
                        let target = JobId(rnd(n));
                        for id in s.cancel(CancelScope::Jobs(vec![target])) {
                            assert!(running.iter().any(|r| r.job == id));
                        }
                    }
                    1 if rnd(10) == 0 => {
                        for id in s.cancel(CancelScope::All) {
                            assert!(running.iter().any(|r| r.job == id));
                        }
                    }
                    _ if !running.is_empty() => {
                        let r = running.swap_remove(rnd(running.len() as u64) as usize);
                        let outcome = match rnd(6) {
                            0 => Outcome::Failed { error: "x".into(), transient: rnd(2) == 0 },
                            1 => Outcome::Cancelled,
                            _ => Outcome::Done,
                        };
                        s.report(r.job, outcome, now).unwrap();
                    }
                    _ => now = s.next_wakeup_ms().unwrap_or(now).max(now + 1),
                }
            }
            assert!(running.is_empty());
            assert_eq!(s.summary().unfinished(), 0, "the idle counter agrees with the states");
            // Every job ended exactly once; skipped jobs have an unsuccessful dependency.
            let events = s.drain_events();
            for spec in &specs {
                let ends = events
                    .iter()
                    .filter(|e| match e {
                        Event::Done { job } | Event::Failed { job, .. } | Event::Cancelled { job } | Event::Skipped { job, .. } => *job == spec.id,
                        _ => false,
                    })
                    .count();
                assert_eq!(ends, 1, "{:?}", spec.id);
                if let Some(JobState::Skipped { because }) = s.state(spec.id) {
                    assert!(spec.deps.contains(because));
                    assert_ne!(s.state(*because), Some(&JobState::Done));
                }
            }
        }
    }
}
