//! Jobs that failed here although their provider accepted them and may still finish them, or may
//! have run them (no connection until the deadline, a download that broke off, a key that was
//! revoked meanwhile). What the provider gave us to ask by is all that is left of the money, so
//! the host keeps it: a later run whose job asks for exactly the same follows it instead of
//! buying another, and a paid one is saved in the journal and followed at the next launch too.
//!
//! Following a handle sends nothing, so it is kept for every provider. A job with no handle (its
//! reply was lost on submit) is sent again under its old key, which only a provider that answers
//! a key it knows with the job it already has allows; the runner says which
//! ([`crate::jobs::Billed::resend`]).
use super::{Active, Shared, lock};
use crate::Session;
use crate::jobs::JobBudget;
use crate::run_journal::Submitted;
use nodecraft_exec::cost::Charge;
use nodecraft_exec::scheduler::{JobId, JobSpec as Scheduled};
use nodecraft_types::NodeId;

/// Most of these jobs kept; the oldest goes first. Its charge stays in the usage log.
const MAX_UNFINISHED: usize = 1024;

/// One such job. `entry.key` is the key the provider got, whatever its generation was.
#[derive(Clone)]
pub(super) struct Unfinished {
    pub(super) entry: Submitted,
    /// Whether the next launch follows it: it cost something, and there is something to follow.
    pub(super) saved: bool,
}

/// How a job that failed is worth asking for again, for its card.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Left {
    /// The provider accepted it.
    Accepted,
    /// It may have been accepted; its reply was lost.
    Lost,
}

impl Left {
    /// `headless`: nothing outlives the run, so there is no running the card again to get it.
    pub(super) fn note(self, headless: bool) -> &'static str {
        match self {
            Self::Accepted if headless => "the provider may still finish it and charge for it; look for it in your account there before running it again",
            Self::Lost if headless => "it may have been charged; look for it in your account at the provider before running it again",
            Self::Accepted => "the provider may still finish it. Run this card again, unchanged, to get the result without paying twice",
            Self::Lost => "it may have been charged. Run this card again, unchanged, to get its result without paying twice",
        }
    }
}

impl Unfinished {
    /// A restored job the host stops following for now.
    pub(super) fn restored(entry: Submitted) -> Self {
        let key = entry.sent_key();
        Self { entry: Submitted { key, generation: 0, launches: 0, ..entry }, saved: true }
    }

    /// Whether the provider can be asked for it, rather than sent it again.
    pub(super) fn followable(&self) -> bool {
        !self.entry.handle.remote_id.is_empty() || self.entry.staged.is_some()
    }

    /// Whether asking for it again still settles its charge: one with nothing to follow isn't
    /// waited for, so a person may have decided its charge meanwhile.
    fn undecided(&self, budget: &JobBudget) -> bool {
        self.followable()
            || self.entry.estimate.is_none()
            || lock(&budget.log).charge_target(&self.entry.target, &self.entry.key).is_some_and(|charge| charge.status != Charge::Actual)
    }
}

impl Shared {
    pub(super) fn keep_unfinished(&mut self, job: Unfinished) {
        self.unfinished.retain(|kept| (&kept.entry.target, &kept.entry.key) != (&job.entry.target, &job.entry.key));
        if self.unfinished.len() >= MAX_UNFINISHED {
            self.unfinished.remove(0);
        }
        self.unfinished.push(job);
    }
}

/// Finds the job `spec` was already asked for as, for `node`'s card, and makes `spec` that job:
/// under its key and with its seeds. It is kept no longer; [`let_go`] puts it back if the job
/// ends without the provider having been asked.
pub(super) fn recall(session: &Session, active: &mut Active, budget: &JobBudget, node: NodeId, spec: &mut Scheduled) -> Option<Unfinished> {
    let target = active.run.binding(spec.id).ok()?.target().clone();
    let request = active.run.job_request(spec.id)?;
    let project = session.document().id();
    let plugin = session.plugins().provider(target.adapter()).map(|p| crate::run_journal::PluginGrant::of(&p.stamp));
    let mut shared = lock(&active.shared);
    shared.unfinished.retain(|job| job.undecided(budget));
    let run = &mut active.run;
    let same = |job: &Unfinished| job.entry.target == target && job.entry.plugin == plugin && job.entry.project == project;
    let asked = |job: &Unfinished| job.entry.request.as_ref().filter(|asked| asked.digest == request.digest).map(|asked| asked.drawn.clone());
    // The very job a partial result kept the key of, or one that asked for the same for the same
    // card. Free work is simply done again.
    let kept = shared.unfinished.iter().position(|job| same(job) && job.entry.key == spec.idempotency_key);
    let index = match kept {
        Some(index) => {
            if let Some((key, drawn)) = shared.unfinished.get(index).and_then(|job| Some((&job.entry.key, asked(job)?))) {
                run.job_again(spec.id, key, &drawn);
            }
            index
        }
        None => shared.unfinished.iter().position(|job| {
            same(job)
                && job.entry.priced
                && (job.entry.canvas, job.entry.node) == (active.canvas, node)
                && asked(job).is_some_and(|drawn| run.job_again(spec.id, &job.entry.key, &drawn))
        })?,
    };
    let job = shared.unfinished.remove(index);
    spec.idempotency_key.clone_from(&job.entry.key);
    Some(job)
}

/// Keeps what is left of `job`, which ended without a result, before the run lets go of it; what
/// its card should say, if running it again can still get a result that may be paid for.
pub(super) fn let_go(active: &mut Active, job: JobId) -> Option<Left> {
    if !active.provider_jobs.contains(&job) {
        return None;
    }
    let recalled = active.recalled.remove(&job);
    let Some(billed) = active.runner.provider.take_billed(job) else {
        // Never asked for (cancelled while it waited, say): kept as it was.
        if let Some(kept) = recalled.filter(|_| !active.runner.provider.is_over(job)) {
            lock(&active.shared).keep_unfinished(kept);
            active.journal_changed = true;
        }
        return None;
    };
    if billed.resend {
        active.run.job_may_be_billed(job, &billed.key);
    }
    // An answer that can't be used is asked for once more, not forever.
    if billed.unusable && recalled.is_some() {
        return None;
    }
    let template = lock(&active.templates).get(&job).cloned()?;
    let mut shared = lock(&active.shared);
    let staged = shared.staging.get(&(active.seq, job)).and_then(|entry| entry.staged.clone()).filter(|_| billed.handle.is_none());
    let left = if billed.handle.is_some() { Left::Accepted } else { Left::Lost };
    let priced = template.priced;
    if !priced && left == Left::Lost {
        return None;
    }
    let handle = billed.handle.unwrap_or_else(|| template.handle.clone());
    let mut kept = Unfinished { entry: Submitted { key: billed.key, generation: 0, handle, staged, launches: 0, ..template }, saved: false };
    kept.saved = priced && kept.followable();
    shared.keep_unfinished(kept);
    drop(shared);
    active.journal_changed = true;
    priced.then_some(left)
}
