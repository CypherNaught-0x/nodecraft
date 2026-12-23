//! What may have been billed and nobody has settled yet: what the bar's "needs you" counts, and what the
//! queue asks for.
//!
//! The usage log decides, not the queue's rows: a charge stays after its job was cleared, gave way to
//! newer ones, or belongs to an earlier start of NodeCraft, and goes once a person has settled it
//! (`usage.resolve_unresolved`). A job whose price was never known has no charge there; its row in the
//! queue is what is left of it.
use super::super::*;
use nodecraft_engine::run_jobs::{JobState, JobView};
use nodecraft_exec::cost::UsageLog;

/// The browser keeps its log only as long as its tab, and has no panel to settle a charge in. There a
/// job's row stands for its charge, until it is cleared.
const SETTLES: bool = cfg!(not(target_arch = "wasm32"));

#[derive(Default)]
pub(in crate::app) struct OpenCharges {
    /// The log they were read from: it is another one once anything in it changed.
    log: Option<Arc<UsageLog>>,
    /// The card of each.
    cards: Vec<NodeId>,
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
        self.cards = open.iter().filter(|charge| charge.entry.cost.micros > 0).map(|charge| charge.entry.node).collect();
        self.log = now.cloned();
    }

    pub fn count(&self) -> usize {
        self.cards.len()
    }

    /// Whether the log says how `job`'s charge stands.
    fn knows(&self, job: &JobView) -> bool {
        SETTLES && self.log.is_some() && job.estimate.is_some()
    }

    /// Whether `job` ended without anyone knowing what it cost, and nobody has settled that since. The log
    /// keeps a charge open that a provider refused without proving that it took nothing.
    pub fn has(&self, job: &JobView) -> bool {
        let stopped = matches!(job.state, JobState::Failed { .. } | JobState::Cancelled);
        job.priced && if self.knows(job) { stopped && job.sent && self.cards.contains(&job.node) } else { job.may_have_been_charged() }
    }

    /// How many wait for a decision: those of the log, and `jobs` it says nothing about.
    pub fn waiting<'a>(&self, jobs: impl Iterator<Item = &'a JobView>) -> usize {
        self.count() + jobs.filter(|job| self.has(job) && !self.knows(job)).count()
    }
}
