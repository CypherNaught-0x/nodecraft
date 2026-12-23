//! What may have been billed and nobody has settled yet: what the bar's "needs you" counts, and what the
//! queue asks for.
//!
//! The usage log decides, not the queue's rows: a charge stays after its job was cleared, gave way to
//! newer ones, or belongs to an earlier start of NodeCraft, and goes once a person has settled it
//! (`usage.resolve_unresolved`). A job whose price was never known has no charge there; its row in the
//! queue is what is left of it.
use super::super::*;
use nodecraft_engine::run_jobs::JobView;
use nodecraft_exec::cost::UsageLog;

/// The browser keeps its log only as long as its tab, and has no panel to settle a charge in. There a
/// job's row stands for its charge, until it is cleared.
const SETTLES: bool = cfg!(not(target_arch = "wasm32"));

/// Whether `job` ended, and may have been billed without anybody knowing. The run host notes on each job
/// what the usage log says of it ([`JobView::charge`]): the log keeps a charge open that a provider
/// refused without proving that it took nothing. Where it says nothing, how the job ended decides.
pub(in crate::app) fn is_open(job: &JobView) -> bool {
    if !job.state.is_final() {
        return false;
    }
    match job.charge {
        Some(charge) if charge.moved || charge.released => false,
        Some(charge) if charge.unresolved.is_some() => true,
        Some(charge) if charge.settled.is_some() => false,
        _ => job.priced && job.may_have_been_charged(),
    }
}

#[derive(Default)]
pub(in crate::app) struct OpenCharges {
    /// The log they were counted in: it is another one once anything in it changed.
    log: Option<Arc<UsageLog>>,
    count: usize,
}

impl OpenCharges {
    pub fn read(&mut self, session: &Session) {
        let now = session.usage_log().filter(|_| SETTLES);
        let same = match (&self.log, now) {
            (Some(old), Some(now)) => Arc::ptr_eq(old, now),
            (old, now) => old.is_none() && now.is_none(),
        };
        if same {
            return;
        }
        let open = now.map(|log| log.unresolved_charges()).unwrap_or_default();
        self.count = open.iter().filter(|charge| charge.entry.cost.micros > 0).count();
        self.log = now.cloned();
    }

    pub fn count(&self) -> usize {
        self.count
    }

    /// How many wait for a decision: those of the log, and those of `jobs` it has no charge of.
    pub fn waiting<'a>(&self, jobs: impl Iterator<Item = &'a JobView>) -> usize {
        let counted = |job: &JobView| self.log.is_some() && job.charge.is_some_and(|charge| charge.unresolved.is_some());
        self.count + jobs.filter(|job| is_open(job) && !counted(job)).count()
    }
}
