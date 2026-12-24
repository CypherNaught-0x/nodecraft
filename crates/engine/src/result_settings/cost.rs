//! What a result cost, from the charges this computer recorded. A result keeps the keys its jobs were
//! sent and charged under ([`Generation::job_keys`]), those of earlier runs and of the cards inside a
//! Technique among them, so a charge is matched exactly and never by its time, model or price. An
//! older result has no keys. Its id is made from the run that recorded it, as those keys are
//! ([`job_behind`]), so that run's charges are found, but not those of a run before it: what is
//! missing then is said not to be known, never not to exist.
use super::*;
use crate::run_cmds::UsageSnapshot;
use nodecraft_exec::cost::{Basis, Charge, format_money};
use nodecraft_exec::run::{job_behind, run_of_key};
use nodecraft_types::Money;
use std::collections::{BTreeSet, HashMap};

/// The charges recorded for the model calls that made a result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct Cost {
    /// All of them together, one amount per currency; empty when none is recorded.
    pub amounts: Vec<Money>,
    /// How many model calls the result took; 0 when it took none or that isn't known.
    pub sent: usize,
    /// How many model calls the amounts are for.
    pub calls: usize,
    /// Some of it is NodeCraft's own price for the calls: the provider didn't say what it took.
    pub estimated: bool,
    /// Whether some of it was charged isn't settled.
    pub open: bool,
    /// Calls that were sent without a known price, so nothing is counted for them.
    pub unpriced: usize,
    /// Whether every model call behind the result is known, so that one without a charge has none
    /// on this computer. If not, it may have been charged in a run nothing ties to the result.
    pub traced: bool,
    /// All of that as a sentence.
    pub says: String,
}

/// What `generation` of the card `node` cost.
pub(super) fn of(c: &Context<'_>, node: &Node, generation: &Generation) -> Cost {
    let traced = generation.job_keys.is_some() || (generation.settings.is_empty() && !read::calls_models(c, node));
    // A Technique has no settings of its own: its calls are those of the cards inside it.
    let sent = if generation.settings.is_empty() { generation.job_keys.as_ref().map_or(0, Vec::len) } else { generation.settings.len() };
    let mut cost = Cost { amounts: Vec::new(), sent, calls: 0, estimated: false, open: false, unpriced: 0, traced, says: String::new() };
    let log = c.resources.get::<UsageSnapshot>().map(|usage| &usage.0);
    let keys: Option<BTreeSet<_>> = generation.job_keys.as_ref().map(|keys| keys.iter().filter_map(|key| run_of_key(key)).collect());
    let mut jobs = BTreeSet::new();
    // A log holds many charges of few runs; each run is asked about once.
    let mut runs: HashMap<String, bool> = HashMap::new();
    let mut behind = |key: &str, id: NodeId| {
        if let Some(keys) = &keys {
            // A charge may be under a key made from the job's own, for a retry.
            return run_of_key(key).filter(|job| keys.contains(job));
        }
        let run = key.rsplit_once(':').map_or(key, |(run, _)| run);
        if id != node.id || runs.get(run) == Some(&false) {
            return None;
        }
        let job = job_behind(key, id, generation.id);
        runs.insert(run.to_owned(), job.is_some());
        job
    };
    for entry in log.iter().flat_map(|log| log.entries().chain(log.pending())) {
        let Some(job) = behind(&entry.idempotency_key, entry.node) else { continue };
        jobs.insert(job);
        match entry.status {
            Charge::Actual => cost.estimated |= entry.basis.is_none(),
            Charge::Estimate | Charge::Unresolved => cost.open = true,
        }
        cost.estimated |= entry.basis == Some(Basis::Measured);
        match cost.amounts.iter_mut().find(|sum| sum.currency == entry.cost.currency) {
            Some(sum) => sum.micros = sum.micros.saturating_add(entry.cost.micros),
            None => cost.amounts.push(entry.cost),
        }
    }
    cost.calls = jobs.len();
    for job in log.iter().flat_map(|log| log.unpriced()) {
        // Counted once, and not when it has a charge after all.
        cost.unpriced = cost.unpriced.saturating_add(usize::from(behind(&job.idempotency_key, job.node).is_some_and(|job| jobs.insert(job))));
    }
    cost.says = says(&cost);
    cost
}

/// `cost` in words.
fn says(cost: &Cost) -> String {
    if cost.amounts.is_empty() {
        return match (cost.unpriced, cost.traced) {
            (1.., _) => "The provider didn\u{2019}t say what it cost",
            (0, true) => "No charge recorded on this computer",
            (0, false) => "Not known: no charge here can be tied to this result. It may have been charged in an earlier run.",
        }
        .into();
    }
    let amounts = cost.amounts.iter().map(|amount| format_money(*amount)).collect::<Vec<_>>().join(" + ");
    let mut says = amounts;
    if cost.open {
        says.push_str(", not settled yet");
    } else if cost.estimated {
        says.push_str(", estimated");
    }
    let (calls, known) = (cost.sent, cost.calls.saturating_add(cost.unpriced));
    if calls == 0 {
        // Nothing says how many there were.
    } else if known > calls {
        // The variations of an older run share its charges, and nothing says which made this one;
        // and a job that failed may have been charged besides those that made the result.
        says.push_str(&format!(", for all {known} model calls {}", if cost.traced { "made for it" } else { "of its run" }));
    } else if cost.calls < calls {
        says.push_str(&format!(", for {} of its {calls} model calls", cost.calls));
        if !cost.traced && known < calls {
            says.push_str("; the others may have been charged in an earlier run");
        }
    }
    says
}
