//! Bypassed cards (#1258) with real jobs: what was paid for before, during and after the switch is used and
//! bought once.
use super::*;

const TALE: NodeId = NodeId::from_bytes([0x31; 16]);
/// Makes a wolf of the fox in the text.
const SWAP: NodeId = NodeId::from_bytes([0x32; 16]);
/// Makes a smaller picture.
const SMALL: NodeId = NodeId::from_bytes([0x33; 16]);

fn create(f: &mut Limited, id: NodeId, kind: &str, params: &[(&str, Value)]) {
    f.s.dispatch("node.create", &json!({"canvas": C, "id": id, "kind": kind, "pos": {"x": 0, "y": 600}})).unwrap();
    for (name, value) in params {
        f.s.dispatch("node.param_set", &json!({"canvas": C, "id": id, "name": name, "value": value})).unwrap();
    }
}
fn unplug(f: &mut Limited, node: NodeId, port: &str) {
    let old: Vec<EdgeId> = canvas(&f.s).edges().values().filter(|edge| edge.to.node == node && edge.to.port == port).map(|edge| edge.id).collect();
    for id in old {
        f.s.dispatch("edge.disconnect", &json!({"canvas": C, "id": id})).unwrap();
    }
}
fn link(f: &mut Limited, from: NodeId, to: (NodeId, &str)) {
    let id = EdgeId::from_bytes([u8::try_from(canvas(&f.s).edges().len()).unwrap() + 0x60; 16]);
    let edge = json!({"id": id, "from": {"node": from, "port": "out"}, "to": {"node": to.0, "port": to.1}, "order": 0});
    f.s.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
}
fn show(f: &mut Limited, node: NodeId, result: GenerationId) {
    f.s.dispatch("history.select", &json!({"canvas": C, "id": node, "generation": result})).unwrap();
}
fn switch(f: &mut Limited, card: NodeId, bypassed: bool) {
    f.s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [card], "bypassed": bypassed})).unwrap();
}
fn stale(f: &Limited, node: NodeId) -> bool {
    nodecraft_exec::staleness::stale(canvas(&f.s), f.s.kinds()).unwrap().contains(&node)
}
fn results(f: &Limited, node: NodeId) -> Vec<GenerationId> {
    canvas(&f.s).nodes()[&node].history.iter().map(|result| result.id).collect()
}
fn shown(f: &Limited, node: NodeId) -> Option<GenerationId> {
    canvas(&f.s).nodes()[&node].active
}

/// The film of picture 1, whose prompt comes from a text with a word replaced on the way. The replaced text is
/// there already.
fn told_film() -> Limited {
    let mut f = limited(A_CALL, false);
    show(&mut f, FOX, g(1));
    unplug(&mut f, FILM, "prompt");
    create(&mut f, TALE, "source.text", &[("text", text("A fox in the snow"))]);
    create(&mut f, SWAP, "text.replace", &[("find", text("fox")), ("replacement", text("wolf"))]);
    link(&mut f, TALE, (SWAP, "text"));
    link(&mut f, SWAP, (FILM, "prompt"));
    assert_eq!(f.run(&[SWAP], None), 0);
    f
}
/// Puts the card that makes the fox's picture smaller before an input.
fn make_smaller(f: &mut Limited, node: NodeId, port: &str) {
    create(f, SMALL, "image.resize", &[]);
    link(f, FOX, (SMALL, "image"));
    link(f, SMALL, (node, port));
    assert_eq!(f.run(&[SMALL], None), 0);
}
fn retell(f: &mut Limited, words: &str) {
    f.s.dispatch("node.param_set", &json!({"canvas": C, "id": SWAP, "name": "replacement", "value": text(words)})).unwrap();
    f.run(&[SWAP], None);
}

/// A paid film is under way when the card before it is bypassed: it is shown once the card is back, not the
/// old one, and nobody is offered to buy it again.
#[test]
fn a_paid_result_that_comes_while_a_card_before_it_is_bypassed_is_shown_once_that_is_back() {
    for (old, back_first) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut f = told_film();
        if old {
            assert_eq!(f.run(&[FILM], None), 1);
            retell(&mut f, "bear");
            assert!(stale(&f, FILM));
        }
        let before = results(&f, FILM);
        *f.meter.slow.lock().unwrap() = true;
        f.start(&[FILM], None);
        while f.meter.billed() <= before.len() {
            f.host.pump(&mut f.s);
        }
        switch(&mut f, SWAP, true);
        if back_first {
            switch(&mut f, SWAP, false);
        }
        *f.meter.slow.lock().unwrap() = false;
        f.settle();
        let paid = *results(&f, FILM).last().unwrap();
        assert_eq!(results(&f, FILM).len(), before.len() + 1);
        if !back_first {
            assert!(stale(&f, FILM), "it was made with the card");
            switch(&mut f, SWAP, false);
        }
        assert_eq!((shown(&f, FILM), stale(&f, FILM)), (Some(paid), false), "old: {old}, back first: {back_first}");
        assert_eq!(f.meter.billed(), before.len() + 1);
        // There is nothing left to run, whatever is asked for.
        let quoted = f.s.dispatch("run.quote", &json!({"canvas": C, "mode": "all_stale", "nodes": []})).unwrap();
        assert_eq!(quoted["steps"], json!([]), "{quoted}");
    }
}

/// The same while both sides are bought: each side has its own film, and neither is bought twice.
#[test]
fn a_film_for_each_side_is_bought_once_whatever_is_switched_while_it_runs() {
    let mut f = told_film();
    *f.meter.slow.lock().unwrap() = true;
    f.start(&[FILM], None);
    while f.meter.billed() < 1 {
        f.host.pump(&mut f.s);
    }
    switch(&mut f, SWAP, true);
    *f.meter.slow.lock().unwrap() = false;
    f.settle();
    assert_eq!(f.run(&[FILM], None), 1, "without the wolf it is another film");
    let made = results(&f, FILM);
    for _ in 0..2 {
        switch(&mut f, SWAP, false);
        assert_eq!((shown(&f, FILM), stale(&f, FILM)), (Some(made[0]), false));
        switch(&mut f, SWAP, true);
        assert_eq!((shown(&f, FILM), stale(&f, FILM)), (Some(made[1]), false));
    }
    assert_eq!((f.meter.billed(), f.spent()), (2, 2 * EACH));
}

/// One of a batch's films is refused, and the others come while the card before them is bypassed.
#[test]
fn the_part_of_a_batch_that_came_is_shown_and_only_the_rest_is_bought() {
    let mut f = told_film();
    assert_eq!(f.run(&[FILM], None), 1);
    go(&mut f.s, chosen(FOX, &[1, 2, 3]));
    retell(&mut f, "bear");
    *f.meter.fails.lock().unwrap() = Some("film 2".into());
    *f.meter.slow.lock().unwrap() = true;
    f.start(&[FILM], None);
    while f.meter.billed() < 3 {
        f.host.pump(&mut f.s);
    }
    switch(&mut f, SWAP, true);
    *f.meter.slow.lock().unwrap() = false;
    f.settle();
    *f.meter.fails.lock().unwrap() = None;
    switch(&mut f, SWAP, false);
    assert_eq!(f.has(FILM), [true, false, true]);
    assert_eq!((jobs(&quote(&mut f.s, &[FILM]), FILM), f.run(&[FILM], None)), (1, 1), "the refused one alone");
    assert_eq!((f.has(FILM), stale(&f, FILM), f.meter.billed()), (vec![true; 3], false, 4));
}

/// A job whose answer got lost is found again by its request, whatever was switched and bought meanwhile.
#[test]
fn a_lost_job_is_found_again_after_the_card_was_bypassed_and_is_back() {
    for how in [Lost::Accepted, Lost::Reply] {
        let mut f = told_film();
        f.meter.lose("film 1", how);
        assert_eq!((f.run(&[FILM], None), results(&f, FILM).len()), (1, 0), "{how:?}: billed, and nothing came back");
        *f.meter.lost.lock().unwrap() = None;
        switch(&mut f, SWAP, true);
        assert_eq!((f.run(&[FILM], None), results(&f, FILM).len()), (1, 1), "{how:?}: another film");
        switch(&mut f, SWAP, false);
        assert_eq!((f.run(&[FILM], None), results(&f, FILM).len()), (0, 2), "{how:?}: it is fetched");
        assert!(!stale(&f, FILM));
        assert_eq!(f.spent(), 2 * EACH, "{how:?}");
    }
}

/// A technique that stopped at the limit keeps what it paid for: the picture read. With the card before it
/// bypassed it reads another picture; what was kept for either is used when that is asked for again.
#[test]
fn what_a_technique_paid_for_is_kept_over_the_switch() {
    let mut f = limited(BY_USAGE, true);
    show(&mut f, FOX, g(1));
    let into = canvas(&f.s).nodes()[&TOLD].inputs[0].name.clone();
    unplug(&mut f, TOLD, &into);
    make_smaller(&mut f, TOLD, &into);
    assert_eq!(f.run(&[TOLD], Some(EACH)), 1, "the small picture is read, and the limit reached");
    switch(&mut f, SMALL, true);
    assert_eq!(f.host.held_results().len(), 1);
    assert_eq!(f.run(&[TOLD], Some(EACH)), 1, "the large one is another picture");
    let held = f.host.held_results();
    assert!(held.len() == 2 && held.iter().all(|view| view.paid && view.reuse && view.node == TOLD), "{held:?}");
    switch(&mut f, SMALL, false);
    assert_eq!(f.run(&[TOLD], Some(2 * EACH)), 1, "the film alone");
    switch(&mut f, SMALL, true);
    assert_eq!(f.run(&[TOLD], Some(2 * EACH)), 1, "and here");
    assert_eq!((f.meter.of("reader 0"), f.meter.of("reader 1"), f.meter.of("film 0"), f.meter.of("film 1")), (1, 1, 1, 1));
    assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
    switch(&mut f, SMALL, false);
    assert!(!stale(&f, TOLD));
}
