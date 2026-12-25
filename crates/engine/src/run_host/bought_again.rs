//! What a card's next run would pay for although its last one may already have: requests that may have been
//! billed, brought no result and aren't asked for again, because their provider doesn't answer a key it
//! knows with the job it has, or because NodeCraft stopped asking. `run.quote` says so before anything is
//! sent, and so does what the in-canvas agent asks a person to approve. What the host still keeps to ask for
//! again ([`super::unfinished`]) isn't bought twice: the quote only names its card, since whether it was
//! billed is open.
use crate::run_journal::Submitted;
use nodecraft_exec::cost::{Charge, UnpricedOutcome, UsageLog};
use nodecraft_types::{NodeId, ProjectId, ProviderInstanceId};
use std::collections::{BTreeMap, BTreeSet};

/// How the usage log names a request: adapter, instance and key.
type Request<'a> = (&'a str, Option<ProviderInstanceId>, &'a str);

/// [`LastRun`] while it is read.
type Read<'a> = (u64, &'a str, BTreeSet<Request<'a>>, bool);

/// The run a request was made for: everything before the job's number in its key, or its session where the
/// runs of that are one ([`crate::spending::ONE_RUN`]).
fn run_of<'a>(key: &'a str, session: &'a str) -> &'a str {
    if session.starts_with(crate::spending::ONE_RUN) { session } else { key.rsplit_once(':').map_or(key, |(run, _)| run) }
}

/// The last run that sent something for a step, and what may have been billed of it without a result.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LastRun {
    /// When its last request went out.
    at_ms: u64,
    run: String,
    open: BTreeSet<(String, Option<ProviderInstanceId>, String)>,
    /// Whether others are kept to be asked for again under the key they had.
    asked_again: bool,
}

/// The last run of each step, by project, as usage logs tell it: what an earlier run left has been bought
/// again since, or was let be.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LastRuns(BTreeMap<(ProjectId, NodeId), LastRun>);

impl LastRuns {
    /// Those in the log of another program, which has `ended` or not: what one that ended had out may have
    /// been billed too.
    pub fn of(log: &UsageLog, ended: bool) -> Self {
        Self::read(log, None, ended, &BTreeSet::new())
    }

    /// Those in `log`, of `project` alone if given. The requests `kept` to be asked for again aren't open.
    fn read(log: &UsageLog, project: Option<ProjectId>, ended: bool, kept: &BTreeSet<Request<'_>>) -> Self {
        let charged = log.entries().chain(log.pending()).map(|entry| {
            let request: Request<'_> = (&entry.provider, entry.instance, &entry.idempotency_key);
            let open = entry.status == Charge::Unresolved || ended && entry.status == Charge::Estimate;
            (entry.project, entry.node, entry.at_ms, run_of(&entry.idempotency_key, &entry.session), request, open && entry.cost.micros > 0)
        });
        let unpriced = log.unpriced().map(|job| {
            let request: Request<'_> = (&job.provider, job.instance, &job.idempotency_key);
            (job.project, job.node, job.at_ms, run_of(&job.idempotency_key, &job.session), request, job.outcome == UnpricedOutcome::Unknown)
        });
        let mut requests: Vec<_> = charged.chain(unpriced).filter(|(of, ..)| project.is_none_or(|project| *of == Some(project))).collect();
        requests.sort_by_key(|(_, _, at, ..)| *at);
        let mut last: BTreeMap<(ProjectId, NodeId), Read<'_>> = BTreeMap::new();
        for (project, node, at, run, request, open) in requests {
            let Some(project) = project else { continue };
            let known = last.entry((project, node)).or_insert_with(|| (at, run, BTreeSet::new(), false));
            if known.1 != run {
                *known = (at, run, BTreeSet::new(), false);
            }
            known.0 = at;
            if open && kept.contains(&request) {
                known.3 = true;
            } else if open {
                known.2.insert(request);
            }
        }
        let owned = |(at_ms, run, open, asked_again): Read<'_>| LastRun {
            at_ms,
            run: run.to_owned(),
            open: open.into_iter().map(|(adapter, instance, key)| (adapter.to_owned(), instance, key.to_owned())).collect(),
            asked_again,
        };
        Self(last.into_iter().map(|(step, run)| (step, owned(run))).collect())
    }

    /// Those of another log too: the later run of a step counts, and one that is in both counts once.
    pub fn add(&mut self, more: Self) {
        for (step, run) in more.0 {
            match self.0.get_mut(&step) {
                None => drop(self.0.insert(step, run)),
                Some(known) if known.run == run.run => known.open.extend(run.open),
                Some(known) if (run.at_ms, run.open.len()) > (known.at_ms, known.open.len()) => *known = run,
                Some(_) => {}
            }
        }
    }

    /// Has `run.quote` say what a run in `session` buys again of them, for a program that runs nothing.
    pub fn show(&self, session: &mut crate::Session) {
        let again = MayPayAgain::of(&UsageLog::default(), session.document().id(), std::iter::empty(), self);
        session.swap_resource(Some(again));
    }
}

/// The steps of the open project whose last run left such requests, and how many.
pub(crate) struct MayPayAgain {
    again: BTreeMap<NodeId, u32>,
    /// Those whose last run left requests that may have been billed and are asked for again under the key
    /// they had: nothing is bought twice, but whether they were billed is open all the same.
    asked_again: BTreeSet<NodeId>,
}

impl MayPayAgain {
    /// What `log`, and the logs of other programs, say of the open project's steps, `kept` being the saved
    /// jobs that are still asked for here. What another program could still ask for, this one can't.
    pub(super) fn of<'a>(log: &UsageLog, project: ProjectId, kept: impl Iterator<Item = &'a Submitted>, elsewhere: &LastRuns) -> Self {
        let kept: Vec<_> = kept.map(|entry| (&entry.target, entry.sent_key())).collect();
        let kept = kept.iter().map(|(target, key)| (target.adapter(), target.instance(), key.as_str())).collect();
        let mut last = LastRuns::read(log, Some(project), false, &kept);
        last.add(LastRuns(elsewhere.0.iter().filter(|((of, _), _)| *of == project).map(|(step, run)| (*step, run.clone())).collect()));
        let asked_again = last.0.iter().filter(|(_, run)| run.asked_again).map(|((_, node), _)| *node).collect();
        let open = last.0.into_iter().map(|((_, node), run)| (node, u32::try_from(run.open.len()).unwrap_or(u32::MAX)));
        Self { again: open.filter(|(_, open)| *open > 0).collect(), asked_again }
    }

    /// Whether `step` asks again, under the key it had, for something that may have been billed.
    pub(crate) fn asks_again(&self, step: NodeId) -> bool {
        self.asked_again.contains(&step)
    }

    /// How many of them a run that sends something for `steps` buys again.
    pub(crate) fn count(&self, steps: impl Iterator<Item = NodeId>) -> u64 {
        let steps: BTreeSet<_> = steps.collect();
        steps.iter().filter_map(|step| self.again.get(step)).fold(0, |all, open| all.saturating_add(u64::from(*open)))
    }

    /// For `steps`, given with the card each belongs to: `[{node, requests}]`, once for each card.
    pub(crate) fn json(&self, steps: impl Iterator<Item = (NodeId, NodeId)>, most: usize) -> serde_json::Value {
        let mut cards: BTreeMap<NodeId, u32> = BTreeMap::new();
        for (step, card) in steps {
            if let Some(open) = self.again.get(&step) {
                let requests = cards.entry(card).or_default();
                *requests = requests.saturating_add(*open);
            }
        }
        cards.into_iter().take(most).map(|(node, requests)| serde_json::json!({"node": node, "requests": requests})).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_exec::cost::UsageEntry;
    use nodecraft_types::{Currency, Money};

    const PROJECT: ProjectId = ProjectId::from_bytes([3; 16]);
    const CARD: NodeId = NodeId::from_bytes([1; 16]);

    /// Requests as `(when, session, key, how it stands)`.
    fn log(requests: &[(u64, &str, &str, Charge)]) -> UsageLog {
        let mut log = UsageLog::default();
        for (at_ms, session, key, status) in requests {
            let entry = UsageEntry {
                at_ms: *at_ms,
                session: (*session).into(),
                node: CARD,
                provider: "mock".into(),
                instance: None,
                project: Some(PROJECT),
                model: "m".into(),
                cost: Money::new(Currency::USD, 10),
                idempotency_key: (*key).into(),
                status: *status,
                basis: None,
                quoted: None,
            };
            log.record(entry).unwrap();
        }
        log
    }

    fn open(own: &UsageLog, elsewhere: &LastRuns) -> u64 {
        MayPayAgain::of(own, PROJECT, std::iter::empty(), elsewhere).count([CARD, CARD].into_iter())
    }

    #[test]
    fn the_last_run_of_all_programs_counts_and_only_that() {
        use Charge::{Actual, Estimate, Unresolved};
        let lost = log(&[(5, "cli-1", "a:1", Unresolved), (5, "cli-1", "a:2", Actual)]);
        let theirs = LastRuns::of(&lost, true);
        assert_eq!(open(&UsageLog::default(), &theirs), 1);
        assert_eq!(MayPayAgain::of(&UsageLog::default(), ProjectId::from_bytes([4; 16]), std::iter::empty(), &theirs).count([CARD].into_iter()), 0);
        // The same log taken into this program's own counts once.
        assert_eq!(open(&lost, &theirs), 1);
        assert_eq!(open(&log(&[(4, "app", "b:1", Actual)]), &theirs), 1, "an earlier run says nothing of it");
        assert_eq!(open(&log(&[(6, "app", "b:1", Actual)]), &theirs), 0, "a later one made it");
        assert_eq!(open(&log(&[(6, "app", "b:1", Unresolved)]), &LastRuns::of(&log(&[(5, "cli-1", "a:1", Actual)]), true)), 1);
        // What a program has out is its own business until it ended without a word.
        let out = log(&[(5, "cli-1", "a:1", Estimate)]);
        assert_eq!((open(&UsageLog::default(), &LastRuns::of(&out, false)), open(&UsageLog::default(), &LastRuns::of(&out, true))), (0, 1));
        let mut all = LastRuns::of(&log(&[(9, "cli-2", "c:1", Actual)]), true);
        all.add(theirs.clone());
        assert_eq!(open(&UsageLog::default(), &all), 0, "whichever is read first");
        let mut all = theirs;
        all.add(LastRuns::of(&log(&[(9, "cli-2", "c:1", Actual)]), true));
        assert_eq!(open(&UsageLog::default(), &all), 0);
    }

    #[test]
    fn the_rows_of_a_batch_are_the_parts_of_one_run() {
        let rows =
            |session: &str| log(&[(1, session, "a:1", Charge::Unresolved), (2, session, "b:1", Charge::Actual), (3, session, "c:1", Charge::Unresolved)]);
        let batch = format!("{}7", crate::spending::ONE_RUN);
        assert_eq!(open(&UsageLog::default(), &LastRuns::of(&rows(&batch), true)), 2);
        assert_eq!(open(&UsageLog::default(), &LastRuns::of(&rows("serve-7"), true)), 1);
    }
}
