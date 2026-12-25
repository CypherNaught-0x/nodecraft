use crate::Session;
use crate::live_actions::{apply, compute, pending};
use nodecraft_graph::{Incomplete, ItemKey, Missing, MissingItem};
use nodecraft_nodes::bypass::{BYPASS_CONFIG, SHOWN_CONFIG};
use nodecraft_types::{AssetRef, Blake3, CanvasId, GenerationId, ItemId, MediaMeta, NodeId, Number, Value};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

const CANVAS: CanvasId = CanvasId::from_bytes([1; 16]);
const SOURCE: NodeId = NodeId::from_bytes([10; 16]);
const SOFT: NodeId = NodeId::from_bytes([11; 16]);
const SOFTER: NodeId = NodeId::from_bytes([12; 16]);
const LAST: NodeId = NodeId::from_bytes([13; 16]);

fn png() -> Vec<u8> {
    let pixels: Vec<u8> = (0..16 * 12).flat_map(|i| [(i % 251) as u8, 80, 160, 255]).collect();
    nodecraft_media::encode_png(16, 12, &pixels, &nodecraft_media::Limits::default()).unwrap()
}

/// An image → three blurs, one after the other.
fn session() -> Session {
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([2; 16]), "P").unwrap();
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(CANVAS, "C") }.apply(&mut project).unwrap();
    let mut s = Session::new(project).unwrap();
    let hash = s.import_asset(&png()).unwrap();
    let asset = AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() };
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": SOURCE, "kind": "source.image", "pos": {"x": 0, "y": 0}})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": SOURCE, "name": "asset", "value": Value::Media(asset)})).unwrap();
    let mut from = SOURCE;
    for (n, id) in [SOFT, SOFTER, LAST].into_iter().enumerate() {
        s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id, "kind": "image.blur", "pos": {"x": 400, "y": 300 * n}})).unwrap();
        let edge = nodecraft_types::EdgeId::from_bytes([20 + n as u8; 16]);
        let wire = json!({"id": edge, "from": {"node": from, "port": "out"}, "to": {"node": id, "port": "image"}, "order": 0});
        s.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": wire})).unwrap();
        from = id;
    }
    s
}

/// Live rounds until nothing is pending: how many rounds ran.
fn settle(s: &mut Session) -> usize {
    let mut rounds = 0;
    while let Some(job) = pending(s, CANVAS, &BTreeMap::new()).unwrap() {
        let outcome = compute(job).unwrap();
        assert!(apply(s, outcome).unwrap(), "the round recorded");
        rounds += 1;
        assert!(rounds < 10);
    }
    rounds
}

fn node(s: &Session, id: NodeId) -> nodecraft_graph::Node {
    s.document().canvases().get(&CANVAS).unwrap().nodes().get(&id).unwrap().clone()
}
fn shown(s: &Session, id: NodeId) -> GenerationId {
    node(s, id).active.unwrap()
}
fn set(s: &mut Session, nodes: &[NodeId], bypassed: bool) -> Json {
    s.dispatch("node.bypass_set", &json!({"canvas": CANVAS, "nodes": nodes, "bypassed": bypassed})).unwrap()
}
fn stale(s: &Session) -> Vec<NodeId> {
    nodecraft_exec::staleness::stale(s.document().canvases().get(&CANVAS).unwrap(), s.kinds()).unwrap().into_iter().collect()
}

#[test]
fn switching_back_finds_the_earlier_results_in_one_undo_step() {
    let mut s = session();
    assert!(settle(&mut s) > 0);
    let with = [shown(&s, SOFTER), shown(&s, LAST)];
    // Never made without it: what follows is out of date, and a free card makes itself anew.
    assert_eq!(set(&mut s, &[SOFT], true), json!({"changed": [SOFT], "reselected": []}));
    assert_eq!(stale(&s), [SOFTER, LAST], "the bypassed card itself isn't out of date");
    assert!(settle(&mut s) > 0);
    assert_eq!(node(&s, SOFT).history.len(), 1, "a bypassed card is never made again");
    let without = [shown(&s, SOFTER), shown(&s, LAST)];
    assert!(with.iter().zip(&without).all(|(a, b)| a != b));
    // Back and forth: each side shows what it made, and nothing is made again.
    for (bypassed, wanted) in [(false, with), (true, without), (false, with)] {
        let revision = s.revision();
        assert_eq!(set(&mut s, &[SOFT], bypassed), json!({"changed": [SOFT], "reselected": [SOFTER, LAST]}));
        assert_eq!([shown(&s, SOFTER), shown(&s, LAST)], wanted);
        assert!(stale(&s).is_empty());
        assert_eq!(settle(&mut s), 0);
        assert_ne!(s.revision(), revision);
    }
    // One undo takes the switch back with the results it brought.
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(node(&s, SOFT).bypass_switch());
    assert_eq!([shown(&s, SOFTER), shown(&s, LAST)], without);
    s.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!([shown(&s, SOFTER), shown(&s, LAST)], with);
    // Off leaves nothing behind in the project.
    assert!(!node(&s, SOFT).config.contains_key(BYPASS_CONFIG));
}

#[test]
fn a_bypassed_card_follows_its_settings_again_only_when_it_is_back() {
    let mut s = session();
    settle(&mut s);
    set(&mut s, &[SOFT], true);
    settle(&mut s);
    let sigma = json!({"canvas": CANVAS, "id": SOFT, "name": "sigma", "value": Value::Number(Number::new(7.0).unwrap())});
    s.dispatch("node.param_set", &sigma).unwrap();
    assert!(stale(&s).is_empty(), "its settings change nothing while it is bypassed");
    assert_eq!(settle(&mut s), 0);
    // What follows shows what it made from the result that is on the card again, until that is made anew.
    assert_eq!(set(&mut s, &[SOFT], false)["reselected"], json!([SOFTER, LAST]));
    assert_eq!(stale(&s), [SOFT, SOFTER, LAST]);
    assert!(settle(&mut s) > 0);
    assert_eq!(node(&s, SOFT).history.len(), 2);
}

#[test]
fn several_cards_switch_together_and_the_same_again_changes_nothing() {
    let mut s = session();
    settle(&mut s);
    assert_eq!(set(&mut s, &[SOFT, SOFTER, SOFT], true)["changed"], json!([SOFT, SOFTER]));
    let revision = s.revision();
    assert_eq!(set(&mut s, &[SOFTER, SOFT], true), json!({"changed": [], "reselected": []}));
    assert_eq!(s.revision(), revision, "no undo step for nothing");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(!node(&s, SOFT).bypass_switch() && !node(&s, SOFTER).bypass_switch());
}

#[test]
fn cards_with_nothing_to_leave_out_refuse_the_switch() {
    let mut s = session();
    let refused = |s: &mut Session, params: Json| {
        assert!(s.enabled("node.bypass_set", &params).is_err(), "{params}");
        s.dispatch("node.bypass_set", &params).unwrap_err().message
    };
    let mut n = 40u8;
    for kind in ["source.text", "source.image", "structure.batch", "structure.router"] {
        n += 1;
        let id = NodeId::from_bytes([n; 16]);
        if s.kinds().get(kind).is_err() {
            continue;
        }
        s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id, "kind": kind, "pos": {"x": 0, "y": 900}})).unwrap();
        let said = refused(&mut s, json!({"canvas": CANVAS, "nodes": [SOFT, id], "bypassed": true}));
        assert!(said.contains("nothing to run"), "{kind}: {said}");
        assert!(!node(&s, SOFT).bypass_switch(), "all or none");
    }
    for bad in [
        json!({"canvas": CANVAS, "nodes": [], "bypassed": true}),
        json!({"canvas": CANVAS, "nodes": [NodeId::from_bytes([99; 16])], "bypassed": true}),
        json!({"canvas": CanvasId::from_bytes([9; 16]), "nodes": [SOFT], "bypassed": true}),
        json!({"canvas": CANVAS, "nodes": [SOFT]}),
        json!({"canvas": CANVAS, "nodes": [SOFT], "bypassed": "yes"}),
    ] {
        refused(&mut s, bad);
    }
}

/// Another take of `id`, which is up to date, as running it again makes: from the same inputs, but a
/// picture of its own.
fn another(s: &mut Session, id: NodeId, seed: u8) -> GenerationId {
    let hash = made_from(s, id);
    arrives(s, id, seed, hash)
}
/// What `id` reads now.
fn made_from(s: &Session, id: NodeId) -> Blake3 {
    nodecraft_exec::staleness::input_hash(s.document().canvases().get(&CANVAS).unwrap(), s.kinds(), id).unwrap()
}
/// A result of `id` made from what `hash` stands for, as a run that started then records it.
fn arrives(s: &mut Session, id: NodeId, seed: u8, hash: Blake3) -> GenerationId {
    arrives_lacking(s, id, seed, hash, 0)
}
/// The same of a batch of three, of which this many failed.
fn arrives_lacking(s: &mut Session, id: NodeId, seed: u8, hash: Blake3, failed: u32) -> GenerationId {
    let pixels = [seed, 1, 2, 255].repeat(16 * 12);
    let png = nodecraft_media::encode_png(16, 12, &pixels, &nodecraft_media::Limits::default()).unwrap();
    let asset = AssetRef { hash: s.import_asset(&png).unwrap(), mime: "image/png".parse().unwrap(), meta: MediaMeta::default() };
    let mut made = nodecraft_graph::Generation::new(GenerationId::from_bytes([seed; 16]), vec![Value::Media(asset.clone())]);
    made.input_hash = Some(hash);
    if failed > 0 {
        let item = |n: u32| if n < failed { Value::List(vec![]) } else { Value::Media(asset.clone()) };
        made.outputs = vec![Value::List((0..3).map(item).collect())];
        made.items = (1..=3).map(|n| vec![ItemKey { batch: SOURCE, item: ItemId::from_bytes([n; 16]) }]).collect();
        made.incomplete = Some(Incomplete { missing: (0..failed).map(|item| MissingItem::new(item, Missing::Cancelled)).collect() });
    }
    let made_id = made.id;
    let changes = nodecraft_exec::run::record_changes(CANVAS, &node(s, id), made).unwrap();
    s.apply_remote(nodecraft_graph::Changeset::new(changes)).unwrap();
    made_id
}
fn show(s: &mut Session, id: NodeId, generation: GenerationId) {
    s.dispatch("history.select", &json!({"canvas": CANVAS, "id": id, "generation": generation})).unwrap();
}

/// Two takes of one card, the older one chosen and gone on from: that one comes back, not the newer.
#[test]
fn switching_back_shows_the_result_that_was_shown_not_the_newest() {
    let mut s = session();
    settle(&mut s);
    let (b1, c1) = (shown(&s, SOFTER), shown(&s, LAST));
    let b2 = another(&mut s, SOFTER, 101);
    assert_eq!(shown(&s, SOFTER), b2);
    show(&mut s, SOFTER, b1);
    assert!(stale(&s).is_empty());
    let before = [SOFT, SOFTER, LAST].map(|id| made_from(&s, id));

    set(&mut s, &[SOFT], true);
    assert!(settle(&mut s) > 0);
    let without = [shown(&s, SOFTER), shown(&s, LAST)];
    assert_eq!(set(&mut s, &[SOFT], false), json!({"changed": [SOFT], "reselected": [SOFTER, LAST]}));
    assert_eq!([shown(&s, SOFTER), shown(&s, LAST)], [b1, c1]);
    assert!(stale(&s).is_empty(), "and nothing has to be made again");
    assert_eq!([SOFT, SOFTER, LAST].map(|id| made_from(&s, id)), before);
    // Nothing of it is left in the project once no card is bypassed.
    assert!(!node(&s, SOFT).config.contains_key(SHOWN_CONFIG));

    // The same the other way round, and for the last card, which nothing follows.
    let c2 = another(&mut s, LAST, 102);
    show(&mut s, LAST, c1);
    set(&mut s, &[SOFT], true);
    assert_eq!([shown(&s, SOFTER), shown(&s, LAST)], without);
    set(&mut s, &[SOFT], false);
    assert_eq!([shown(&s, SOFTER), shown(&s, LAST)], [b1, c1]);
    // The newer one when that is what is shown.
    show(&mut s, LAST, c2);
    set(&mut s, &[SOFT], true);
    set(&mut s, &[SOFT], false);
    assert_eq!([shown(&s, SOFTER), shown(&s, LAST)], [b1, c2]);
}

/// Bypassed again after everything was off, nothing says what was shown while it last was: of several
/// takes the one the next card was made from, so nothing has to be paid for again.
#[test]
fn of_several_takes_the_one_that_was_gone_on_from_comes_back() {
    let mut s = session();
    settle(&mut s);
    set(&mut s, &[SOFT], true);
    settle(&mut s);
    let without = [shown(&s, SOFTER), shown(&s, LAST)];
    another(&mut s, SOFTER, 101);
    show(&mut s, SOFTER, without[0]);
    set(&mut s, &[SOFT], false);
    set(&mut s, &[SOFT], true);
    assert_eq!([shown(&s, SOFTER), shown(&s, LAST)], without);
    assert!(stale(&s).is_empty());
}

/// A card whose shown result was out of date before is that again, as it was.
#[test]
fn an_out_of_date_result_that_was_shown_comes_back_too() {
    let mut s = session();
    settle(&mut s);
    let old = shown(&s, LAST);
    let sigma = json!({"canvas": CANVAS, "id": LAST, "name": "sigma", "value": Value::Number(Number::new(7.0).unwrap())});
    s.dispatch("node.param_set", &sigma).unwrap();
    assert_eq!(stale(&s), [LAST]);
    set(&mut s, &[SOFT], true);
    settle(&mut s);
    assert_ne!(shown(&s, LAST), old);
    set(&mut s, &[SOFT], false);
    assert_eq!(shown(&s, LAST), old);
    assert_eq!(stale(&s), [LAST]);
}

/// LAST with a result that is out of date and one bypassed card before it, and what its next run, which was
/// started before that, is made from.
fn running() -> (Session, GenerationId, Blake3) {
    let mut s = session();
    settle(&mut s);
    let old = shown(&s, LAST);
    let sigma = json!({"canvas": CANVAS, "id": LAST, "name": "sigma", "value": Value::Number(Number::new(7.0).unwrap())});
    s.dispatch("node.param_set", &sigma).unwrap();
    let hash = made_from(&s, LAST);
    set(&mut s, &[SOFT], true);
    (s, old, hash)
}

/// What a run gives that was started before the switch stays, and the old result doesn't come back for it.
#[test]
fn a_result_that_came_meanwhile_is_shown_instead_of_the_old_one() {
    // With or without a result made while the card was bypassed.
    for made_without in [true, false] {
        let (mut s, old, hash) = running();
        let came = arrives(&mut s, LAST, 101, hash);
        if made_without {
            settle(&mut s);
            assert_ne!(shown(&s, LAST), came);
        }
        set(&mut s, &[SOFT], false);
        assert_eq!(shown(&s, LAST), came);
        assert!(stale(&s).is_empty(), "nothing has to be made again");
        // The old one is there for whoever wants it, over the next switch too.
        show(&mut s, LAST, old);
        set(&mut s, &[SOFT], true);
        set(&mut s, &[SOFT], false);
        assert_eq!(shown(&s, LAST), old);
    }
}

/// Of two that came the newer one is shown, unless the other was chosen.
#[test]
fn of_two_results_that_came_the_newer_or_the_chosen_one_is_shown() {
    for choose_first in [false, true] {
        let (mut s, _, hash) = running();
        let [first, second] = [101, 102].map(|seed| arrives(&mut s, LAST, seed, hash));
        if choose_first {
            show(&mut s, LAST, first);
        } else {
            // Made without the card since.
            settle(&mut s);
        }
        set(&mut s, &[SOFT], false);
        assert_eq!(shown(&s, LAST), if choose_first { first } else { second });
        assert!(stale(&s).is_empty());
    }
}

/// Of several that came the one that lacks less is shown, in whatever order they came and whether they came
/// before the canvas was run without the card or after it. Of those that lack as much it is the newest.
#[test]
fn of_several_results_that_came_the_one_that_lacks_less_is_shown() {
    for (lacking, best) in [([0, 1, 2], 0), ([1, 0, 2], 1), ([2, 1, 2], 1), ([0, 0, 1], 1), ([2, 2, 2], 2)] {
        for run_first in [true, false] {
            let (mut s, _, hash) = running();
            if run_first {
                settle(&mut s);
            }
            let mut seed = 100;
            let came = lacking.map(|failed| {
                seed += 1;
                arrives_lacking(&mut s, LAST, seed, hash, failed)
            });
            if !run_first {
                settle(&mut s);
            }
            set(&mut s, &[SOFT], false);
            assert_eq!(came.iter().position(|id| *id == shown(&s, LAST)), Some(best), "{lacking:?} {run_first}");
        }
    }
}

/// A free card's live result is on its way when the card before it is bypassed: that is no result of the
/// canvas as it is now, and each side ends with its own.
#[test]
fn a_live_result_on_its_way_belongs_to_neither_side() {
    let mut s = session();
    settle(&mut s);
    let sigma = json!({"canvas": CANVAS, "id": LAST, "name": "sigma", "value": Value::Number(Number::new(7.0).unwrap())});
    s.dispatch("node.param_set", &sigma).unwrap();
    let job = pending(&s, CANVAS, &BTreeMap::new()).unwrap().unwrap();
    set(&mut s, &[SOFT], true);
    apply(&mut s, compute(job).unwrap()).unwrap();
    settle(&mut s);
    assert!(stale(&s).is_empty());
    let without = shown(&s, LAST);
    set(&mut s, &[SOFT], false);
    settle(&mut s);
    assert!(stale(&s).is_empty());
    assert_ne!(shown(&s, LAST), without);
    let made = node(&s, LAST).history.len();
    set(&mut s, &[SOFT], true);
    assert_eq!((shown(&s, LAST), settle(&mut s)), (without, 0));
    assert_eq!(node(&s, LAST).history.len(), made);
}

/// The newest result of then is gone: nothing says what came after it, so what was shown comes back.
#[test]
fn a_removed_result_leaves_what_was_shown() {
    let mut s = session();
    settle(&mut s);
    let c1 = shown(&s, LAST);
    let c2 = another(&mut s, LAST, 101);
    show(&mut s, LAST, c1);
    set(&mut s, &[SOFT], true);
    settle(&mut s);
    let gone = nodecraft_graph::Change::RemoveGeneration { canvas: CANVAS, id: LAST, generation: c2 };
    s.apply_remote(nodecraft_graph::Changeset::new(vec![gone])).unwrap();
    set(&mut s, &[SOFT], false);
    assert_eq!(shown(&s, LAST), c1);
}

/// The project saved and opened again.
fn reopened(s: &Session) -> Session {
    let saved = nodecraft_format::Snapshot { project: s.document().clone(), assets: s.assets().clone(), epoch: 0 };
    let opened = nodecraft_format::decode(&nodecraft_format::encode(&saved).unwrap()).unwrap();
    let mut s = Session::new(opened.project).unwrap();
    for hash in opened.assets.hashes() {
        s.import_asset(opened.assets.get(hash).unwrap()).unwrap();
    }
    s
}

/// Which take was shown is in the project file, so a switch after opening it again goes back to the same one,
/// also over a result that was removed meanwhile and with a second card bypassed.
#[test]
fn a_project_opened_again_goes_back_to_what_was_shown() {
    let mut s = session();
    settle(&mut s);
    let (b1, c1) = (shown(&s, SOFTER), shown(&s, LAST));
    another(&mut s, SOFTER, 101);
    let c2 = another(&mut s, LAST, 102);
    show(&mut s, SOFTER, b1);
    show(&mut s, LAST, c1);
    set(&mut s, &[SOFT], true);
    settle(&mut s);
    set(&mut s, &[SOFTER], true);
    settle(&mut s);
    let gone = nodecraft_graph::Change::RemoveGeneration { canvas: CANVAS, id: LAST, generation: c2 };
    s.apply_remote(nodecraft_graph::Changeset::new(vec![gone])).unwrap();
    let mut s = reopened(&s);
    set(&mut s, &[SOFTER], false);
    let mut s = reopened(&s);
    set(&mut s, &[SOFT], false);
    assert_eq!([shown(&s, SOFTER), shown(&s, LAST)], [b1, c1]);
    assert!(stale(&s).is_empty());
}

/// A part of a card's first batch is only in its history: nothing was shown before. It is found again whatever
/// ran meanwhile, in the open project and in one that was saved; of two the one that lacks less, and a whole
/// result before either.
#[test]
fn the_part_that_lacks_least_is_found_again_in_the_history() {
    for reopen in [false, true] {
        let mut s = session();
        settle(&mut s);
        let hash = made_from(&s, LAST);
        let none = nodecraft_graph::Change::SetActiveGeneration { canvas: CANVAS, id: LAST, generation: None };
        let gone = nodecraft_graph::Change::RemoveGeneration { canvas: CANVAS, id: LAST, generation: shown(&s, LAST) };
        s.apply_remote(nodecraft_graph::Changeset::new(vec![none, gone])).unwrap();
        set(&mut s, &[SOFT], true);
        let two = arrives_lacking(&mut s, LAST, 101, hash, 2);
        let one = arrives_lacking(&mut s, LAST, 102, hash, 1);
        arrives_lacking(&mut s, LAST, 103, hash, 2);
        settle(&mut s);
        let without = shown(&s, LAST);
        assert!(![one, two].contains(&without));
        if reopen {
            s = reopened(&s);
        }
        assert_eq!(set(&mut s, &[SOFT], false)["reselected"], json!([SOFTER, LAST]));
        assert_eq!(shown(&s, LAST), one);
        // Completed meanwhile, or bought whole.
        set(&mut s, &[SOFT], true);
        assert_eq!(shown(&s, LAST), without);
        let whole = arrives(&mut s, LAST, 104, hash);
        show(&mut s, LAST, without);
        set(&mut s, &[SOFT], false);
        assert_eq!((shown(&s, LAST), stale(&s)), (whole, vec![]));
    }
}

/// Two bypassed cards switched off one after the other: what is remembered stays until the last one.
#[test]
fn what_was_shown_is_remembered_until_the_last_card_is_back() {
    let mut s = session();
    settle(&mut s);
    let c1 = shown(&s, LAST);
    another(&mut s, LAST, 101);
    show(&mut s, LAST, c1);
    set(&mut s, &[SOFT], true);
    settle(&mut s);
    set(&mut s, &[SOFTER], true);
    settle(&mut s);
    let keepers = |s: &Session| [SOFT, SOFTER, LAST].into_iter().filter(|id| node(s, *id).config.contains_key(SHOWN_CONFIG)).collect::<Vec<_>>();
    assert_eq!(keepers(&s), [SOFT], "in one place");
    // The card that remembers goes back first, and hands it on.
    set(&mut s, &[SOFT], false);
    assert_eq!(keepers(&s), [SOFTER]);
    settle(&mut s);
    set(&mut s, &[SOFTER], false);
    assert_eq!(shown(&s, LAST), c1);
    assert_eq!(keepers(&s), []);
    assert!(stale(&s).is_empty());
}

/// What a project says a card remembers may be anything: it is never taken for a result that isn't there.
#[test]
fn a_damaged_memory_is_ignored() {
    let mut s = session();
    settle(&mut s);
    set(&mut s, &[SOFT], true);
    settle(&mut s);
    let nowhere = GenerationId::from_bytes([77; 16]);
    let gone = format!("{LAST} {} {nowhere} {nowhere}", Blake3::from_bytes([1; 32]));
    let short = format!("{LAST} {} {}", made_from(&s, LAST), node(&s, LAST).history[0].id);
    let words = ["", "a b c d", &gone, &short].map(|line| Value::Text(line.into()));
    for value in [Value::Text("x".into()), Value::List([vec![Value::Bool(true)], words.into()].concat())] {
        let mut soft = node(&s, SOFT);
        soft.config.insert(SHOWN_CONFIG.into(), value);
        s.apply_remote(nodecraft_graph::Changeset::new(vec![nodecraft_graph::Change::SetNode { canvas: CANVAS, node: soft }])).unwrap();
        set(&mut s, &[SOFT], false);
        assert!(!node(&s, SOFT).config.contains_key(SHOWN_CONFIG));
        assert!(stale(&s).is_empty());
        set(&mut s, &[SOFT], true);
    }
}

mod techniques {
    //! A bypass on a Technique's card, and one inside a version (#1258).
    use super::*;

    fn id(n: u8) -> NodeId {
        NodeId::from_bytes([n; 16])
    }
    fn version(n: u8) -> CanvasId {
        CanvasId::from_bytes([n; 16])
    }
    fn text(value: &str) -> Value {
        Value::Text(value.into())
    }

    /// A text 40 → "a" becomes "b" 41 → "b" becomes "c" 42.
    fn words() -> Session {
        let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([2; 16]), "P").unwrap();
        nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(CANVAS, "C") }.apply(&mut project).unwrap();
        let mut s = Session::new(project).unwrap();
        create(&mut s, 40, "source.text", &[("text", "a")]);
        create(&mut s, 41, "text.replace", &[("find", "a"), ("replacement", "b")]);
        create(&mut s, 42, "text.replace", &[("find", "b"), ("replacement", "c")]);
        wire(&mut s, 50, 40, (41, "text"));
        wire(&mut s, 51, 41, (42, "text"));
        s
    }
    fn create(s: &mut Session, n: u8, kind: &str, params: &[(&str, &str)]) {
        s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id(n), "kind": kind, "pos": {"x": f32::from(n) * 400.0, "y": 0}})).unwrap();
        for (name, value) in params {
            s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": id(n), "name": name, "value": text(value)})).unwrap();
        }
    }
    fn wire(s: &mut Session, n: u8, from: u8, to: (u8, &str)) {
        let edge = nodecraft_types::EdgeId::from_bytes([n; 16]);
        let wire = json!({"id": edge, "from": {"node": id(from), "port": "out"}, "to": {"node": id(to.0), "port": to.1}, "order": 0});
        s.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": wire})).unwrap();
    }
    fn publish(s: &mut Session, published: u8, output: u8) -> Result<Json, nodecraft_types::Error> {
        s.dispatch(
            "technique.publish",
            &json!({"canvas": CANVAS, "published": version(published), "seed": id(published.wrapping_add(1)), "technique": nodecraft_types::TechniqueId::from_bytes([47; 16]),
                "name": "Swap", "inputs": [{"node": id(40), "name": "Words"}], "outputs": [{"node": id(output), "name": "Swapped"}]}),
        )
    }
    fn output(s: &Session, n: u8) -> Option<Value> {
        let node = node(s, id(n));
        node.history.iter().find(|g| Some(g.id) == node.active)?.outputs.first().cloned()
    }

    #[test]
    fn a_bypass_inside_a_technique_is_part_of_its_version() {
        let mut s = words();
        set(&mut s, &[id(42)], true);
        let said = publish(&mut s, 60, 42).unwrap_err().message;
        assert!(said.contains("is bypassed, so it makes nothing"), "{said}");
        set(&mut s, &[id(42)], false);
        set(&mut s, &[id(41)], true);
        publish(&mut s, 60, 42).unwrap();
        // The canvas goes on without it; the version keeps what was published.
        set(&mut s, &[id(41)], false);
        s.dispatch("technique.place", &json!({"canvas": CANVAS, "version": version(60), "id": id(70), "pos": {"x": 0, "y": 900}})).unwrap();
        create(&mut s, 43, "source.text", &[("text", "a b")]);
        wire(&mut s, 71, 43, (70, "words"));
        settle(&mut s);
        assert_eq!(output(&s, 70), Some(text("a c")), "the first replacement is left out");
        assert_eq!(output(&s, 42), Some(text("c")));
        // Taken apart, the card comes out bypassed as it was in there.
        let apart = s.dispatch("technique.detach", &json!({"canvas": CANVAS, "node": id(70), "seed": id(80)}));
        if apart.is_ok() {
            let canvas = s.document().canvases().get(&CANVAS).unwrap();
            assert_eq!(canvas.nodes().values().filter(|node| node.bypass_switch()).count(), 1);
        } else {
            panic!("{apart:?}");
        }
    }

    #[test]
    fn a_bypassed_technique_passes_its_input_on_keeps_that_through_an_upgrade_and_is_not_taken_apart() {
        let mut s = words();
        publish(&mut s, 60, 42).unwrap();
        s.dispatch("technique.place", &json!({"canvas": CANVAS, "version": version(60), "id": id(70), "pos": {"x": 0, "y": 900}})).unwrap();
        create(&mut s, 43, "source.text", &[("text", "a dog")]);
        create(&mut s, 44, "text.replace", &[("find", "dog"), ("replacement", "cow")]);
        wire(&mut s, 71, 43, (70, "words"));
        let out = node(&s, id(70)).outputs[0].name.clone();
        let edge = json!({"id": nodecraft_types::EdgeId::from_bytes([72; 16]), "from": {"node": id(70), "port": out}, "to": {"node": id(44), "port": "text"}, "order": 0});
        s.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": edge})).unwrap();
        settle(&mut s);
        assert_eq!(output(&s, 44), Some(text("c cow")));
        set(&mut s, &[id(70)], true);
        settle(&mut s);
        assert_eq!(output(&s, 44), Some(text("a cow")));
        let form = s.dispatch("app.form", &json!({"canvas": CANVAS, "id": id(70)})).unwrap();
        assert_eq!((form["ready"].clone(), form["blocked"].as_str().unwrap().contains("bypassed")), (json!(false), true), "its form says why it can't run");
        let refused = s.dispatch("technique.detach", &json!({"canvas": CANVAS, "node": id(70), "seed": id(80)})).unwrap_err();
        assert!(refused.message.contains("bypassed"), "{}", refused.message);
        publish(&mut s, 62, 41).unwrap();
        s.dispatch("technique.upgrade", &json!({"canvas": CANVAS, "node": id(70), "version": version(62)})).unwrap();
        assert!(node(&s, id(70)).bypass_switch(), "another version is no reason to run it");
    }
}
