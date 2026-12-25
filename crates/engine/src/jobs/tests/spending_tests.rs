//! What a job's charge is noted to be based on, and jobs whose price nobody knows.
use super::*;

fn rates() -> nodecraft_catalog::TokenRates {
    nodecraft_catalog::TokenRates { input: "0.0001 USD".parse().unwrap(), output: "0.0005 USD".parse().unwrap(), long: None }
}

fn metered(provider: Arc<dyn Provider>, micros: Option<u64>) -> QueuedJob {
    let mut job = priced(provider, micros);
    job.price.as_mut().unwrap().rates = Some(rates());
    job
}

fn unpriced(budget: &JobBudget) -> Vec<(String, UnpricedOutcome)> {
    budget.log.lock().unwrap().unpriced().map(|job| (job.idempotency_key.clone(), job.outcome)).collect()
}

#[test]
fn a_charge_says_whether_the_provider_named_it_it_was_measured_or_it_is_an_estimate() {
    let (runner, budget) = budgeted(Some(10_000_000));
    let jobs = [
        metered(Arc::new(Tokens(Some(usd(7)))), Some(40_000)),
        metered(Arc::new(Tokens(None)), Some(40_000)),
        priced(Arc::new(Tokens(None)), Some(40_000)),
        // Nobody can check what a custom server says, whichever of the two amounts is charged.
        metered(Arc::new(CustomTokens(1_000)), Some(40_000)),
        metered(Arc::new(CustomTokens(1_000_000)), Some(40_000)),
        // Of a job without an estimate there was nothing to quote.
        metered(Arc::new(Tokens(Some(usd(9)))), None),
    ];
    for (n, queued) in (1..).zip(jobs) {
        budget.budgets.lock().unwrap().session = queued.price.as_ref().unwrap().estimate.map(|_| usd(10_000_000));
        runner.register(JobId(n), queued);
        assert_eq!(block_on(runner.run(job(n), CancelToken::default())), Outcome::Done);
    }
    let log = budget.log.lock().unwrap();
    let rows: Vec<_> = log.entries().map(|e| (e.cost.micros, e.status, e.basis, e.quoted.map(|m| m.micros))).collect();
    assert_eq!(
        rows,
        [
            (7, Charge::Actual, Some(Basis::Reported), Some(40_000)),
            (1_100, Charge::Actual, Some(Basis::Measured), Some(40_000)),
            (40_000, Charge::Actual, None, None),
            (40_000, Charge::Actual, None, None),
            (600_000, Charge::Actual, None, None),
            (9, Charge::Actual, Some(Basis::Reported), None),
        ]
    );
    assert_eq!(log.unpriced().count(), 0, "every one has an amount");
}

#[test]
fn a_finished_job_nobody_priced_is_noted_and_changes_no_budget() {
    let (runner, budget) = budgeted(None);
    runner.register(JobId(1), priced(Arc::new(Reports(None)), None));
    assert_eq!(block_on(runner.run(job(1), CancelToken::default())), Outcome::Done);
    assert_eq!(unpriced(&budget), [("nodecraft:r:1".to_owned(), UnpricedOutcome::Finished)]);
    assert_eq!(spent(&budget), 0);
    let log = budget.log.lock().unwrap();
    assert_eq!((log.entries().count(), log.metadata_statistics().held), (0, 0));
}

#[test]
fn an_unpriced_job_that_may_have_been_billed_is_noted_as_unknown() {
    // Accepted, then its provider can't be reached.
    let (runner, budget) = budgeted(None);
    runner.register(JobId(1), priced(Arc::new(Flaky { submits: AtomicU64::new(0), polls: AtomicU64::new(0), fail_polls: 2 }), None));
    assert!(matches!(block_on(runner.run(job(1), CancelToken::default())), Outcome::Failed { transient: true, .. }));
    assert_eq!(unpriced(&budget), [("nodecraft:r:1".to_owned(), UnpricedOutcome::Unknown)]);
    // The retry follows it to its end: still one row.
    assert_eq!(block_on(runner.run(Start { attempt: 2, ..job(1) }, CancelToken::default())), Outcome::Done);
    assert_eq!(unpriced(&budget), [("nodecraft:r:1".to_owned(), UnpricedOutcome::Finished)]);

    // The reply to the request was lost.
    let (runner, budget) = budgeted(None);
    runner.register(JobId(1), priced(Arc::new(SubmitFails(ErrorKind::Network)), None));
    let _ = block_on(runner.run(job(1), CancelToken::default()));
    assert_eq!(unpriced(&budget), [("nodecraft:r:1".to_owned(), UnpricedOutcome::Unknown)]);

    // A job that was never sent leaves nothing behind.
    let (runner, budget) = budgeted(None);
    runner.register(JobId(1), priced(Arc::new(Reports(None)), None));
    let cancelled = CancelToken::default();
    cancelled.cancel();
    let _ = block_on(runner.run(job(1), cancelled));
    assert_eq!(unpriced(&budget), []);
}
