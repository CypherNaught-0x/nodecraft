//! What a card's next run would pay for although its last one may already have: requests that may have been
//! billed, brought no result and aren't asked for again, because their provider doesn't answer a key it
//! knows with the job it has, or because NodeCraft stopped asking. `run.quote` says so before anything is
//! sent, and so does what the in-canvas agent asks a person to approve. What the host still keeps to ask for
//! again ([`super::unfinished`]) isn't bought twice: the quote only names its card, since whether it was
//! billed is open. But where its reply was lost, that takes the very key it was sent with, so each quote
//! compares that with the one in use ([`crate::key_marks`]).
use crate::key_marks::{KeyMark, Whose};
use crate::provider_routing::ProviderRouting;
use crate::run_journal::Submitted;
use nodecraft_exec::cost::{Charge, UnpricedOutcome, UsageLog};
use nodecraft_types::{NodeId, ProjectId, ProviderInstanceId, ProviderTarget};
use std::collections::{BTreeMap, BTreeSet};

/// How the usage log names a request: adapter, instance and key.
type Request<'a> = (&'a str, Option<ProviderInstanceId>, &'a str);

/// The same, kept.
pub(super) type Named = (String, Option<ProviderInstanceId>, String);

fn named((adapter, instance, key): Request<'_>) -> Named {
    (adapter.to_owned(), instance, key.to_owned())
}

/// [`LastRun`] while it is read.
type Read<'a> = (u64, &'a str, BTreeSet<Request<'a>>, Vec<&'a Kept>);

/// A request that is kept to be asked for again.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Kept {
    target: ProviderTarget,
    /// Its reply was lost: see [`Submitted::whose`].
    lost: bool,
    sent_with: Option<KeyMark>,
    elsewhere: bool,
}

impl Kept {
    /// Whether a run of `step` routed by `routing` asks for it, or buys it again.
    fn whose(&self, step: NodeId, routing: &ProviderRouting) -> Whose {
        // The card runs on another key or server of the provider now: nobody asks the one that has it.
        if routing.targets().get(step, self.target.adapter()).is_some_and(|now| *now != self.target) {
            return Whose::Another;
        }
        if !self.lost {
            return Whose::Same;
        }
        match routing.find_parts(self.target.adapter(), self.target.instance()) {
            Ok(binding) if binding.keys().that_sent(self.sent_with).is_some() => Whose::Same,
            Ok(binding) => Whose::of(self.sent_with, binding.keys().mark()),
            // Nothing can start before its provider is there, and the price is worked out again then.
            Err(_) if !self.elsewhere => Whose::Same,
            Err(_) if self.sent_with.is_some() => Whose::Another,
            Err(_) => Whose::Unknown,
        }
    }
}

/// The run a request was made for: everything before the job's number in its key, or its session where the
/// runs of that are one ([`crate::spending::ONE_RUN`]).
fn run_of<'a>(key: &'a str, session: &'a str) -> &'a str {
    if session.starts_with(crate::spending::ONE_RUN) { session } else { key.rsplit_once(':').map_or(key, |(run, _)| run) }
}

/// A request, as the usage log tells it.
struct Sent<'a> {
    project: Option<ProjectId>,
    node: NodeId,
    at_ms: u64,
    run: &'a str,
    name: Request<'a>,
    /// It may have been billed, and nobody knows yet.
    open: bool,
}

/// Every request in `log`, the log of a program that has `ended` or not.
fn requests(log: &UsageLog, ended: bool) -> impl Iterator<Item = Sent<'_>> {
    let charged = log.entries().chain(log.pending()).map(move |entry| {
        let open = entry.status == Charge::Unresolved || ended && entry.status == Charge::Estimate;
        Sent {
            project: entry.project,
            node: entry.node,
            at_ms: entry.at_ms,
            run: run_of(&entry.idempotency_key, &entry.session),
            name: (&entry.provider, entry.instance, &entry.idempotency_key),
            open: open && entry.cost.micros > 0,
        }
    });
    let unpriced = log.unpriced().map(|job| Sent {
        project: job.project,
        node: job.node,
        at_ms: job.at_ms,
        run: run_of(&job.idempotency_key, &job.session),
        name: (&job.provider, job.instance, &job.idempotency_key),
        open: job.outcome == UnpricedOutcome::Unknown,
    });
    charged.chain(unpriced)
}

/// The last run that sent something for a step, and what may have been billed of it without a result.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LastRun {
    /// When its last request went out.
    at_ms: u64,
    run: String,
    open: BTreeSet<Named>,
    /// The others, which are kept to be asked for again under the key they had.
    kept: Vec<Kept>,
}

/// The last run of each step, by project, as usage logs tell it: what an earlier run left has been bought
/// again since, or was let be.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LastRuns {
    steps: BTreeMap<(ProjectId, NodeId), LastRun>,
    /// The requests of other programs, of whichever run, that may have been charged or whose charge a person
    /// decided. The key of one can be in a result that was saved with its project.
    left: BTreeSet<Named>,
}

impl LastRuns {
    /// Those in the log of another program, which has `ended` or not: what one that ended had out may have
    /// been billed too.
    pub fn of(log: &UsageLog, ended: bool) -> Self {
        let open = requests(log, ended).filter(|request| request.open).map(|request| request.name);
        let billing = log.billing_resolutions().map(|decided| (decided.provider.as_str(), decided.instance, decided.idempotency_key.as_str()));
        // From before providers had instances.
        let earlier = log.charge_resolutions().iter().map(|decided| (decided.provider.as_str(), None, decided.idempotency_key.as_str()));
        let left = open.chain(billing).chain(earlier).map(named).collect();
        Self { left, ..Self::read(log, None, ended, &BTreeMap::new()) }
    }

    /// Takes out the requests that may have been charged, or were decided, in another program.
    pub(super) fn take_left(&mut self) -> BTreeSet<Named> {
        std::mem::take(&mut self.left)
    }

    /// Those in `log`, of `project` alone if given. The requests `kept` to be asked for again aren't open.
    fn read(log: &UsageLog, project: Option<ProjectId>, ended: bool, kept: &BTreeMap<Request<'_>, Kept>) -> Self {
        let mut requests: Vec<_> = requests(log, ended).filter(|request| project.is_none_or(|project| request.project == Some(project))).collect();
        requests.sort_by_key(|request| request.at_ms);
        let mut last: BTreeMap<(ProjectId, NodeId), Read<'_>> = BTreeMap::new();
        for Sent { project, node, at_ms, run, name, open } in requests {
            let Some(project) = project else { continue };
            let known = last.entry((project, node)).or_insert_with(|| (at_ms, run, BTreeSet::new(), Vec::new()));
            if known.1 != run {
                *known = (at_ms, run, BTreeSet::new(), Vec::new());
            }
            known.0 = at_ms;
            match kept.get(&name).filter(|_| open) {
                Some(kept) => known.3.push(kept),
                None if open => drop(known.2.insert(name)),
                None => {}
            }
        }
        let owned = |(at_ms, run, open, kept): Read<'_>| LastRun {
            at_ms,
            run: run.to_owned(),
            open: open.into_iter().map(named).collect(),
            kept: kept.into_iter().cloned().collect(),
        };
        Self { steps: last.into_iter().map(|(step, run)| (step, owned(run))).collect(), left: BTreeSet::new() }
    }

    /// Those of another log too: the later run of a step counts, and one that is in both counts once.
    pub fn add(&mut self, more: Self) {
        self.left.extend(more.left);
        for (step, run) in more.steps {
            match self.steps.get_mut(&step) {
                None => drop(self.steps.insert(step, run)),
                Some(known) if known.run == run.run => known.open.extend(run.open),
                Some(known) if (run.at_ms, run.open.len()) > (known.at_ms, known.open.len()) => *known = run,
                Some(_) => {}
            }
        }
    }

    /// Has `run.quote` say what a run in `session` buys again of them, for a program that runs nothing.
    pub fn show(&self, session: &mut crate::Session) {
        let again = MayPayAgain::of(&UsageLog::default(), session.document().id(), std::iter::empty(), &BTreeSet::new(), self);
        session.swap_resource(Some(again));
    }
}

/// The steps of the open project whose last run left such requests.
pub(crate) struct MayPayAgain(BTreeMap<NodeId, Left>);

/// What the last run of a step left: how many that nobody asks for again, and those that are kept.
struct Left {
    at_ms: u64,
    open: u32,
    kept: Vec<Kept>,
}

/// What a run buys again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Again {
    pub(crate) requests: u32,
    /// How many of them may be at the account that is in use, or at another: nobody knows.
    pub(crate) account_unknown: u32,
}

impl Again {
    fn add(&mut self, more: Self) {
        self.requests = self.requests.saturating_add(more.requests);
        self.account_unknown = self.account_unknown.saturating_add(more.account_unknown);
    }
}

impl MayPayAgain {
    /// What `log`, and the logs of other programs, say of the open project's steps, `kept` being the saved
    /// jobs that may still be asked for here. What another program could still ask for, this one can't. The jobs
    /// `going` on here, by their scheduler keys, haven't come to nothing yet.
    pub(super) fn of<'a>(log: &UsageLog, project: ProjectId, kept: impl Iterator<Item = &'a Submitted>, going: &BTreeSet<&str>, elsewhere: &LastRuns) -> Self {
        let kept: Vec<_> = kept.map(|entry| (entry, entry.sent_key())).collect();
        let of = |entry: &Submitted| Kept { target: entry.target.clone(), lost: entry.is_lost(), sent_with: entry.sent_with, elsewhere: entry.elsewhere };
        let kept = kept.iter().map(|(entry, key)| ((entry.target.adapter(), entry.target.instance(), key.as_str()), of(entry))).collect();
        let mut last = LastRuns::read(log, Some(project), false, &kept);
        let goes = |key: &str| going.contains(key.split_once('#').map_or(key, |(base, _)| base));
        last.steps.values_mut().for_each(|run| run.open.retain(|(_, _, key)| !goes(key)));
        let steps = elsewhere.steps.iter().filter(|((of, _), _)| *of == project).map(|(step, run)| (*step, run.clone())).collect();
        last.add(LastRuns { steps, left: BTreeSet::new() });
        let left = |run: LastRun| Left { at_ms: run.at_ms, open: u32::try_from(run.open.len()).unwrap_or(u32::MAX), kept: run.kept };
        Self(last.steps.into_iter().map(|((_, node), run)| (node, left(run))).collect())
    }

    /// `steps`, given with the card each belongs to, and the card of each technique as well: what NodeCraft was
    /// told of it after a restart is noted under that, not under its step. A later run of its steps makes up
    /// for it.
    fn with_cards(&self, steps: impl Iterator<Item = (NodeId, NodeId)>) -> BTreeSet<(NodeId, NodeId)> {
        let mut steps: BTreeSet<_> = steps.collect();
        let mut cards: BTreeMap<NodeId, u64> = BTreeMap::new();
        for (step, card) in steps.iter().filter(|(step, card)| step != card) {
            let latest = cards.entry(*card).or_default();
            *latest = (*latest).max(self.0.get(step).map_or(0, |left| left.at_ms));
        }
        let open = cards.into_iter().filter(|(card, latest)| self.0.get(card).is_some_and(|left| left.at_ms >= *latest));
        steps.extend(open.map(|(card, _)| (card, card)));
        steps
    }

    /// The cards of `steps`, given like that, for which a run routed by `routing` asks again for something that
    /// may have been billed, under the key it had: nothing is bought twice, but whether it was billed is open
    /// all the same.
    pub(crate) fn asked_again(&self, steps: impl Iterator<Item = (NodeId, NodeId)>, routing: &ProviderRouting) -> BTreeSet<NodeId> {
        let asks = |step: &NodeId| self.0.get(step).is_some_and(|left| left.kept.iter().any(|kept| kept.whose(*step, routing) == Whose::Same));
        self.with_cards(steps).into_iter().filter(|(step, _)| asks(step)).map(|(_, card)| card).collect()
    }

    fn of_step(&self, step: NodeId, routing: &ProviderRouting) -> Again {
        let Some(left) = self.0.get(&step) else { return Again::default() };
        let mut again = Again { requests: left.open, account_unknown: 0 };
        for whose in left.kept.iter().map(|kept| kept.whose(step, routing)).filter(|whose| *whose != Whose::Same) {
            again.add(Again { requests: 1, account_unknown: u32::from(whose == Whose::Unknown) });
        }
        again
    }

    /// What a run that sends something for `steps`, given like that and routed by `routing`, buys again.
    pub(crate) fn count(&self, steps: impl Iterator<Item = (NodeId, NodeId)>, routing: &ProviderRouting) -> Again {
        let mut all = Again::default();
        self.with_cards(steps).into_iter().for_each(|(step, _)| all.add(self.of_step(step, routing)));
        all
    }

    /// The same as `[{node, requests, account_unknown?}]`, once for each card.
    pub(crate) fn json(&self, steps: impl Iterator<Item = (NodeId, NodeId)>, routing: &ProviderRouting, most: usize) -> serde_json::Value {
        let mut cards: BTreeMap<NodeId, Again> = BTreeMap::new();
        for (step, card) in self.with_cards(steps) {
            let again = self.of_step(step, routing);
            if again.requests > 0 {
                cards.entry(card).or_default().add(again);
            }
        }
        let said = |(node, again): (NodeId, Again)| match again.account_unknown {
            0 => serde_json::json!({"node": node, "requests": again.requests}),
            unknown => serde_json::json!({"node": node, "requests": again.requests, "account_unknown": unknown}),
        };
        cards.into_iter().take(most).map(said).collect()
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

    fn open(own: &UsageLog, elsewhere: &LastRuns) -> u32 {
        let routing = ProviderRouting::new();
        MayPayAgain::of(own, PROJECT, std::iter::empty(), &BTreeSet::new(), elsewhere).count([(CARD, CARD), (CARD, CARD)].into_iter(), &routing).requests
    }

    #[test]
    fn the_last_run_of_all_programs_counts_and_only_that() {
        use Charge::{Actual, Estimate, Unresolved};
        let lost = log(&[(5, "cli-1", "a:1", Unresolved), (5, "cli-1", "a:2", Actual)]);
        let theirs = LastRuns::of(&lost, true);
        assert_eq!(open(&UsageLog::default(), &theirs), 1);
        let another = MayPayAgain::of(&UsageLog::default(), ProjectId::from_bytes([4; 16]), std::iter::empty(), &BTreeSet::new(), &theirs);
        assert_eq!(another.count([(CARD, CARD)].into_iter(), &ProviderRouting::new()), Again::default());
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

    /// What a launch finds of a technique's step is noted under the card, and what a run sends under the step.
    #[test]
    fn what_is_noted_under_a_techniques_card_counts_until_its_steps_ran_again() {
        let step = NodeId::from_bytes([9; 16]);
        let routing = ProviderRouting::new();
        let noted = |of_card: u64, of_step: Option<u64>| {
            let left = |at_ms, open| Left { at_ms, open, kept: Vec::new() };
            let of_step = of_step.map(|at_ms| (step, left(at_ms, 0)));
            let again = MayPayAgain(std::iter::once((CARD, left(of_card, 1))).chain(of_step).collect());
            let listed = again.json([(step, CARD)].into_iter(), &routing, 10);
            let count = again.count([(step, CARD)].into_iter(), &routing).requests;
            assert_eq!(listed, if count == 0 { serde_json::json!([]) } else { serde_json::json!([{"node": CARD, "requests": count}]) });
            count
        };
        assert_eq!((noted(5, None), noted(5, Some(4)), noted(5, Some(6))), (1, 1, 0));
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
