//! A card fed by another card of the same run makes a known number of jobs when its kind fixes
//! it, so a chain of priced cards has a whole price (#1239), and is charged exactly that.
use super::*;

fn quote(f: &mut Fixture, nodes: &[NodeId]) -> serde_json::Value {
    f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": nodes})).unwrap()
}

fn spent(f: &Fixture) -> u64 {
    f.budget.log.lock().unwrap().entries().map(|entry| entry.cost.micros).sum()
}

#[test]
fn a_chain_over_a_batch_is_priced_whole_and_charged_that() {
    let mut f = fixture_with_step();
    let q = quote(&mut f, &[STEP, PAINTER]);
    assert_eq!((&q["complete"], &q["estimated"], &q["provisional"]), (&json!(true), &json!([]), &json!([])), "{q}");
    assert_eq!(q["totals"]["USD"]["micros"], 20_000, "one job for each of the batch's two items");
    let painter = q["steps"].as_array().unwrap().iter().find(|step| step["node"] == json!(PAINTER)).unwrap();
    assert_eq!(painter["jobs"], 2);
    // Accepted as a whole price: no part of it is unknown.
    let accept = json!({"token": q["token"], "amounts": {"USD": 20_000}});
    f.session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [STEP, PAINTER], "accept": accept})).unwrap();
    drive(&mut f);
    assert!(active(&f).incomplete.is_none());
    assert_eq!((f.keeper.billed(), spent(&f)), (2, 20_000), "exactly the quote");
}

#[test]
fn a_chain_counts_every_variation() {
    let mut f = fixture_with_step();
    // Without the batch, the step has one text and the painter makes one image per variation.
    f.session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([11; 16])})).unwrap();
    let text = f.session.kinds().get("source.text").unwrap();
    let text = text.instantiate_instance(NodeId::from_bytes([4; 16]), Default::default(), &[("text".into(), Value::Text("a hen".into()))].into()).unwrap();
    f.session.dispatch("node.add", &json!({"canvas": C, "node": text})).unwrap();
    let edge = json!({"id": EdgeId::from_bytes([13; 16]), "from": {"node": NodeId::from_bytes([4; 16]), "port": "out"}, "to": {"node": STEP, "port": "text"}, "order": 0});
    f.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    f.session.dispatch("node.variations_set", &json!({"canvas": C, "id": PAINTER, "count": 3})).unwrap();
    let q = quote(&mut f, &[STEP, PAINTER]);
    assert_eq!((&q["complete"], &q["totals"]["USD"]["micros"]), (&json!(true), &json!(30_000)), "{q}");
    start_nodes(&mut f, &[STEP, PAINTER]);
    drive(&mut f);
    assert_eq!((f.keeper.billed(), spent(&f)), (3, 30_000));
}

#[test]
fn a_session_limit_refuses_a_whole_chain_before_its_first_job() {
    // Counted as one job, as it was, the painter's 0.02 USD would have passed a 0.01 USD limit.
    let mut f = fixture_with_step();
    {
        let budgets = Budgets { session: Some(nodecraft_types::Money::new(nodecraft_types::Currency::USD, 10_000)), ..Budgets::default() };
        f.host.set_budgets(&mut f.session, budgets);
    }
    let q = quote(&mut f, &[STEP, PAINTER]);
    assert_eq!(q["allowed"], false, "{q}");
    assert!(q["blocks"][0].as_str().unwrap().contains("0.02 USD"), "{q}");
}

/// A step that asks a provider always knows how many jobs it makes, so a list of unknown length never
/// turns into jobs that weren't counted, priced or accepted. A kind that breaks this needs an amount to
/// stop at that governs them before it ships.
#[test]
fn every_kind_that_asks_a_provider_fixes_its_job_count() {
    let f = fixture();
    let kinds = f.session.kinds();
    let generating: Vec<_> = kinds.descriptors().filter(|kind| kind.category == nodecraft_nodes::Category::Generation).map(|kind| kind.id.clone()).collect();
    assert!(generating.len() >= 2, "{generating:?}");
    // No kind may look at the card for it, so any card will do.
    let painter = &f.session.document().canvases()[&C].nodes()[&PAINTER];
    for id in generating {
        assert!(kinds.get(&id).unwrap().fixed_jobs(painter).is_some(), "{id}");
    }
}

/// The same for a card whose price isn't known before it ran: the amount to stop at holds the chain,
/// since every job of it was counted.
#[test]
fn a_chain_without_a_price_counts_its_jobs_and_stops_at_the_amount() {
    let mut f = fixture_with_step_on(catalog(r#"type = "by_usage", currency = "USD""#));
    *f.keeper.says_cost.lock().unwrap() = Some(30_000);
    let q = quote(&mut f, &[STEP, PAINTER]);
    assert_eq!((&q["usual"][0]["jobs"], &q["estimated"]), (&json!(2), &json!([])), "{q}");
    let accept = json!({"token": q["token"], "amounts": {}, "partial": true, "unpriced_jobs": 2, "stop_at": {"USD": 30_000}});
    f.session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [STEP, PAINTER], "accept": accept})).unwrap();
    drive(&mut f);
    assert_eq!((f.keeper.billed(), spent(&f)), (1, 30_000), "the amount, not the count, ended it");
}
