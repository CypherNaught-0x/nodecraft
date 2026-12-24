//! A run given an amount to stop at (#1239): jobs without a price beforehand are counted at what
//! they turn out to cost, what was made is kept, and going on afterwards quotes, runs and charges
//! only what is missing.
use super::*;
use nodecraft_engine::run_jobs::{JobState, cause_of, is_limit_stop};

pub(super) const UNKNOWN: &str = r#"type = "by_usage", currency = "USD""#;

/// Five prompts, each of which costs 0.03 USD once it is made.
pub(super) fn metered() -> Fixture {
    let mut f = fixture_of(catalog(UNKNOWN));
    *f.keeper.says_cost.lock().unwrap() = Some(30_000);
    let lines = json!({"canvas": C, "id": BATCH, "name": "text", "value": {"type": "text", "value": "a fox\nan owl\na hen\na cow\na pig"}});
    f.session.dispatch("node.param_set", &lines).unwrap();
    f
}

fn all(f: &Fixture, mode: Mode) {
    ["a fox", "an owl", "a hen", "a cow", "a pig"].into_iter().for_each(|prompt| f.keeper.set(prompt, mode));
}

pub(super) fn quote(f: &mut Fixture) -> serde_json::Value {
    f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]})).unwrap()
}

pub(super) fn start_with(f: &mut Fixture, q: &serde_json::Value, stop_at: serde_json::Value) -> Result<serde_json::Value, nodecraft_types::Error> {
    let accept = json!({"token": q["token"], "partial": true, "unpriced_jobs": 5, "amounts": {}, "stop_at": stop_at});
    f.session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER], "accept": accept}))
}

/// The painter on one text of its own, making `count` variations.
pub(super) fn varied(f: &mut Fixture, count: usize) {
    let text = f.session.kinds().get("source.text").unwrap();
    let text = text.instantiate_instance(NodeId::from_bytes([4; 16]), Default::default(), &[("text".into(), Value::Text("a fox".into()))].into()).unwrap();
    let into: Vec<_> = f.session.document().canvases()[&C].edges().values().filter(|edge| edge.to.node == PAINTER).cloned().collect();
    let [old] = &into[..] else { panic!("{into:?}") };
    let mut edge = old.clone();
    f.session.dispatch("edge.disconnect", &json!({"canvas": C, "id": old.id})).unwrap();
    f.session.dispatch("node.add", &json!({"canvas": C, "node": text})).unwrap();
    (edge.id, edge.from.node, edge.from.port) = (EdgeId::from_bytes([14; 16]), NodeId::from_bytes([4; 16]), "out".into());
    f.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    f.session.dispatch("node.variations_set", &json!({"canvas": C, "id": PAINTER, "count": count})).unwrap();
}

pub(super) fn spent(f: &Fixture) -> u64 {
    f.budget.log.lock().unwrap().entries().map(|entry| entry.cost.micros).sum()
}

pub(super) fn at_the_limit(f: &Fixture) -> usize {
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

/// Two of four variations were made before the limit: going on quotes, makes and charges the other two,
/// whether or not the card reuses results the project has.
#[test]
fn a_run_goes_on_with_the_variations_that_are_missing() {
    for cached in [false, true] {
        let mut f = metered();
        varied(&mut f, 4);
        f.session.dispatch("node.cache_set", &json!({"canvas": C, "id": PAINTER, "enabled": cached})).unwrap();
        let q = quote(&mut f);
        assert_eq!(q["usual"][0]["jobs"], 4, "{q}");
        start_with(&mut f, &q, json!({"USD": 70_000})).unwrap();
        let notices = drive(&mut f);
        assert_eq!((f.keeper.billed(), made(&f), spent(&f)), (2, 2, 60_000));
        let reason = notices.iter().find_map(|notice| if let RunNotice::Failed { reason, .. } = notice { Some(reason.as_str()) } else { None }).unwrap();
        assert!(reason.starts_with("2 of 4 variations didn't finish: budget: ") && is_limit_stop(reason), "{reason}");
        assert_eq!(cause_of(reason), Some(nodecraft_providers::ErrorKind::Budget));

        let left = json!({"canvas": C, "mode": "selected", "nodes": [PAINTER], "variations": {(PAINTER.to_string()): 2}});
        let q = f.session.dispatch("run.quote", &left).unwrap();
        assert_eq!((&q["usual"][0]["jobs"], &q["reused"]), (&json!(2), &json!([])), "cached {cached}: {q}");
        let mut start = left.clone();
        start["accept"] = json!({"token": q["token"], "partial": true, "unpriced_jobs": 2, "amounts": {}, "stop_at": {"USD": 70_000}});
        // The token is this run's alone: not one of all four, nor of another number.
        for other in [json!({}), json!({(PAINTER.to_string()): 1}), json!({(PAINTER.to_string()): 4})] {
            let mut start = start.clone();
            start["variations"] = other.clone();
            assert!(f.session.dispatch("run.start", &start).is_err(), "{other}");
        }
        f.session.dispatch("run.start", &start).unwrap();
        drive(&mut f);
        assert_eq!((f.keeper.billed(), made(&f), spent(&f)), (4, 4, 120_000), "cached {cached}: four in all, each paid for once");
    }
}

#[test]
fn a_priced_card_costs_what_the_missing_variations_do() {
    let mut f = fixture();
    varied(&mut f, 4);
    let ask = |f: &mut Fixture, most: usize| {
        f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER], "variations": {(PAINTER.to_string()): most}})).unwrap()
    };
    assert_eq!(ask(&mut f, 3)["totals"]["USD"]["micros"], 30_000);
    assert_eq!(ask(&mut f, 20)["totals"]["USD"]["micros"], 40_000, "never more than the card asks for");
    let whole = quote(&mut f);
    assert_ne!(whole["token"], ask(&mut f, 4)["token"], "made anew is not the same as reused");
}

#[test]
fn a_number_of_variations_that_is_none_is_refused() {
    let mut f = metered();
    varied(&mut f, 4);
    let painter = PAINTER.to_string();
    for bad in [
        json!({(painter.as_str()): 0}),
        json!({(painter.as_str()): 21}),
        json!({(painter.as_str()): -1}),
        json!({(painter.as_str()): 1.5}),
        json!({(BATCH.to_string()): 1}),
        json!({"x": 1}),
        json!([1]),
        json!(2),
    ] {
        for command in ["run.quote", "run.estimate"] {
            assert!(f.session.dispatch(command, &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER], "variations": bad})).is_err(), "{command} {bad}");
        }
    }
    let whole = json!({"canvas": C, "mode": "workflow", "variations": {(painter.as_str()): 1}});
    assert!(f.session.dispatch("run.quote", &whole).is_err(), "a run of the whole canvas names no cards");
    assert_eq!(f.keeper.billed(), 0);
}

/// A retry under a new key can use up the accepted count: that is no limit in money.
#[test]
fn a_used_up_count_is_not_called_an_amount() {
    use nodecraft_engine::run_jobs::{COUNT_HINT, COUNT_LABEL, LIMIT_LABEL, failure_hint, failure_label};
    let budget = nodecraft_providers::ErrorKind::Budget;
    let count = "budget: the run's accepted 3 jobs of unknown price are used up; quote and accept again to continue";
    for reason in [count.to_owned(), format!("1 of 4 items didn't finish: {count}")] {
        assert!(is_limit_stop(&reason), "it can go on");
        assert_eq!((failure_label(budget, &reason), failure_hint(budget, &reason)), (COUNT_LABEL, COUNT_HINT));
    }
    let amount = "budget: the run stopped at its limit of 0.10 USD; quote and accept a higher one to go on";
    assert_eq!(failure_label(budget, amount), LIMIT_LABEL);
}

/// A batch's partial result says what it lacks, whatever the runs after it made.
#[test]
fn a_batch_that_went_on_and_made_nothing_lacks_what_it_did() {
    let mut f = metered();
    let q = quote(&mut f);
    start_with(&mut f, &q, json!({"USD": 70_000})).unwrap();
    drive(&mut f);
    assert_eq!(f.keeper.billed(), 2);
    for _ in 0..2 {
        let q = quote(&mut f);
        assert_eq!(q["usual"][0]["jobs"], 3, "{q}");
        start_with(&mut f, &q, json!({"USD": 20_000})).unwrap();
        let notices = drive(&mut f);
        let said =
            notices.iter().any(|notice| matches!(notice, RunNotice::Failed { reason, .. } if reason.starts_with("3 of 5 items didn't finish: budget: ")));
        assert!(said, "{notices:?}");
        assert_eq!((f.keeper.billed(), active(&f).incomplete.unwrap().missing.len()), (2, 3));
    }
    let q = quote(&mut f);
    start_with(&mut f, &q, json!({"USD": 100_000})).unwrap();
    drive(&mut f);
    assert_eq!((f.keeper.billed(), active(&f).incomplete), (5, None));
}
