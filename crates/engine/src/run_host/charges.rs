//! What ended jobs cost, from the usage log, for the queue: the settled charge replaces the run's
//! estimate there. Read-only: a charge is settled by the runner and decided by a person.
use super::*;
use crate::run_jobs::JobCharge;
use nodecraft_exec::cost::Basis;
use nodecraft_types::{Money, ProviderTarget};
use std::collections::HashMap;

/// Failed generations of one job looked for beside its latest: each is charged under its own key,
/// and a retry policy allows far fewer.
const GENERATIONS: u32 = 8;

/// How many decisions the log holds, to notice another.
fn decisions(log: &UsageLog) -> (usize, u64) {
    (log.billing_resolutions().len(), log.billing_resolutions_dropped())
}

/// Adds `cost` to `sum`, unless it is in another currency, which no one job is charged in.
fn add(sum: &mut Option<Money>, cost: Money) -> bool {
    match sum {
        None => *sum = Some(cost),
        Some(sum) if sum.currency == cost.currency => sum.micros = sum.micros.saturating_add(cost.micros),
        Some(_) => return false,
    }
    true
}

impl RunHost {
    /// Notes on every ended job what it cost: after `ended` jobs did, when a person decided a
    /// charge, and until no charge of one is open.
    pub(super) fn note_charges(&mut self, ended: bool) {
        let log = lock(&self.budget.log);
        let decided = decisions(&log);
        if !ended && decided == self.decisions && !self.charges_open {
            return;
        }
        self.decisions = decided;
        let live = self.resumes.jobs.live.values().chain(self.runs.iter().flat_map(|active| active.jobs.live.values()));
        self.charges_open = charge(&log, &mut self.recent, live);
        let generations = |base: &str| (0..=GENERATIONS).map(|generation| crate::jobs::sent_key(base, generation)).collect();
        for view in self.recent.iter_mut().filter(|view| view.charge.is_some_and(|charge| charge.released)) {
            if let JobState::Failed { reason, .. } = &mut view.state
                && crate::run_jobs::says_may_be_billed(reason)
            {
                *reason = crate::run_jobs::without_doubt(reason);
            }
        }
        self.charged.settle(&log, self.recent.iter(), generations);
    }
}

/// Fills in [`JobView::charge`] of the `ended` jobs, oldest first, and returns whether a charge of
/// one is still open. A job another one follows under the same key, `live` or ended later, leaves
/// the charge to that one.
fn charge<'a>(log: &UsageLog, ended: &mut VecDeque<JobView>, live: impl Iterator<Item = &'a JobView>) -> bool {
    // By key, which holds the run and the job, so no two providers share one.
    let mut owners: HashMap<String, (ProviderTarget, usize)> = HashMap::new();
    let mut own = |at: usize, view: &JobView| {
        let Some((target, base)) = view.charged_as.as_ref().filter(|_| view.priced && !view.skipped) else { return };
        for generation in 0..=GENERATIONS {
            owners.insert(crate::jobs::sent_key(base, generation), (target.clone(), at));
        }
    };
    ended.iter().enumerate().for_each(|(at, view)| own(at, view));
    let still_live = ended.len();
    live.for_each(|view| own(still_live, view));
    let mut found: BTreeMap<usize, Option<JobCharge>> = BTreeMap::new();
    let mut open = false;
    for entry in log.entries().chain(log.pending()) {
        let Some((target, at)) = owners.get(&entry.idempotency_key) else { continue };
        if *at == still_live || target.adapter() != entry.provider || target.instance() != entry.instance {
            continue;
        }
        let known = found.entry(*at).or_insert_with(|| Some(JobCharge { reported: true, ..JobCharge::default() }));
        let Some(charge) = known else { continue };
        let whole = match entry.status {
            Charge::Actual => {
                charge.reported &= matches!(entry.basis, Some(Basis::Reported | Basis::Confirmed));
                add(&mut charge.settled, entry.cost)
            }
            Charge::Unresolved => add(&mut charge.unresolved, entry.cost),
            // About to be settled or released.
            Charge::Estimate => {
                open = true;
                add(&mut charge.unresolved, entry.cost)
            }
        };
        if !whole {
            *known = None;
        }
    }
    for (at, view) in ended.iter_mut().enumerate() {
        let Some((target, base)) = view.charged_as.as_ref().filter(|_| view.priced && !view.skipped) else { continue };
        if owners.get(&crate::jobs::sent_key(base, 0)).is_some_and(|(_, owner)| *owner != at) {
            view.charge = Some(JobCharge { moved: true, ..JobCharge::default() });
            continue;
        }
        view.charge = match found.remove(&at) {
            Some(charge) => charge.map(|charge| JobCharge { reported: charge.reported && charge.settled.is_some(), ..charge }),
            None if (0..=GENERATIONS).any(|generation| log.is_decided(target, &crate::jobs::sent_key(base, generation))) => {
                Some(JobCharge { released: true, ..JobCharge::default() })
            }
            None if let_go(view) => Some(JobCharge { released: true, ..JobCharge::default() }),
            None => None,
        };
    }
    open
}

/// Whether the log let the job's reservation go. One with a price has its amount reserved before it is
/// sent, and only a job that was never sent, or that its provider proved it didn't take, loses that again
/// (see `crate::jobs`). Not said of a job the provider reported or that is followed after a restart, nor
/// after an attempt whose reply was lost: there a missing entry proves nothing.
fn let_go(view: &JobView) -> bool {
    let reserved = view.estimate.is_some_and(|estimate| estimate.micros > 0);
    reserved && view.state.is_final() && view.state != JobState::Done && !view.reported_sent && !view.unrefused_attempt
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_exec::cost::{BillingDecision, Resolution, UsageEntry};
    use nodecraft_types::Currency;

    fn usd(micros: u64) -> Money {
        Money::new(Currency::USD, micros)
    }
    fn target() -> ProviderTarget {
        ProviderTarget::default_instance("mock").unwrap()
    }
    fn ended(job: u64, key: &str) -> JobView {
        JobView {
            provider: Some("mock".into()),
            priced: true,
            sent: true,
            estimate: Some(usd(50)),
            state: JobState::Done,
            charged_as: Some((target(), key.into())),
            ..JobView::new(JobKey { run: 1, job: JobId(job) }, CanvasId::from_bytes([1; 16]), NodeId::from_bytes([2; 16]), false)
        }
    }
    fn reserve(log: &mut UsageLog, key: &str) {
        let entry = UsageEntry {
            at_ms: 0,
            session: "s".into(),
            node: NodeId::from_bytes([2; 16]),
            provider: "mock".into(),
            instance: None,
            project: None,
            model: "m".into(),
            cost: usd(50),
            idempotency_key: key.into(),
            status: Charge::Estimate,
            basis: None,
            quoted: None,
        };
        assert!(log.record(entry).unwrap());
    }
    fn noted(log: &UsageLog, views: &[JobView]) -> (Vec<Option<JobCharge>>, bool) {
        let mut views: VecDeque<_> = views.iter().cloned().collect();
        let open = charge(log, &mut views, std::iter::empty());
        (views.into_iter().map(|view| view.charge).collect(), open)
    }
    const NONE: JobCharge = JobCharge { settled: None, reported: false, unresolved: None, released: false, moved: false };

    #[test]
    fn an_ended_job_has_its_settled_charge_and_where_it_comes_from() {
        let mut log = UsageLog::default();
        for key in ["a", "b", "open", "lost"] {
            reserve(&mut log, key);
        }
        log.settle_target_as(&target(), "a", usd(35), Some(Basis::Reported)).unwrap();
        log.settle_target_as(&target(), "b", usd(50), None).unwrap();
        log.settle_target(&target(), "lost", usd(50), Charge::Unresolved).unwrap();
        let free = JobView { priced: false, ..ended(9, "a") };
        let views = [free, ended(1, "a"), ended(2, "b"), ended(3, "open"), ended(4, "lost"), ended(5, "never recorded")];
        let (charges, open) = noted(&log, &views);
        assert_eq!(
            charges,
            [
                None,
                Some(JobCharge { settled: Some(usd(35)), reported: true, ..NONE }),
                Some(JobCharge { settled: Some(usd(50)), ..NONE }),
                Some(JobCharge { unresolved: Some(usd(50)), ..NONE }),
                Some(JobCharge { unresolved: Some(usd(50)), ..NONE }),
                None,
            ]
        );
        assert!(open, "one is about to be settled");
        log.settle_target_as(&target(), "open", usd(50), None).unwrap();
        assert!(!noted(&log, &views).1);
    }

    #[test]
    fn every_generation_of_a_job_counts_and_a_followed_job_leaves_its_charge_to_the_newer_one() {
        let mut log = UsageLog::default();
        for key in ["a", "a#1", "b"] {
            reserve(&mut log, key);
        }
        log.settle_target(&target(), "a", usd(50), Charge::Unresolved).unwrap();
        log.settle_target_as(&target(), "a#1", usd(40), Some(Basis::Reported)).unwrap();
        log.settle_target_as(&target(), "b", usd(50), None).unwrap();
        let (charges, _) = noted(&log, &[ended(1, "a"), ended(1, "b"), ended(2, "b")]);
        assert_eq!(
            charges,
            [
                Some(JobCharge { settled: Some(usd(40)), reported: true, unresolved: Some(usd(50)), ..NONE }),
                Some(JobCharge { moved: true, ..NONE }),
                Some(JobCharge { settled: Some(usd(50)), ..NONE }),
            ]
        );
        // One still followed has it too.
        let mut views = VecDeque::from([ended(1, "b")]);
        charge(&log, &mut views, [ended(2, "b")].iter());
        assert_eq!(views.pop_front().unwrap().charge, Some(JobCharge { moved: true, ..NONE }));
    }

    #[test]
    fn a_charge_a_person_released_is_no_charge() {
        let mut log = UsageLog::default();
        reserve(&mut log, "lost");
        log.settle_target(&target(), "lost", usd(50), Charge::Unresolved).unwrap();
        let token = log.unresolved_charges().first().unwrap().token;
        let decision =
            BillingDecision { provider: "mock".into(), instance: None, idempotency_key: "lost".into(), token, resolution: Resolution::Released, note: None };
        let before = decisions(&log);
        log.resolve_unresolved(&decision, 1).unwrap();
        assert_ne!(decisions(&log), before, "so the queue is looked at again");
        assert_eq!(noted(&log, &[ended(1, "lost")]).0, [Some(JobCharge { released: true, ..NONE })]);
    }

    /// Nothing was sent, or its provider proved that it took nothing: the reservation is gone.
    #[test]
    fn a_job_whose_reservation_was_let_go_is_no_charge() {
        let mut log = UsageLog::default();
        reserve(&mut log, "a");
        log.release_target(&target(), "a").unwrap();
        let job = |state| JobView { state, ..ended(1, "a") };
        let failed = || job(JobState::Failed { reason: "it wasn't sent: 16 results are waiting".into(), cause: None });
        let gone = Some(JobCharge { released: true, ..NONE });
        assert_eq!(noted(&log, &[failed()]).0, [gone]);
        assert_eq!(noted(&log, &[job(JobState::Cancelled)]).0, [gone]);
        // Here an entry that isn't there proves nothing.
        let unsure = [
            job(JobState::Done),
            JobView { reported_sent: true, ..failed() },
            JobView { unrefused_attempt: true, ..failed() },
            JobView { estimate: None, ..failed() },
            JobView { charged_as: None, ..failed() },
        ];
        for view in unsure {
            assert_eq!(noted(&log, std::slice::from_ref(&view)).0, [None], "{view:?}");
        }
    }

    #[test]
    fn a_log_that_mixes_currencies_for_one_job_gives_no_amount() {
        let mut log = UsageLog::default();
        reserve(&mut log, "a");
        log.settle_target_as(&target(), "a", usd(35), None).unwrap();
        let mut file = serde_json::to_value(&log).unwrap();
        let mut other = file["entries"][0].clone();
        other["idempotency_key"] = "a#1".into();
        other["cost"] = serde_json::to_value(Money::new(Currency::EUR, 5)).unwrap();
        file["project"]["EUR"] = other["cost"].clone();
        file["sessions"]["s"]["EUR"] = other["cost"].clone();
        file["entries"].as_array_mut().unwrap().push(other);
        let log: UsageLog = serde_json::from_value(file).unwrap();
        assert_eq!(noted(&log, &[ended(1, "a")]).0, [None]);
    }
}
