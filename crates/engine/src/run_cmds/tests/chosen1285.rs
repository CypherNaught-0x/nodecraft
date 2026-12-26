//! Runs around a card that shows a result a person chose (#1285): what they make again with it, and which end
//! the choice.
use super::*;
use nodecraft_exec::chosen::CHOSEN_CONFIG;

fn result(n: u8) -> GenerationId {
    GenerationId::from_bytes([n; 16])
}

fn choose(s: &mut Session, card: u8, generation: u8) {
    s.dispatch("history.select", &json!({"canvas": C, "id": id(card), "generation": result(generation)})).unwrap();
    assert!(node_of(s, card).config.contains_key(CHOSEN_CONFIG));
}

fn quote(s: &mut Session, mode: &str, nodes: &[u8]) -> Value {
    let nodes: Vec<NodeId> = nodes.iter().map(|n| id(*n)).collect();
    s.dispatch("run.quote", &json!({"canvas": C, "mode": mode, "nodes": nodes})).unwrap()
}

fn start(s: &mut Session, mode: &str, nodes: &[u8], quote: &Value) {
    let nodes: Vec<NodeId> = nodes.iter().map(|n| id(*n)).collect();
    let accept = json!({"token": quote["token"], "amounts": {"USD": 1_000_000}, "partial": true, "unpriced_jobs": 16});
    s.dispatch("run.start", &json!({"canvas": C, "mode": mode, "nodes": nodes, "accept": accept})).unwrap();
}

fn steps(quote: &Value) -> Vec<Value> {
    quote["steps"].as_array().unwrap().iter().map(|step| step["node"].clone()).collect()
}

fn listed(cards: &[u8]) -> Vec<Value> {
    cards.iter().map(|n| json!(id(*n))).collect()
}

/// Text 1 → write 4 → write 6 → generator 2. The writes have results 40 and 60 for “a fox” and then 41 and 61
/// for “a wolf”, which the text says; the generator's is made from 61.
fn chain() -> (Session, Started) {
    let (mut s, started) = session(Budgets::default(), true);
    for card in [4, 6] {
        s.dispatch("node.create", &json!({"canvas": C, "id": id(card), "kind": "test.write", "pos": {"x": 0, "y": 0}})).unwrap();
    }
    s.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([10; 16])})).unwrap();
    s.dispatch("node.remove", &json!({"canvas": C, "id": id(3)})).unwrap();
    for (e, from, to) in [(12u8, 1u8, 4u8), (13, 4, 6), (14, 6, 2)] {
        let from = Endpoint { node: id(from), port: "out".into() };
        let edge = Edge { id: EdgeId::from_bytes([e; 16]), from, to: Endpoint { node: id(to), port: "in".into() }, order: 0 };
        s.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }
    record_current(&mut s, 4, 40);
    record_current(&mut s, 6, 60);
    text(&mut s, "a wolf");
    record_current(&mut s, 4, 41);
    record_current(&mut s, 6, 61);
    record_current(&mut s, 2, 20);
    (s, started)
}

#[test]
fn a_paid_card_never_runs_on_a_choice_whose_inputs_the_run_makes_again() {
    let (mut s, _) = chain();
    choose(&mut s, 6, 60);
    // Nothing before it changed: the paid card is made from it.
    assert_eq!(steps(&quote(&mut s, "with_upstream", &[2])), listed(&[2]));
    text(&mut s, "a hen");
    for (mode, nodes) in [("all_stale", &[][..]), ("pending", &[]), ("with_upstream", &[4, 2]), ("with_upstream", &[2])] {
        let quote = quote(&mut s, mode, nodes);
        assert_eq!((steps(&quote), quote["reused"].clone()), (listed(&[4, 6, 2]), json!([])), "{mode} {nodes:?}");
    }
    // A run from the paid card on makes nothing before it, and says what it reads.
    let quote = quote(&mut s, "from_here", &[2]);
    assert_eq!((steps(&quote), quote["reads"].clone()), (listed(&[2]), json!([{"node": id(2), "from": id(6), "state": "outdated"}])));
}

#[test]
fn a_choice_the_paid_card_cannot_read_blocks_nothing() {
    let (mut s, _) = chain();
    choose(&mut s, 6, 60);
    // As after `technique.upgrade`: the result has more outputs than the card.
    let mut write = node_of(&s, 6).clone();
    write.history[0].outputs.push(V::Text("more".into()));
    s.apply_remote(nodecraft_graph::Changeset::new(vec![Change::SetNode { canvas: C, node: write }])).unwrap();
    let quote = quote(&mut s, "with_upstream", &[2]);
    assert_eq!(quote["allowed"], true, "{quote}");
}

#[test]
fn a_run_from_a_card_with_a_choice_brings_it_up_to_date_whatever_reads_it() {
    let (mut s, started) = chain();
    choose(&mut s, 4, 40);
    // Its own result is there already, and what follows is right for that again: nothing is to be paid but 2.
    let quoted = quote(&mut s, "from_here", &[4]);
    assert!(quoted["reused"].as_array().unwrap().contains(&json!(id(4))), "{quoted}");
    start(&mut s, "from_here", &[4], &quoted);
    assert_eq!(node_of(&s, 4).active, Some(result(41)));
    assert!(!node_of(&s, 4).config.contains_key(CHOSEN_CONFIG));
    started.lock().unwrap().clear();
    // Without caching, or with that result gone, it runs.
    choose(&mut s, 4, 40);
    s.dispatch("node.cache_set", &json!({"canvas": C, "id": id(4), "enabled": false})).unwrap();
    assert_eq!(steps(&quote(&mut s, "from_here", &[4]))[0], json!(id(4)));
    s.dispatch("node.cache_set", &json!({"canvas": C, "id": id(4), "enabled": null})).unwrap();
    s.dispatch("history.delete", &json!({"canvas": C, "id": id(4), "generation": result(41)})).unwrap();
    assert_eq!(steps(&quote(&mut s, "from_here", &[4]))[0], json!(id(4)));
}

#[test]
fn a_run_that_does_not_name_a_choice_leaves_it() {
    let (mut s, started) = chain();
    // The writes alone: 6 is the last card of every run.
    s.dispatch("node.remove", &json!({"canvas": C, "id": id(2)})).unwrap();
    choose(&mut s, 6, 60);
    for (mode, nodes) in [("from_here", &[4][..]), ("selected", &[4, 6]), ("workflow", &[]), ("pending", &[]), ("all_stale", &[])] {
        let quoted = quote(&mut s, mode, nodes);
        assert_eq!(steps(&quoted), listed(&[]), "{mode}");
        start(&mut s, mode, nodes, &quoted);
        assert_eq!(node_of(&s, 6).active, Some(result(60)), "{mode}");
        assert!(node_of(&s, 6).config.contains_key(CHOSEN_CONFIG));
        // One without steps may be handed over all the same.
        assert!(started.lock().unwrap().drain(..).all(|run| run.quote().steps.is_empty()), "{mode}");
    }
    let quoted = quote(&mut s, "with_upstream", &[6]);
    start(&mut s, "with_upstream", &[6], &quoted);
    assert_eq!(node_of(&s, 6).active, Some(result(61)), "named alone");
    assert!(started.lock().unwrap().is_empty());
}
