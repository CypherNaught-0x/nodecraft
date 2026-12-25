//! `run.from_here` (#1258): chosen cards and what follows them, quoted first, with nothing before
//! them run; and what a bypassed card means for a quote.
use super::whole965::{steps, through_an_action};
use super::*;

fn from_here(s: &mut Session, nodes: &[u8]) -> Value {
    s.dispatch("run.from_here", &json!({"canvas": C, "nodes": nodes.iter().map(|n| id(*n)).collect::<Vec<_>>()})).unwrap()
}

fn bypass(s: &mut Session, node: u8, bypassed: bool) -> Value {
    s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [id(node)], "bypassed": bypassed})).unwrap()
}

fn read(node: u8, from: u8, state: &str) -> Value {
    json!([{"node": id(node), "from": id(from), "state": state}])
}

/// Card 5 without the reuse of results that free cards have, so that it runs when it is asked to.
fn always_runs(s: &mut Session) {
    s.dispatch("node.cache_set", &json!({"canvas": C, "id": id(5), "enabled": false})).unwrap();
}

#[test]
fn a_run_from_a_card_quotes_it_and_what_follows_and_starts_only_that() {
    let (mut s, started) = through_an_action(false);
    always_runs(&mut s);
    let revision = s.revision();
    let quote = from_here(&mut s, &[5]);
    assert_eq!((s.revision(), quote["mode"].clone()), (revision, json!("from_here")));
    assert_eq!(steps(&quote), vec![json!(id(5)), json!(id(6))], "5 runs although it is up to date, 2 before it doesn't");
    assert_eq!(quote["reads"], json!([]));
    let accept = json!({"token": quote["token"], "amounts": {"USD": 1_000_000}, "partial": true, "unpriced_jobs": 16});
    // The token is for these cards in this mode alone.
    for other in [
        json!({"canvas": C, "mode": "from_here", "nodes": [id(2)], "accept": accept}),
        json!({"canvas": C, "mode": "selected", "nodes": [id(5)], "accept": accept}),
    ] {
        assert!(s.dispatch("run.start", &other).is_err(), "{other}");
    }
    assert!(started.lock().unwrap().is_empty());
    s.dispatch("run.start", &json!({"canvas": C, "mode": "from_here", "nodes": [id(5)], "accept": accept})).unwrap();
    let requests = std::mem::take(&mut *started.lock().unwrap());
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].quote().steps.iter().map(|step| step.node).collect::<Vec<_>>(), vec![id(5), id(6)]);
}

#[test]
fn a_chosen_card_that_reuses_its_result_costs_nothing_and_what_follows_still_runs() {
    let (mut s, _) = through_an_action(false);
    let quote = from_here(&mut s, &[5]);
    assert_eq!((steps(&quote), quote["reused"].clone()), (vec![json!(id(6))], json!([id(5)])));
    assert_eq!(quote["totals"]["USD"]["micros"], 40_000);
}

#[test]
fn an_out_of_date_result_before_it_is_used_and_named_and_a_missing_one_blocks_by_name() {
    let (mut s, _) = through_an_action(true);
    always_runs(&mut s);
    let quote = from_here(&mut s, &[5]);
    assert_eq!(steps(&quote), vec![json!(id(5)), json!(id(6))]);
    assert_eq!(quote["reads"], read(5, 2, "outdated"));
    assert_eq!(quote["allowed"], true);
    // Generator 2 of the plain fixture has no result, and a card after it asks for one.
    let (mut s, started) = session(Budgets::default(), true);
    let writer = s.kinds().get("test.write").unwrap().descriptor().instantiate(id(4), &Default::default()).unwrap();
    s.dispatch("node.add", &json!({"canvas": C, "node": writer})).unwrap();
    s.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([10; 16])})).unwrap();
    for (e, from, to) in [(12u8, 1u8, 4u8), (13, 4, 2)] {
        let wire = Edge {
            id: EdgeId::from_bytes([e; 16]),
            from: Endpoint { node: id(from), port: "out".into() },
            to: Endpoint { node: id(to), port: "in".into() },
            order: 0,
        };
        s.dispatch("edge.connect", &json!({"canvas": C, "edge": wire})).unwrap();
    }
    let quote = from_here(&mut s, &[2]);
    assert_eq!((quote["allowed"].clone(), quote["steps"].clone(), quote["totals"].clone()), (json!(false), json!([]), json!({})));
    assert_eq!(quote["reads"], read(2, 4, "missing"));
    let said = quote["blocked"][0].as_str().unwrap();
    assert!(said.contains("[input_unavailable]") && said.contains(&id(4).to_string()), "{said}");
    let start = json!({"canvas": C, "mode": "from_here", "nodes": [id(2)], "accept": {"token": quote["token"], "amounts": {"USD": 1_000_000}, "partial": true, "unpriced_jobs": 16}});
    assert!(s.dispatch("run.start", &start).is_err(), "a blocked run never starts");
    assert!(started.lock().unwrap().is_empty());
}

#[test]
fn a_bypassed_card_is_never_priced_and_what_it_cannot_feed_says_so() {
    let (mut s, started) = through_an_action(false);
    bypass(&mut s, 5, true);
    // 5 makes text from an image: past it there is no text for 6.
    let quote = from_here(&mut s, &[6]);
    assert_eq!(quote["reads"], read(6, 5, "bypassed"));
    let said = quote["blocked"][0].as_str().unwrap();
    assert!(said.contains("[bypassed]") && said.contains(&id(5).to_string()), "{said}");
    assert!(
        s.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [id(5)]})).unwrap_err().message.contains("bypass"),
        "it can't be asked for alone"
    );
    // The generator that costs is bypassed: the workflow doesn't price it, and it never starts.
    bypass(&mut s, 5, false);
    bypass(&mut s, 2, true);
    let quote = s.dispatch("run.workflow", &json!({"canvas": C})).unwrap();
    assert!(!quote["steps"].as_array().unwrap().iter().any(|step| step["node"] == json!(id(2))), "{quote}");
    assert!(started.lock().unwrap().is_empty());
}

#[test]
fn past_a_bypassed_card_the_price_is_known_again() {
    let (mut s, _) = session(Budgets::default(), true);
    let writer = s.kinds().get("test.write").unwrap().descriptor().instantiate(id(4), &Default::default()).unwrap();
    s.dispatch("node.add", &json!({"canvas": C, "node": writer})).unwrap();
    s.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([10; 16])})).unwrap();
    for (e, from, to) in [(12u8, 1u8, 4u8), (13, 4, 2)] {
        let wire = Edge {
            id: EdgeId::from_bytes([e; 16]),
            from: Endpoint { node: id(from), port: "out".into() },
            to: Endpoint { node: id(to), port: "in".into() },
            order: 0,
        };
        s.dispatch("edge.connect", &json!({"canvas": C, "edge": wire})).unwrap();
    }
    bypass(&mut s, 4, true);
    // From the bypassed card: what follows it, reading the text wired into it.
    let quote = from_here(&mut s, &[4]);
    assert_eq!(steps(&quote), vec![json!(id(2))]);
    assert_eq!((quote["complete"].clone(), quote["totals"]["USD"]["micros"].clone()), (json!(true), json!(120_000)));
}

#[test]
fn bad_requests_are_errors() {
    let (mut s, _) = through_an_action(false);
    let missing = NodeId::from_bytes([99; 16]);
    for bad in [
        json!({"canvas": C}),
        json!({"canvas": C, "nodes": []}),
        json!({"canvas": C, "nodes": [missing]}),
        json!({"canvas": C, "nodes": [id(5)], "mode": "selected"}),
    ] {
        assert!(s.dispatch("run.from_here", &bad).is_err(), "{bad}");
    }
    // Fewer variations are for cards run by name, not for what follows them.
    let fewer = json!({"canvas": C, "mode": "from_here", "nodes": [id(5)], "variations": {(id(5).to_string()): 1}});
    assert!(s.dispatch("run.quote", &fewer).is_err());
}
