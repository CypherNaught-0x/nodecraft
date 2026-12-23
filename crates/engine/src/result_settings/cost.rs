//! What a result cost, from the charges this computer recorded. A result's id is made from the run
//! that recorded it and so are the keys its jobs were charged under, so a charge is matched exactly
//! ([`nodecraft_exec::run::job_behind`]) and never by its time, model or price.
use super::*;
use crate::run_cmds::UsageSnapshot;
use nodecraft_exec::cost::{Basis, Charge, format_money};
use nodecraft_types::Money;
use std::collections::{BTreeSet, HashMap};

/// The charges recorded for the run that made a result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct Cost {
    /// All of them together, one amount per currency; empty when none is recorded.
    pub amounts: Vec<Money>,
    /// How many model calls they are for.
    pub calls: usize,
    /// Some of it is NodeCraft's own price for the calls: the provider didn't say what it took.
    pub estimated: bool,
    /// Whether some of it was charged isn't settled.
    pub open: bool,
    /// Calls that were sent without a known price, so nothing is counted for them.
    pub unpriced: usize,
    /// All of that as a sentence.
    pub says: String,
}

/// What the run that made `found` cost.
pub(super) fn of(c: &Context<'_>, id: NodeId, generation: &Generation) -> Cost {
    let mut cost = Cost { amounts: Vec::new(), calls: 0, estimated: false, open: false, unpriced: 0, says: String::new() };
    let log = c.resources.get::<UsageSnapshot>().map(|usage| &usage.0);
    let mut jobs = BTreeSet::new();
    // A log holds many charges of few runs; each run is asked about once.
    let mut runs: HashMap<String, bool> = HashMap::new();
    let mut behind = |key: &str| {
        let run = key.rsplit_once(':').map_or(key, |(run, _)| run);
        if runs.get(run) == Some(&false) {
            return None;
        }
        let job = nodecraft_exec::run::job_behind(key, id, generation.id);
        runs.insert(run.to_owned(), job.is_some());
        job
    };
    for entry in log.iter().flat_map(|log| log.entries().chain(log.pending())).filter(|entry| entry.node == id) {
        let Some(job) = behind(&entry.idempotency_key) else { continue };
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
    for job in log.iter().flat_map(|log| log.unpriced()).filter(|job| job.node == id) {
        // Counted once, and not when it has a charge after all.
        cost.unpriced = cost.unpriced.saturating_add(usize::from(behind(&job.idempotency_key).is_some_and(|job| jobs.insert(job))));
    }
    cost.says = says(&cost, generation.settings.len());
    cost
}

/// `cost` in words, for a result of `calls` model calls.
fn says(cost: &Cost, calls: usize) -> String {
    if cost.amounts.is_empty() {
        return if cost.unpriced > 0 { "The provider didn\u{2019}t say what it cost" } else { "No charge recorded on this computer" }.into();
    }
    let amounts = cost.amounts.iter().map(|amount| format_money(*amount)).collect::<Vec<_>>().join(" + ");
    let mut says = amounts;
    if cost.open {
        says.push_str(", not settled yet");
    } else if cost.estimated {
        says.push_str(", estimated");
    }
    let known = cost.calls.saturating_add(cost.unpriced);
    if known > calls {
        // The variations of one run share its charges, and nothing says which made this one.
        says.push_str(&format!(", for all {known} model calls of its run"));
    } else if cost.calls < calls {
        says.push_str(&format!(", for {} of its {calls} model calls", cost.calls));
    }
    says
}
