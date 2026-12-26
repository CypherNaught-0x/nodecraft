use super::*;
use nodecraft_types::{AssetRef, MediaMeta, Value};
use serde_json::json;
use std::collections::BTreeMap;

mod settling;

const CANVAS: CanvasId = CanvasId::from_bytes([1; 16]);
const SOURCE: NodeId = NodeId::from_bytes([10; 16]);
const BLUR: NodeId = NodeId::from_bytes([11; 16]);

fn png(width: u32, height: u32) -> Vec<u8> {
    let pixels: Vec<u8> = (0..width * height).flat_map(|i| [(i % 251) as u8, 80, 160, 255]).collect();
    nodecraft_media::encode_png(width, height, &pixels, &nodecraft_media::Limits::default()).unwrap()
}

fn session() -> Session {
    session_sized(16, 12)
}

fn session_sized(width: u32, height: u32) -> Session {
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([2; 16]), "P").unwrap();
    nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(CANVAS, "C") }.apply(&mut project).unwrap();
    let mut s = Session::new(project).unwrap();
    let hash = s.import_asset(&png(width, height)).unwrap();
    let asset = AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() };
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": SOURCE, "kind": "source.image", "pos": {"x": 0, "y": 0}})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": SOURCE, "name": "asset", "value": Value::Media(asset)})).unwrap();
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": BLUR, "kind": "image.blur", "pos": {"x": 400, "y": 0}})).unwrap();
    s
}

fn connect(s: &mut Session) {
    let edge = nodecraft_types::EdgeId::from_bytes([12; 16]);
    s.dispatch(
        "edge.connect",
        &json!({"canvas": CANVAS, "edge": {"id": edge, "from": {"node": SOURCE, "port": "out"}, "to": {"node": BLUR, "port": "image"}, "order": 0}}),
    )
    .unwrap();
}

/// Plans, runs and records whatever is pending; whether something was recorded.
fn settle(s: &mut Session) -> bool {
    let Some(job) = pending(s, CANVAS, &BTreeMap::new()).unwrap() else { return false };
    let outcome = compute(job).unwrap();
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    apply(s, outcome).unwrap()
}

fn result(s: &Session) -> Option<nodecraft_types::Blake3> {
    let node = s.document().canvases().get(&CANVAS)?.nodes().get(&BLUR)?;
    let active = node.active?;
    match node.history.iter().find(|g| g.id == active)?.outputs.first()? {
        Value::Media(asset) => Some(asset.hash),
        _ => None,
    }
}

fn sigma(s: &Session) -> Value {
    s.document().canvases().get(&CANVAS).unwrap().nodes().get(&BLUR).unwrap().params.get("sigma").cloned().unwrap_or(Value::Bool(false))
}

#[test]
fn an_unconnected_action_waits_and_a_connected_one_settles_into_the_edit() {
    let mut s = session();
    assert!(!settle(&mut s), "nothing connected: nothing to run");
    connect(&mut s);
    assert!(settle(&mut s));
    let first = result(&s).expect("the blur has a result");
    assert!(s.assets().get(&first).is_some(), "its image is in the project");
    assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_none(), "settled: nothing stale");
    // One undo removes the connection and its result together.
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(result(&s).is_none());
    assert!(s.document().canvases().get(&CANVAS).unwrap().edges().is_empty());
    s.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(result(&s), Some(first));
}

#[test]
fn a_parameter_change_recomputes_and_undo_restores_value_and_result_together() {
    let mut s = session();
    connect(&mut s);
    settle(&mut s);
    let first = result(&s).unwrap();
    let before = sigma(&s);
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": BLUR, "name": "sigma", "value": Value::Number(nodecraft_types::Number::new(6.0).unwrap())}))
        .unwrap();
    assert!(settle(&mut s));
    let second = result(&s).unwrap();
    assert_ne!(first, second);
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!((sigma(&s), result(&s)), (before, Some(first)), "old value, old result");
    assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_none(), "and nothing to recompute");
    // Results wait while there is something to redo; redo brings the newer result back.
    s.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(result(&s), Some(second));
}

#[test]
fn results_for_an_older_revision_are_dropped() {
    let mut s = session();
    connect(&mut s);
    let job = pending(&s, CANVAS, &BTreeMap::new()).unwrap().unwrap();
    let outcome = compute(job).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": BLUR, "name": "sigma", "value": Value::Number(nodecraft_types::Number::new(3.0).unwrap())}))
        .unwrap();
    let revision = s.revision();
    assert!(!apply(&mut s, outcome).unwrap());
    assert_eq!(s.revision(), revision, "nothing recorded");
    assert!(settle(&mut s), "the next round records the current state");
}

#[test]
fn a_text_chain_settles_in_one_round() {
    let mut s = session();
    let (text, split, join) = (NodeId::from_bytes([20; 16]), NodeId::from_bytes([21; 16]), NodeId::from_bytes([22; 16]));
    for (id, kind) in [(text, "source.text"), (split, "text.split"), (join, "text.concat")] {
        s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id, "kind": kind, "pos": {"x": 0, "y": 300}})).unwrap();
    }
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": text, "name": "text", "value": Value::Text("a,b,c".into())})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": join, "name": "separator", "value": Value::Text("+".into())})).unwrap();
    for (n, from, to, port) in [(30u8, text, split, "text"), (31, split, join, "texts")] {
        let edge = nodecraft_types::EdgeId::from_bytes([n; 16]);
        s.dispatch(
            "edge.connect",
            &json!({"canvas": CANVAS, "edge": {"id": edge, "from": {"node": from, "port": "out"}, "to": {"node": to, "port": port}, "order": 0}}),
        )
        .unwrap();
    }
    assert!(settle(&mut s));
    let joined = s.document().canvases().get(&CANVAS).unwrap().nodes().get(&join).unwrap();
    let active = joined.history.iter().find(|g| Some(g.id) == joined.active).unwrap();
    assert_eq!(active.outputs, vec![Value::Text("a+b+c".into())]);
}

/// Cards that meet busy storage in a live round neither lose the others' results nor each wait in
/// turn: the round takes what needs no file first and shares one short wait (#1256).
#[test]
fn a_round_that_meets_busy_storage_still_makes_the_rest() {
    let mut s = session();
    let dir = tempfile::tempdir().unwrap();
    s.attach_storage(Box::new(nodecraft_format::NativeStorage::new(dir.path().join("recovery")).unwrap())).unwrap();
    let hash = s.import_asset(&png(20, 10)).unwrap();
    assert!(s.assets().get(&hash).is_none(), "it is on disk");
    let asset = AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() };
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": SOURCE, "name": "asset", "value": Value::Media(asset)})).unwrap();
    let id = |n: u8| NodeId::from_bytes([n; 16]);
    let wire = |s: &mut Session, n: u8, kind: &str, from: NodeId, port: &str| {
        s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id(n), "kind": kind, "pos": {"x": 400, "y": 100 * i32::from(n)}})).unwrap();
        let edge = nodecraft_types::EdgeId::from_bytes([n; 16]);
        s.dispatch(
            "edge.connect",
            &json!({"canvas": CANVAS, "edge": {"id": edge, "from": {"node": from, "port": "out"}, "to": {"node": id(n), "port": port}, "order": 0}}),
        )
        .unwrap();
    };
    // Planned before the text card.
    let pictures = [1, 2, 3];
    for n in pictures {
        wire(&mut s, n, "image.resize", SOURCE, "image");
    }
    let (words, text) = (id(20), id(21));
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": words, "kind": "source.text", "pos": {"x": 0, "y": 900}})).unwrap();
    wire(&mut s, 21, "text.replace", words, "text");
    for (node, name, value) in [(words, "text", "a fox"), (text, "find", "fox"), (text, "replacement", "hen")] {
        s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": node, "name": name, "value": Value::Text(value.into())})).unwrap();
    }

    let hold = crate::export::busy::Hold::new(s.assets());
    let mut round = LiveRound::new(pending(&s, CANVAS, &BTreeMap::new()).unwrap().unwrap());
    let outcome = loop {
        if let Some(outcome) = round.step() {
            break outcome.unwrap();
        }
        let Stage::Running(stepping) = &round.state else { panic!("it goes on") };
        assert!(stepping.failed.is_empty() || stepping.finished.contains_key(&text), "the text card comes before the wait");
    };
    drop(hold);
    let made: Vec<_> = outcome.results.iter().map(|(node, made)| (*node, made.outputs.clone())).collect();
    assert_eq!(made, [(text, vec![Value::Text("a hen".into())])]);
    let failed: Vec<_> = outcome.failed.iter().map(|(node, reason, _)| (*node, crate::action_exec::is_storage_busy(reason))).collect();
    assert_eq!(failed, pictures.map(|n| (id(n), true)));
    assert!(apply(&mut s, outcome).unwrap());
    // The storage is free again: the next round makes the pictures.
    assert!(settle(&mut s));
    let canvas = s.document().canvases().get(&CANVAS).unwrap();
    assert!(pictures.iter().all(|n| canvas.nodes()[&id(*n)].active.is_some()));
}

#[test]
fn a_reopened_project_records_new_results_at_revisions_it_used_before() {
    // The first session settles a result at some revision.
    let mut s = session();
    connect(&mut s);
    settle(&mut s);
    let first = result(&s).unwrap();
    // A second session opens that document: its revisions count from zero again.
    let mut again = Session::new(s.document().clone()).unwrap();
    let source = match s.document().canvases().get(&CANVAS).unwrap().nodes().get(&SOURCE).unwrap().params.get("asset") {
        Some(Value::Media(asset)) => asset.hash,
        _ => panic!(),
    };
    for hash in [source, first] {
        again.import_asset(s.assets().get(&hash).unwrap()).unwrap();
    }
    // One edit that records nothing, so the next rounds' bases include the first session's.
    again.dispatch("node.move", &json!({"canvas": CANVAS, "id": SOURCE, "pos": {"x": 5, "y": 5}})).unwrap();
    for name in ["sigma"] {
        for v in [3.0, 4.0, 5.0] {
            again
                .dispatch(
                    "node.param_set",
                    &json!({"canvas": CANVAS, "id": BLUR, "name": name, "value": Value::Number(nodecraft_types::Number::new(v).unwrap())}),
                )
                .unwrap();
            assert!(settle(&mut again), "recorded at revision {}", again.revision());
        }
    }
}

#[test]
fn a_failed_node_waits_for_its_inputs_to_change() {
    let mut s = session();
    let split = NodeId::from_bytes([40; 16]);
    let text = NodeId::from_bytes([41; 16]);
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": text, "kind": "source.text", "pos": {"x": 0, "y": 600}})).unwrap();
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": split, "kind": "text.split", "pos": {"x": 300, "y": 600}})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": split, "name": "separator", "value": Value::Text(String::new())})).unwrap();
    let edge = nodecraft_types::EdgeId::from_bytes([42; 16]);
    s.dispatch(
        "edge.connect",
        &json!({"canvas": CANVAS, "edge": {"id": edge, "from": {"node": text, "port": "out"}, "to": {"node": split, "port": "text"}, "order": 0}}),
    )
    .unwrap();
    let outcome = compute(pending(&s, CANVAS, &BTreeMap::new()).unwrap().unwrap()).unwrap();
    let failed: BTreeMap<_, _> = outcome.failed.iter().filter_map(|(id, _, hash)| hash.map(|h| (*id, h))).collect();
    assert!(failed.contains_key(&split));
    // An unrelated edit: still skipped.
    s.dispatch("node.move", &json!({"canvas": CANVAS, "id": SOURCE, "pos": {"x": 50, "y": 50}})).unwrap();
    assert!(pending(&s, CANVAS, &failed).unwrap().is_none());
    // Its own setting changes: tried again.
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": split, "name": "separator", "value": Value::Text(",".into())})).unwrap();
    assert!(pending(&s, CANVAS, &failed).unwrap().is_some());
}

#[test]
fn a_result_joining_a_drag_keeps_it_one_step() {
    let mut s = session();
    connect(&mut s);
    settle(&mut s);
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": BLUR, "name": "sigma", "value": Value::Number(nodecraft_types::Number::new(9.0).unwrap())}))
        .unwrap();
    let pos = |s: &Session| s.document().canvases().get(&CANVAS).unwrap().nodes().get(&BLUR).unwrap().pos;
    let start = pos(&s);
    // A drag starts before the recompute lands; the result joins the drag's step.
    s.dispatch("node.move", &json!({"canvas": CANVAS, "id": BLUR, "pos": {"x": 500, "y": 10}, "gesture": "drag-1"})).unwrap();
    assert!(settle(&mut s));
    s.dispatch("node.move", &json!({"canvas": CANVAS, "id": BLUR, "pos": {"x": 600, "y": 20}, "gesture": "drag-1"})).unwrap();
    // One undo takes the whole drag back.
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(pos(&s), start);
    assert_eq!(sigma(&s), Value::Number(nodecraft_types::Number::new(9.0).unwrap()), "the parameter edit is the next step");
}

#[test]
fn an_action_that_cannot_run_does_not_hold_back_one_that_can() {
    let mut s = session();
    let other = NodeId::from_bytes([13; 16]);
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": other, "kind": "image.blur", "pos": {"x": 400, "y": 300}})).unwrap();
    let edge = nodecraft_types::EdgeId::from_bytes([14; 16]);
    s.dispatch(
        "edge.connect",
        &json!({"canvas": CANVAS, "edge": {"id": edge, "from": {"node": SOURCE, "port": "out"}, "to": {"node": other, "port": "image"}, "order": 0}}),
    )
    .unwrap();
    assert!(settle(&mut s), "the connected blur runs while the unconnected one waits");
    let nodes = s.document().canvases().get(&CANVAS).unwrap().nodes();
    assert!(nodes.get(&other).unwrap().active.is_some());
    assert!(nodes.get(&BLUR).unwrap().active.is_none());
}

#[test]
fn a_settled_canvas_stays_settled_through_layout_only() {
    let mut s = session();
    connect(&mut s);
    settle(&mut s);
    let settled = Settled::now(&s, CANVAS).expect("nothing to redo");
    assert!(settled.holds(&s, CANVAS));
    s.dispatch("node.move", &json!({"canvas": CANVAS, "id": BLUR, "pos": {"x": 900, "y": 40}})).unwrap();
    assert!(settled.holds(&s, CANVAS), "moving a node changes nothing a run reads");
    assert!(!settled.holds(&s, CanvasId::from_bytes([9; 16])), "another canvas");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(!settled.holds(&s, CANVAS), "results wait while there is something to redo");
    assert!(Settled::now(&s, CANVAS).is_none());
    s.dispatch("edit.redo", &json!({})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": BLUR, "name": "sigma", "value": Value::Number(nodecraft_types::Number::new(6.0).unwrap())}))
        .unwrap();
    assert!(!settled.holds(&s, CANVAS), "a parameter change needs a new look");
}

#[test]
fn holding_a_settled_canvas_only_reads_it() {
    // `holds` runs on the UI thread every frame after an edit, so it must not touch anything (#556).
    let mut s = session();
    connect(&mut s);
    settle(&mut s);
    let settled = Settled::now(&s, CANVAS).expect("nothing to redo");
    let document = s.document().clone();
    let (revision, can_undo, can_redo) = (s.revision(), s.can_undo(), s.can_redo());
    assert!(settled.holds(&s, CANVAS));
    assert!(settled.holds(&s, CANVAS), "asking twice gives the same answer");
    assert!(!settled.holds(&s, CanvasId::from_bytes([9; 16])), "another canvas");
    assert_eq!(s.document(), &document, "the document is exactly what it was");
    assert_eq!(s.revision(), revision, "no revision was spent asking");
    assert_eq!((s.can_undo(), s.can_redo()), (can_undo, can_redo), "nor the undo history changed");
    // An edit it does notice still leaves them alone: it reports, it doesn't act.
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": BLUR, "name": "sigma", "value": Value::Number(nodecraft_types::Number::new(6.0).unwrap())}))
        .unwrap();
    assert!(!settled.holds(&s, CANVAS));
    assert_eq!(s.revision(), revision + 1, "only the edit changed the revision");
    assert!(!s.can_redo());
}

#[test]
fn an_action_behind_a_batch_follows_its_stale_source_a_round_later() {
    let mut s = session();
    let (text, split, batch, replace) =
        (NodeId::from_bytes([50; 16]), NodeId::from_bytes([51; 16]), NodeId::from_bytes([52; 16]), NodeId::from_bytes([53; 16]));
    for (id, kind) in [(text, "source.text"), (split, "text.split"), (batch, nodecraft_nodes::batch::ID), (replace, "text.replace")] {
        s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id, "kind": kind, "pos": {"x": 0, "y": 900}})).unwrap();
    }
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": text, "name": "text", "value": Value::Text("a,b".into())})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": replace, "name": "find", "value": Value::Text("a".into())})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": replace, "name": "replacement", "value": Value::Text("x".into())})).unwrap();
    for (n, from, out, to, port) in [(54u8, text, "out", split, "text"), (55, split, "out", batch, "in"), (56, batch, "item", replace, "text")] {
        let edge = nodecraft_types::EdgeId::from_bytes([n; 16]);
        s.dispatch(
            "edge.connect",
            &json!({"canvas": CANVAS, "edge": {"id": edge, "from": {"node": from, "port": out}, "to": {"node": to, "port": port}, "order": 0}}),
        )
        .unwrap();
    }
    let outputs = |s: &Session| {
        let node = s.document().canvases().get(&CANVAS).unwrap().nodes().get(&replace).unwrap();
        node.history.iter().find(|g| Some(g.id) == node.active).map(|g| (g.outputs.clone(), g.items.len()))
    };
    let mut rounds = 0;
    while settle(&mut s) {
        rounds += 1;
        assert!(rounds < 8, "settles");
    }
    let first = outputs(&s).expect("the replace ran over the batch");
    // The split goes stale with a result; the batch only collects existing results, so the
    // replace waits for the split's new one rather than holding it back.
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": text, "name": "text", "value": Value::Text("aa,c".into())})).unwrap();
    let mut rounds = 0;
    while settle(&mut s) {
        rounds += 1;
        assert!(rounds < 8, "settles");
    }
    assert!(rounds >= 1);
    assert_ne!(outputs(&s), Some(first), "the replace followed the new text");
}

mod techniques {
    //! Technique nodes refresh live when their version is local work only (#532).
    use super::*;

    const BRIEF: NodeId = NodeId::from_bytes([40; 16]);
    const INNER: NodeId = NodeId::from_bytes([41; 16]);
    const VERSION: CanvasId = CanvasId::from_bytes([42; 16]);
    const PLACED: NodeId = NodeId::from_bytes([43; 16]);
    const FEED: NodeId = NodeId::from_bytes([44; 16]);
    const AFTER: NodeId = NodeId::from_bytes([50; 16]);

    fn create(s: &mut Session, id: NodeId, kind: &str, x: f32) {
        s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id, "kind": kind, "pos": {"x": x, "y": 600}})).unwrap();
    }

    fn text(s: &mut Session, id: NodeId, value: &str) {
        s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": id, "name": "text", "value": Value::Text(value.into())})).unwrap();
    }

    fn wire(s: &mut Session, n: u8, from: NodeId, to: NodeId, port: &str) {
        let edge =
            json!({"id": nodecraft_types::EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": "out"}, "to": {"node": to, "port": port}, "order": 0});
        s.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": edge})).unwrap();
    }

    /// Brief → `kind` (reading `port`, with `params`) published as a technique and placed.
    /// Brief → a text model, as a version put straight into a project that knows the builtin
    /// catalog's models (publishing would want a provider route), placed and fed.
    fn placed_with_model() -> Session {
        placed_with(false)
    }

    /// [`placed_with_model`], with the model `bypassed` and a card after it that replaces words.
    fn placed_with(bypassed: bool) -> Session {
        use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Technique, TechniquePort};
        let catalog = crate::generation_catalog::GenerationCatalog::builtin().unwrap();
        let kinds = catalog.registry().unwrap();
        let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([2; 16]), "P").unwrap();
        Change::AddCanvas { canvas: Canvas::new(CANVAS, "C") }.apply(&mut project).unwrap();
        let brief =
            kinds.get("source.text").unwrap().instantiate_instance(BRIEF, Default::default(), &[("text".into(), Value::Text("a cat".into()))].into()).unwrap();
        let model = [("model".into(), Value::Text("anthropic.claude-opus-5-5".into()))].into();
        let mut writer = kinds.get(nodecraft_nodes::generation::TEXT_KIND).unwrap().instantiate_instance(INNER, Default::default(), &model).unwrap();
        let words = [("find".into(), Value::Text("a ".into())), ("replacement".into(), Value::Text("one ".into()))].into();
        let after = kinds.get("text.replace").unwrap().instantiate_instance(AFTER, Default::default(), &words).unwrap();
        if bypassed {
            writer.config.insert(nodecraft_graph::BYPASS_CONFIG.into(), Value::Bool(true));
        }
        let port = |node: &nodecraft_graph::Node| node.outputs.first().map(|p| (p.name.clone(), p.port_type)).unwrap();
        let ((brief_out, brief_type), (writer_out, _)) = (port(&brief), port(&writer));
        let last = if bypassed { &after } else { &writer };
        let (last_out, last_type) = port(last);
        let read = Edge {
            id: nodecraft_types::EdgeId::from_bytes([49; 16]),
            from: Endpoint { node: INNER, port: writer_out },
            to: Endpoint { node: AFTER, port: "text".into() },
            order: 0,
        };
        let edge = Edge {
            id: nodecraft_types::EdgeId::from_bytes([45; 16]),
            from: Endpoint { node: BRIEF, port: brief_out.clone() },
            to: Endpoint { node: INNER, port: "prompt".into() },
            order: 0,
        };
        let technique = Technique {
            id: nodecraft_types::TechniqueId::from_bytes([47; 16]),
            version: 1,
            name: "Write".into(),
            description: String::new(),
            category: String::new(),
            tags: Vec::new(),
            inputs: vec![TechniquePort { name: "Brief".into(), description: String::new(), node: BRIEF, port: brief_out, port_type: brief_type, key: None }],
            outputs: vec![TechniquePort { name: "Answer".into(), description: String::new(), node: last.id, port: last_out, port_type: last_type, key: None }],
            params: Vec::new(),
            source: None,
            retired: false,
        };
        let (nodes, edges) = if bypassed { (vec![brief, writer, after], vec![edge, read]) } else { (vec![brief, writer], vec![edge]) };
        let version = Canvas::technique(VERSION, "Write v1", technique, nodes, edges).unwrap();
        Change::AddCanvas { canvas: version }.apply(&mut project).unwrap();
        let mut resources = crate::commands::Resources::default();
        resources.insert(catalog.clone());
        resources.insert(catalog.run_catalog());
        let mut s = Session::with_registries(project, crate::commands::Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
        place(&mut s);
        s
    }

    /// Places [`VERSION`] as [`PLACED`], fed by its own text.
    fn place(s: &mut Session) {
        s.dispatch("technique.place", &json!({"canvas": CANVAS, "version": VERSION, "id": PLACED, "pos": {"x": 600.0, "y": 600.0}})).unwrap();
        create(s, FEED, "source.text", 0.0);
        text(s, FEED, "a dog");
        wire(s, 48, FEED, PLACED, "brief");
    }

    fn placed(kind: &str, port: &str, params: &[(&str, Value)]) -> Session {
        let mut s = session();
        create(&mut s, BRIEF, "source.text", 0.0);
        text(&mut s, BRIEF, "a cat");
        create(&mut s, INNER, kind, 300.0);
        for (name, value) in params {
            s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": INNER, "name": name, "value": value})).unwrap();
        }
        wire(&mut s, 45, BRIEF, INNER, port);
        let publish = json!({"canvas": CANVAS, "published": VERSION, "seed": NodeId::from_bytes([46; 16]), "technique": nodecraft_types::TechniqueId::from_bytes([47; 16]),
            "name": "Swap", "inputs": [{"node": BRIEF, "name": "Brief"}], "outputs": [{"node": INNER, "name": "Swapped"}]});
        s.dispatch("technique.publish", &publish).unwrap();
        place(&mut s);
        s
    }

    fn settle_all(s: &mut Session) {
        for _ in 0..8 {
            if !settle(s) {
                return;
            }
        }
        panic!("live recompute never settled");
    }

    fn output(s: &Session, id: NodeId) -> Option<Value> {
        let node = s.document().canvases().get(&CANVAS)?.nodes().get(&id)?;
        node.history.iter().find(|g| Some(g.id) == node.active)?.outputs.first().cloned()
    }

    #[test]
    fn an_action_only_technique_node_updates_live() {
        let mut s = placed("text.replace", "text", &[("find", Value::Text("a ".into())), ("replacement", Value::Text("one ".into()))]);
        settle_all(&mut s);
        assert_eq!(output(&s, PLACED), Some(Value::Text("one dog".into())));
        // Feeding it something else refreshes it, with no run.
        text(&mut s, FEED, "a cow");
        settle_all(&mut s);
        assert_eq!(output(&s, PLACED), Some(Value::Text("one cow".into())));
        let placed = s.document().canvases().get(&CANVAS).unwrap().nodes().get(&PLACED).unwrap();
        assert_eq!(placed.history.len(), 2, "one result per refresh");
        // Only the instance records: the version's nodes keep no results.
        let version = s.document().canvases().get(&VERSION).unwrap();
        assert!(version.nodes().values().all(|n| n.history.is_empty()), "inlined nodes record nothing");
        assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_none(), "settled");
    }

    /// It keeps an older result a person chose (#1285); one with a model inside has nothing to remember.
    #[test]
    fn a_choice_stays_on_an_action_only_technique_node() {
        let mut s = placed("text.replace", "text", &[("find", Value::Text("a ".into())), ("replacement", Value::Text("one ".into()))]);
        settle_all(&mut s);
        text(&mut s, FEED, "a cow");
        settle_all(&mut s);
        s.dispatch("history.previous", &json!({"canvas": CANVAS, "id": PLACED})).unwrap();
        assert!(!settle(&mut s));
        assert_eq!(output(&s, PLACED), Some(Value::Text("one dog".into())));
        text(&mut s, FEED, "a hen");
        settle_all(&mut s);
        assert_eq!(output(&s, PLACED), Some(Value::Text("one hen".into())));

        let mut s = placed_with_model();
        for n in [90, 91] {
            let generation = json!({"id": nodecraft_types::GenerationId::from_bytes([n; 16]), "outputs": [Value::Text("words".into())], "input_hash": nodecraft_types::Blake3::from_bytes([n; 32])});
            s.dispatch("run.record", &json!({"canvas": CANVAS, "results": [{"node": PLACED, "generation": generation}]})).unwrap();
        }
        s.dispatch("history.previous", &json!({"canvas": CANVAS, "id": PLACED})).unwrap();
        let canvas = s.document().canvases().get(&CANVAS).unwrap();
        assert!(!canvas.nodes()[&PLACED].config.contains_key(nodecraft_exec::chosen::CHOSEN_CONFIG));
        assert!(nodecraft_exec::staleness::stale(canvas, s.kinds()).unwrap().contains(&PLACED));
    }

    /// One whose result was copied from its twin's is as local: a choice after it is out of date with it (#1285).
    #[test]
    fn a_choice_after_a_technique_with_a_copied_result_is_out_of_date_with_it() {
        let twin = NodeId::from_bytes([51; 16]);
        let mut s = placed("text.replace", "text", &[("find", Value::Text("a ".into())), ("replacement", Value::Text("one ".into()))]);
        settle_all(&mut s);
        // The first makes both results before the twin is there to make its own.
        for word in ["a cow", "a dog"] {
            text(&mut s, FEED, word);
            settle_all(&mut s);
        }
        s.dispatch("technique.place", &json!({"canvas": CANVAS, "version": VERSION, "id": twin, "pos": {"x": 600.0, "y": 900.0}})).unwrap();
        wire(&mut s, 52, FEED, twin, "brief");
        create(&mut s, AFTER, "text.replace", 900.0);
        let edge = json!({"id": nodecraft_types::EdgeId::from_bytes([53; 16]), "from": {"node": twin, "port": "swapped"}, "to": {"node": AFTER, "port": "text"}, "order": 0});
        s.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": edge})).unwrap();
        settle_all(&mut s);
        text(&mut s, FEED, "a cow");
        settle_all(&mut s);
        s.dispatch("history.previous", &json!({"canvas": CANVAS, "id": AFTER})).unwrap();
        assert!(!settle(&mut s));
        text(&mut s, FEED, "a hen");
        let canvas = s.document().canvases().get(&CANVAS).unwrap();
        let stale = nodecraft_exec::staleness::stale(canvas, s.kinds()).unwrap();
        assert!(stale.contains(&twin) && stale.contains(&AFTER), "{stale:?}");
    }

    #[test]
    fn a_technique_node_with_a_paid_step_stays_out_of_live_updates() {
        let mut s = placed_with_model();
        settle_all(&mut s);
        assert_eq!(output(&s, PLACED), None, "a model call waits for an explicit run");
        text(&mut s, FEED, "a cow");
        settle_all(&mut s);
        assert_eq!(output(&s, PLACED), None);
    }

    /// A bypass is part of the version: its model is never called, so what is left is local work.
    #[test]
    fn a_technique_whose_only_model_is_bypassed_updates_live() {
        let mut s = placed_with(true);
        settle_all(&mut s);
        assert_eq!(output(&s, PLACED), Some(Value::Text("one dog".into())), "the text went past the model");
        text(&mut s, FEED, "a cow");
        settle_all(&mut s);
        assert_eq!(output(&s, PLACED), Some(Value::Text("one cow".into())));
    }

    #[test]
    fn a_technique_node_with_a_paid_step_never_takes_a_cached_result_live() {
        let mut s = placed_with_model();
        // PLACED has a model's result, as after a run; a copy fed the same must still wait.
        let hash = nodecraft_exec::staleness::input_hash(s.document().canvases().get(&CANVAS).unwrap(), s.kinds(), PLACED).unwrap();
        let generation = json!({"id": nodecraft_types::GenerationId::from_bytes([60; 16]), "outputs": [{"type": "text", "value": "paid"}], "input_hash": hash});
        s.dispatch("run.record", &json!({"canvas": CANVAS, "results": [{"node": PLACED, "generation": generation}]})).unwrap();
        let copy = NodeId::from_bytes([61; 16]);
        s.dispatch("technique.place", &json!({"canvas": CANVAS, "version": VERSION, "id": copy, "pos": {"x": 600.0, "y": 900.0}})).unwrap();
        wire(&mut s, 62, FEED, copy, "brief");
        assert_eq!(
            nodecraft_exec::staleness::input_hash(s.document().canvases().get(&CANVAS).unwrap(), s.kinds(), copy).unwrap(),
            hash,
            "a cache hit if it were asked"
        );
        assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_none(), "nothing to do live");
        settle_all(&mut s);
        assert_eq!(output(&s, copy), None);
    }
}

#[test]
fn a_video_action_renders_only_when_asked() {
    let mut s = session();
    connect(&mut s);
    let (video, trim) = (NodeId::from_bytes([60; 16]), NodeId::from_bytes([61; 16]));
    let hash = s.import_asset(b"not really a video").unwrap();
    let asset = AssetRef { hash, mime: "video/mp4".parse().unwrap(), meta: MediaMeta::default() };
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": video, "kind": "source.video", "pos": {"x": 0, "y": 600}})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": video, "name": "asset", "value": Value::Media(asset)})).unwrap();
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": trim, "kind": nodecraft_nodes::video_edit::TRIM, "pos": {"x": 400, "y": 600}})).unwrap();
    let edge = nodecraft_types::EdgeId::from_bytes([62; 16]);
    s.dispatch(
        "edge.connect",
        &json!({"canvas": CANVAS, "edge": {"id": edge, "from": {"node": video, "port": "out"}, "to": {"node": trim, "port": "video"}, "order": 0}}),
    )
    .unwrap();
    // The blur beside it still runs live; the trim waits to be run.
    assert!(settle(&mut s));
    assert!(result(&s).is_some());
    assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_none());
    assert!(s.document().canvases().get(&CANVAS).unwrap().nodes().get(&trim).unwrap().active.is_none());
}

#[test]
fn a_turntable_renders_only_when_asked() {
    let mut s = session();
    connect(&mut s);
    let (mesh, turntable) = (NodeId::from_bytes([63; 16]), NodeId::from_bytes([64; 16]));
    let hash = s.import_asset(b"not really a mesh").unwrap();
    let asset = AssetRef { hash, mime: "model/obj".parse().unwrap(), meta: MediaMeta::default() };
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": mesh, "kind": "source.mesh", "pos": {"x": 0, "y": 600}})).unwrap();
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": mesh, "name": "asset", "value": Value::Media(asset)})).unwrap();
    s.dispatch(
        "mesh.capture",
        &json!({"canvas": CANVAS, "from": {"node": mesh, "port": "out"}, "shot": "turntable", "id": turntable,
        "edge": nodecraft_types::EdgeId::from_bytes([65; 16]), "pos": {"x": 400, "y": 600}}),
    )
    .unwrap();
    // Reference-only downstream actions may refresh live, but must not pull an unrun or stale
    // renderer into their upstream plan.
    let duplicate = NodeId::from_bytes([66; 16]);
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": duplicate, "kind": nodecraft_nodes::video_look::DUPLICATE, "pos": {"x": 800, "y": 600}}))
        .unwrap();
    s.dispatch(
        "edge.connect",
        &json!({"canvas": CANVAS, "edge": {"id": nodecraft_types::EdgeId::from_bytes([67; 16]),
        "from": {"node": turntable, "port": "out"}, "to": {"node": duplicate, "port": "video"}, "order": 0}}),
    )
    .unwrap();
    assert!(settle(&mut s), "the neighboring image action still refreshes live");
    assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_none(), "a turntable waits for an explicit run");
    s.dispatch(
        "node.param_set",
        &json!({"canvas": CANVAS, "id": turntable, "name": "duration", "value": Value::Number(nodecraft_types::Number::new(1.0).unwrap())}),
    )
    .unwrap();
    assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_none(), "editing its saved settings does not render live");
    let draft = Draft { node: turntable, name: "duration".into(), value: Value::Number(nodecraft_types::Number::new(2.0).unwrap()) };
    assert!(preview(&s, CANVAS, &draft).unwrap().is_none(), "draft previews do not pull a turntable through its downstream copy");
    assert!(s.document().canvases().get(&CANVAS).unwrap().nodes().get(&turntable).unwrap().active.is_none());
}

fn draft(sigma: f64) -> Draft {
    Draft { node: BLUR, name: "sigma".into(), value: Value::Number(nodecraft_types::Number::new(sigma).unwrap()) }
}

#[test]
fn a_dragged_value_previews_small_and_records_nothing() {
    let mut s = session_sized(1200, 800);
    connect(&mut s);
    assert!(settle(&mut s));
    let (recorded, before, revision) = (result(&s), sigma(&s), s.revision());
    let job = preview(&s, CANVAS, &draft(6.0)).unwrap().expect("the dragged blur previews");
    assert!(job.is_preview());
    let outcome = compute(job).unwrap();
    assert!(outcome.is_preview() && outcome.failed.is_empty(), "{:?}", outcome.failed);
    let shown = outcome.into_preview().unwrap();
    assert_eq!((shown.canvas, shown.base), (CANVAS, revision));
    let Some(Value::Media(asset)) = shown.results.get(&BLUR).and_then(|g| g.outputs.first()) else { panic!("the preview has an image") };
    assert_eq!((asset.meta.width, asset.meta.height), (Some(512), Some(341)), "scaled down to the preview edge");
    assert!(shown.staged.get(&asset.hash).is_some(), "its image is staged with it");
    assert!(s.assets().get(&asset.hash).is_none(), "and not in the project");
    assert_eq!((result(&s), sigma(&s), s.revision()), (recorded, before, revision), "the document is untouched");
}

#[test]
fn a_preview_outcome_is_never_applied() {
    let mut s = session();
    connect(&mut s);
    let job = preview(&s, CANVAS, &draft(4.0)).unwrap().unwrap();
    let outcome = compute(job).unwrap();
    let revision = s.revision();
    assert!(!apply(&mut s, outcome).unwrap());
    assert_eq!((s.revision(), result(&s)), (revision, None), "nothing recorded");
    // The full round still runs from the document.
    assert!(settle(&mut s));
}

#[test]
fn a_preview_covers_what_the_dragged_node_feeds_and_nothing_else() {
    let mut s = session();
    connect(&mut s);
    let (after, beside) = (NodeId::from_bytes([13; 16]), NodeId::from_bytes([14; 16]));
    for (id, x) in [(after, 800), (beside, 1200)] {
        s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id, "kind": "image.blur", "pos": {"x": x, "y": 0}})).unwrap();
    }
    for (edge, to) in [([15; 16], after), ([16; 16], beside)] {
        let from = if to == after { BLUR } else { SOURCE };
        s.dispatch(
            "edge.connect",
            &json!({"canvas": CANVAS, "edge": {"id": nodecraft_types::EdgeId::from_bytes(edge), "from": {"node": from, "port": "out"}, "to": {"node": to, "port": "image"}, "order": 0}}),
        )
        .unwrap();
    }
    let outcome = compute(preview(&s, CANVAS, &draft(3.0)).unwrap().unwrap()).unwrap();
    let shown = outcome.into_preview().unwrap();
    assert_eq!(shown.results.keys().copied().collect::<Vec<_>>(), vec![BLUR, after], "the dragged blur and the one it feeds");
}

#[test]
fn a_draft_the_edit_would_refuse_is_refused() {
    let s = session();
    let unknown = Draft { node: BLUR, name: "radius".into(), value: Value::Number(nodecraft_types::Number::new(1.0).unwrap()) };
    assert_eq!(preview(&s, CANVAS, &unknown).err().map(|e| e.kind), Some(ErrorKind::InvalidInput));
    let wrong = Draft { node: BLUR, name: "sigma".into(), value: Value::Text("soft".into()) };
    assert!(preview(&s, CANVAS, &wrong).is_err());
    let missing = Draft { node: NodeId::from_bytes([99; 16]), ..draft(1.0) };
    assert_eq!(preview(&s, CANVAS, &missing).err().map(|e| e.kind), Some(ErrorKind::NotFound));
}

#[test]
fn closing_a_round_before_its_worker_starts_cancels_only_that_round() {
    let mut session = session();
    connect(&mut session);
    let cancelled = pending(&session, CANVAS, &BTreeMap::new()).unwrap().unwrap();
    let other = pending(&session, CANVAS, &BTreeMap::new()).unwrap().unwrap();
    cancelled.cancel_handle().cancel();
    assert!(compute(cancelled).err().unwrap().message.contains("cancelled"));
    assert!(compute(other).is_ok());
}

/// An ordinary effect on an ordinary photo fits a live round: only the browser, which has no
/// worker for it, keeps the small quota.
#[test]
fn the_default_blur_of_a_photo_and_a_strong_one_after_it_run_live() {
    let mut s = session_sized(2400, 1600);
    connect(&mut s);
    let strong = NodeId::from_bytes([13; 16]);
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": strong, "kind": "image.blur", "pos": {"x": 800, "y": 0}})).unwrap();
    s.dispatch(
        "node.param_set",
        &json!({"canvas": CANVAS, "id": strong, "name": "sigma", "value": Value::Number(nodecraft_types::Number::new(40.0).unwrap())}),
    )
    .unwrap();
    s.dispatch(
        "edge.connect",
        &json!({"canvas": CANVAS, "edge": {"id": nodecraft_types::EdgeId::from_bytes([14; 16]), "from": {"node": BLUR, "port": "out"}, "to": {"node": strong, "port": "image"}, "order": 0}}),
    )
    .unwrap();
    let outcome = compute(pending(&s, CANVAS, &BTreeMap::new()).unwrap().unwrap()).unwrap();
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    assert_eq!(outcome.results.len(), 2);
    assert!(apply(&mut s, outcome).unwrap());
    assert!(result(&s).is_some());
}

#[test]
fn repeated_pdf_page_work_is_bounded_and_waits_for_changed_inputs_before_retrying() {
    let content = "q Q ".repeat(512);
    let bytes = nodecraft_media::pdf_fixture::pdf(&vec![content.as_str(); 2_000]);
    let mut project = Project::new(nodecraft_types::ProjectId::from_bytes([109; 16]), "Public PDF work limit").unwrap();
    Change::AddCanvas { canvas: Canvas::new(CANVAS, "Canvas") }.apply(&mut project).unwrap();
    let mut session = Session::new(project).unwrap();
    let hash = session.import_asset(&bytes).unwrap();
    let asset = Value::Media(AssetRef { hash, mime: "application/pdf".parse().unwrap(), meta: Default::default() });
    session.dispatch("node.create", &json!({"canvas": CANVAS, "id": SOURCE, "kind": nodecraft_nodes::document::SOURCE, "pos": {"x":0,"y":0}})).unwrap();
    session.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": SOURCE, "name":"asset", "value":asset})).unwrap();
    session.dispatch("node.create", &json!({"canvas": CANVAS, "id": BLUR, "kind": nodecraft_nodes::document::TEXT, "pos": {"x":400,"y":0}})).unwrap();
    session.dispatch("edge.connect", &json!({"canvas": CANVAS,"edge":{"id":nodecraft_types::EdgeId::from_bytes([110;16]),"from":{"node":SOURCE,"port":"out"},"to":{"node":BLUR,"port":"document"},"order":0}})).unwrap();
    let before = session.document().clone();
    let mut job = pending(&session, CANVAS, &BTreeMap::new()).unwrap().unwrap();
    // The browser's quota, whatever this host's: the desktop's would take a PDF 20 times as long.
    job.units = 100_000_000;
    let outcome = compute(job).unwrap();
    assert!(outcome.results.is_empty());
    assert_eq!(outcome.failed.len(), 1);
    let (_, reason, hash) = outcome.failed.first().unwrap();
    assert!(reason.contains("work budget") && reason.contains("PDF page range"), "{reason}");
    let failed = BTreeMap::from([(BLUR, hash.unwrap())]);
    assert!(!apply(&mut session, outcome).unwrap());
    assert_eq!(session.document(), &before);
    assert!(pending(&session, CANVAS, &failed).unwrap().is_none(), "the same expensive input is not retried automatically");
    session.dispatch("node.param_set", &json!({"canvas":CANVAS,"id":BLUR,"name":"last","value":Value::Unsigned(nodecraft_types::Unsigned(1))})).unwrap();
    let retry = compute(pending(&session, CANVAS, &failed).unwrap().unwrap()).unwrap();
    assert!(retry.failed.is_empty());
    assert!(apply(&mut session, retry).unwrap(), "a smaller range recovers normally");
}

#[test]
fn late_cancellation_refuses_both_computed_and_cached_results() {
    let mut session = session();
    connect(&mut session);
    let before = session.document().clone();
    let job = pending(&session, CANVAS, &BTreeMap::new()).unwrap().unwrap();
    let owner = job.cancel_handle();
    let outcome = compute(job).unwrap();
    assert!(!outcome.is_cancelled());
    owner.cancel();
    assert!(outcome.is_cancelled());
    assert!(!apply(&mut session, outcome).unwrap());
    assert_eq!(session.document(), &before);
    assert!(settle(&mut session));
    let original = sigma(&session);
    let six = Value::Number(nodecraft_types::Number::new(6.0).unwrap());
    let different = if original == six { Value::Number(nodecraft_types::Number::new(7.0).unwrap()) } else { six };
    session.dispatch("node.param_set", &json!({"canvas":CANVAS,"id":BLUR,"name":"sigma","value":different})).unwrap();
    assert!(settle(&mut session));
    session.dispatch("node.param_set", &json!({"canvas":CANVAS,"id":BLUR,"name":"sigma","value":original})).unwrap();
    let before = session.document().clone();
    let cached = pending(&session, CANVAS, &BTreeMap::new()).unwrap().unwrap();
    assert!(cached.plan.is_none(), "this half exercises the cache-only return path");
    let owner = cached.cancel_handle();
    let outcome = compute(cached).unwrap();
    owner.cancel();
    assert!(!apply(&mut session, outcome).unwrap());
    assert_eq!(session.document(), &before);
}

#[test]
fn an_equal_document_and_revision_do_not_authorize_another_sessions_outcome() {
    let mut seed = session();
    connect(&mut seed);
    let document = seed.document().clone();
    let mut original = Session::new(document.clone()).unwrap();
    original.import_asset(&png(16, 12)).unwrap();
    let job = pending(&original, CANVAS, &BTreeMap::new()).unwrap().unwrap();
    let outcome = compute(job).unwrap();
    assert!(outcome.failed.is_empty());
    let mut replacement = Session::new(document.clone()).unwrap();
    replacement.import_asset(&png(16, 12)).unwrap();
    assert_eq!(replacement.revision(), original.revision());
    assert!(!apply(&mut replacement, outcome).unwrap());
    assert_eq!(replacement.document(), &document);
}

/// A round taken a job at a time (#1072, the browser's way) gives back control after every job,
/// ends with what [`compute`] makes, and once cancelled ends at its next step with the same
/// error as a cancelled worker; stepping an ended round is an error, not a panic.
#[test]
fn a_round_taken_a_job_at_a_time_ends_as_compute_does_and_stops_when_cancelled() {
    let mut s = session();
    connect(&mut s);
    let job = pending(&s, CANVAS, &BTreeMap::new()).unwrap().unwrap();
    let mut round = LiveRound::new(job);
    let mut steps = 0usize;
    let outcome = loop {
        steps += 1;
        assert!(steps < 100, "the round never ended");
        if let Some(outcome) = round.step() {
            break outcome.unwrap();
        }
    };
    // Starting, the source, the blur, then ending: control came back between each.
    assert!(steps >= 3, "{steps} steps");
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    let stepped = outcome.results.iter().map(|(id, g)| (*id, g.outputs.clone())).collect::<Vec<_>>();
    let whole = compute(pending(&s, CANVAS, &BTreeMap::new()).unwrap().unwrap()).unwrap();
    assert_eq!(stepped, whole.results.iter().map(|(id, g)| (*id, g.outputs.clone())).collect::<Vec<_>>(), "same results either way");
    assert!(round.step().is_some_and(|ended| ended.is_err()), "an ended round doesn't run again");
    assert!(apply(&mut s, outcome).unwrap());

    // Cancelled part-way, it ends at the next step and records nothing.
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": BLUR, "name": "sigma", "value": Value::Number(nodecraft_types::Number::new(3.0).unwrap())}))
        .unwrap();
    let mut round = LiveRound::new(pending(&s, CANVAS, &BTreeMap::new()).unwrap().unwrap());
    assert!(round.step().is_none(), "started");
    round.cancel_handle().cancel();
    let ended = round.step().expect("a cancelled round ends at once");
    assert_eq!(ended.err().map(|e| e.kind), Some(ErrorKind::Conflict));
}
