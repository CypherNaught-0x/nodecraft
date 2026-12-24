//! A run given an amount to stop at (#1239): jobs without a price beforehand are counted at what
//! they turn out to cost, what was made is kept, and going on afterwards quotes, runs and charges
//! only what is missing.
use super::*;
use nodecraft_engine::run_jobs::{JobState, is_limit_stop};

const UNKNOWN: &str = r#"type = "by_usage", currency = "USD""#;

/// Five prompts, each of which costs 0.03 USD once it is made.
fn metered() -> Fixture {
    let mut f = fixture_of(catalog(UNKNOWN));
    *f.keeper.says_cost.lock().unwrap() = Some(30_000);
    let lines = json!({"canvas": C, "id": BATCH, "name": "text", "value": {"type": "text", "value": "a fox\nan owl\na hen\na cow\na pig"}});
    f.session.dispatch("node.param_set", &lines).unwrap();
    f
}

fn all(f: &Fixture, mode: Mode) {
    ["a fox", "an owl", "a hen", "a cow", "a pig"].into_iter().for_each(|prompt| f.keeper.set(prompt, mode));
}

fn quote(f: &mut Fixture) -> serde_json::Value {
    f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]})).unwrap()
}

fn start_with(f: &mut Fixture, q: &serde_json::Value, stop_at: serde_json::Value) -> Result<serde_json::Value, nodecraft_types::Error> {
    let accept = json!({"token": q["token"], "partial": true, "unpriced_jobs": 5, "amounts": {}, "stop_at": stop_at});
    f.session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER], "accept": accept}))
}

fn spent(f: &Fixture) -> u64 {
    f.budget.log.lock().unwrap().entries().map(|entry| entry.cost.micros).sum()
}

fn at_the_limit(f: &Fixture) -> usize {
    f.host.jobs().iter().filter(|view| matches!(&view.state, JobState::Failed { reason, .. } if is_limit_stop(reason))).count()
}

#[test]
fn a_batch_stops_at_the_amount_and_goes_on_with_what_is_missing() {
    let mut f = metered();
    let q = quote(&mut f);
    assert_eq!((&q["complete"], &q["usual"][0]["jobs"], &q["usual"][0]["currency"]), (&json!(false), &json!(5), &json!("USD")), "{q}");
    assert_eq!(q["usual"][0]["each"], serde_json::Value::Null, "nothing to go by yet");
    start_with(&mut f, &q, json!({"USD": 100_000})).unwrap();
    drive(&mut f);
    // Three make 0.09; a fourth would make it 0.12. Four could run at once: the first goes alone.
    assert_eq!((f.keeper.billed(), spent(&f)), (3, 90_000));
    assert_eq!(active(&f).incomplete.unwrap().missing.len(), 2, "what was made is kept on the card");
    assert_eq!(at_the_limit(&f), 2);

    let q = quote(&mut f);
    assert_eq!((&q["usual"][0]["jobs"], &q["usual"][0]["each"]["micros"]), (&json!(2), &json!(30_000)), "only what is missing: {q}");
    // The same limit lets the two through: it counts this run alone.
    start_with(&mut f, &q, json!({"USD": 100_000})).unwrap();
    drive(&mut f);
    assert!(active(&f).incomplete.is_none());
    assert_eq!((f.keeper.billed(), spent(&f)), (5, 150_000), "nothing was made or paid for twice");
    assert_eq!(f.keeper.sent().len(), 5);
}

#[test]
fn a_model_that_ran_before_stops_before_it_passes_the_amount() {
    let mut f = metered();
    let q = quote(&mut f);
    start_with(&mut f, &q, json!({"USD": 30_000})).unwrap();
    drive(&mut f);
    assert_eq!((f.keeper.billed(), at_the_limit(&f)), (1, 4));
    let q = quote(&mut f);
    // One job costs more than this, as the log knows by now: nothing is sent at all.
    start_with(&mut f, &q, json!({"USD": 29_999})).unwrap();
    drive(&mut f);
    assert_eq!((f.keeper.billed(), spent(&f)), (1, 30_000));
}

#[test]
fn an_amount_that_is_none_is_refused_and_a_budget_still_holds() {
    let mut f = metered();
    let q = quote(&mut f);
    for bad in [json!({}), json!({"usd": 5}), json!({"USD": -1}), json!({"USD": 1.5}), json!("5"), json!({"": 1})] {
        assert!(start_with(&mut f, &q, bad.clone()).is_err(), "{bad}");
    }
    assert_eq!(f.keeper.billed(), 0);
    let cap = nodecraft_types::Money::new(nodecraft_types::Currency::USD, 1_000_000);
    f.host.set_budgets(&mut f.session, Budgets { project: Some(cap), ..Budgets::default() });
    let q = quote(&mut f);
    assert_eq!(q["allowed"], false, "a cap refuses what it can't count: {q}");
    assert!(start_with(&mut f, &q, json!({"USD": u64::MAX})).is_err(), "however high the amount");
    assert_eq!(f.keeper.billed(), 0);
}

/// The provider never says what a job cost: the count of jobs is all there is to hold it to, and
/// nobody waits to learn more.
#[test]
fn a_provider_that_says_no_cost_is_held_to_the_count_of_jobs() {
    let mut f = metered();
    *f.keeper.says_cost.lock().unwrap() = None;
    let q = quote(&mut f);
    start_with(&mut f, &q, json!({"USD": 10_000})).unwrap();
    drive(&mut f);
    assert_eq!((f.keeper.billed(), at_the_limit(&f)), (5, 0));
    assert!(active(&f).incomplete.is_none());
}

/// The job that goes ahead never comes back: stopping the run stops those that wait for it too, and
/// they aren't sent.
#[test]
fn jobs_that_wait_for_the_first_one_can_be_stopped() {
    let mut f = metered();
    all(&f, Mode::Hang);
    let q = quote(&mut f);
    start_with(&mut f, &q, json!({"USD": 100_000})).unwrap();
    pump_until(&mut f, "the first job is out", |f| f.keeper.billed() == 1);
    for _ in 0..20 {
        f.host.pump(&mut f.session);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(f.keeper.billed(), 1, "the others wait to learn what it costs");
    f.host.cancel_all();
    drive(&mut f);
    assert_eq!(f.keeper.billed(), 1);
}

/// It fails: the next one goes ahead in its place, here until none is left.
#[test]
fn a_first_job_that_fails_holds_nobody_up() {
    let mut f = metered();
    all(&f, Mode::Fail);
    let q = quote(&mut f);
    start_with(&mut f, &q, json!({"USD": 1_000_000})).unwrap();
    drive(&mut f);
    assert_eq!(f.keeper.billed(), 5);
}

/// A priced run can be given more room than its price, never less.
#[test]
fn the_amount_covers_the_known_price() {
    let mut f = fixture();
    let q = quote(&mut f);
    assert_eq!(q["totals"]["USD"]["micros"], 20_000);
    let mut start = |stop_at: serde_json::Value| {
        let accept = json!({"token": q["token"], "amounts": {"USD": 20_000}, "stop_at": stop_at});
        f.session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER], "accept": accept}))
    };
    assert!(start(json!({"USD": 19_999})).is_err() && start(json!({"EUR": 90_000})).is_err());
    start(json!({"USD": 30_000})).unwrap();
    drive(&mut f);
    assert_eq!((f.keeper.billed(), spent(&f)), (2, 20_000));
}
