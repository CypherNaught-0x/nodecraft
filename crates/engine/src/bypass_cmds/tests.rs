use crate::Session;
use crate::live_actions::{apply, compute, pending};
use nodecraft_nodes::bypass::BYPASS_CONFIG;
use nodecraft_types::{AssetRef, CanvasId, GenerationId, MediaMeta, NodeId, Number, Value};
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
