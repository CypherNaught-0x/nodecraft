//! What a card's next run would pay for although its last one may already have: requests that may have been
//! billed, brought no result and aren't asked for again, because their provider doesn't answer a key it
//! knows with the job it has, or because NodeCraft stopped asking. `run.quote` says so before anything is
//! sent, and so does what the in-canvas agent asks a person to approve. What the host still keeps to ask for again ([`super::unfinished`]) isn't bought twice, so nothing is
//! said about it here.
use crate::run_journal::Submitted;
use nodecraft_exec::cost::{Charge, UnpricedOutcome, UsageLog};
use nodecraft_types::{NodeId, ProjectId, ProviderInstanceId};
use std::collections::{BTreeMap, BTreeSet};

/// The steps of the open project whose last run left such requests, and how many.
pub(crate) struct MayPayAgain(BTreeMap<NodeId, u32>);

/// How the usage log names a request: adapter, instance and key.
type Request<'a> = (&'a str, Option<ProviderInstanceId>, &'a str);

/// The run a key was made for: everything before the job's number.
fn run_of(key: &str) -> &str {
    key.rsplit_once(':').map_or(key, |(run, _)| run)
}

impl MayPayAgain {
    /// Reads them off `log`, leaving out the requests that are `kept` to be asked for again.
    fn read(log: &UsageLog, project: ProjectId, kept: &BTreeSet<Request<'_>>) -> Self {
        let charged = log.entries().chain(log.pending()).filter(|entry| entry.project == Some(project)).map(|entry| {
            let request: Request<'_> = (&entry.provider, entry.instance, &entry.idempotency_key);
            (entry.node, entry.at_ms, request, entry.status == Charge::Unresolved && entry.cost.micros > 0)
        });
        let unpriced = log.unpriced().filter(|job| job.project == Some(project)).map(|job| {
            let request: Request<'_> = (&job.provider, job.instance, &job.idempotency_key);
            (job.node, job.at_ms, request, job.outcome == UnpricedOutcome::Unknown)
        });
        // Only the last run of a step: what an earlier one left has been bought again since, or was let be.
        let mut last: BTreeMap<NodeId, (u64, &str, u32)> = BTreeMap::new();
        let mut requests: Vec<_> = charged.chain(unpriced).collect();
        requests.sort_by_key(|(_, at, ..)| *at);
        for (node, at, request, open) in requests {
            let run = run_of(request.2);
            let known = last.entry(node).or_insert((at, run, 0));
            if known.1 != run {
                *known = (at, run, 0);
            }
            if open && !kept.contains(&request) {
                known.2 = known.2.saturating_add(1);
            }
        }
        Self(last.into_iter().map(|(node, (.., open))| (node, open)).filter(|(_, open)| *open > 0).collect())
    }

    /// What `log` says of the open project's steps, `kept` being the saved jobs that are still asked for.
    pub(super) fn of<'a>(log: &UsageLog, project: ProjectId, kept: impl Iterator<Item = &'a Submitted>) -> Self {
        let kept: Vec<_> = kept.map(|entry| (&entry.target, entry.sent_key())).collect();
        Self::read(log, project, &kept.iter().map(|(target, key)| (target.adapter(), target.instance(), key.as_str())).collect())
    }

    /// How many of them a run that sends something for `steps` buys again.
    pub(crate) fn count(&self, steps: impl Iterator<Item = NodeId>) -> u64 {
        let steps: BTreeSet<_> = steps.collect();
        steps.iter().filter_map(|step| self.0.get(step)).fold(0, |all, open| all.saturating_add(u64::from(*open)))
    }

    /// For `steps`, given with the card each belongs to: `[{node, requests}]`, once for each card.
    pub(crate) fn json(&self, steps: impl Iterator<Item = (NodeId, NodeId)>, most: usize) -> serde_json::Value {
        let mut cards: BTreeMap<NodeId, u32> = BTreeMap::new();
        for (step, card) in steps {
            if let Some(open) = self.0.get(&step) {
                let requests = cards.entry(card).or_default();
                *requests = requests.saturating_add(*open);
            }
        }
        cards.into_iter().take(most).map(|(node, requests)| serde_json::json!({"node": node, "requests": requests})).collect()
    }
}
