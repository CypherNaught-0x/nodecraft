//! Live recompute always comes to rest: once a round has recorded what an edit changed, nothing is
//! pending, whatever the cards read and whatever is still out of date before them. A card that
//! stays pending is recomputed without end, and every round is a new revision, so no quoted run
//! can start.
use super::*;
use nodecraft_graph::{Edge, Endpoint, Port};
use nodecraft_nodes::{ModeId, NodeDescriptor, NodeKind, PlanCtx};
use nodecraft_types::{EdgeId, Modality, ParamSchema, PortType};

mod chosen;

const FIRST: NodeId = NodeId::from_bytes([70; 16]);
const SECOND: NodeId = NodeId::from_bytes([71; 16]);
const BATCH: NodeId = NodeId::from_bytes([72; 16]);
const HEAD: NodeId = NodeId::from_bytes([73; 16]);
const WORDS: NodeId = NodeId::from_bytes([74; 16]);
const MODEL: &str = "test.writer";
const PAINTER: &str = "test.painter";
/// More rounds than any canvas here needs: what an edit changed, one step at a time.
const MOST_ROUNDS: usize = 6;

/// A model card: text in, text or images out. It never runs live.
struct Writer(NodeDescriptor);
impl NodeKind for Writer {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.0
    }
    fn mode(&self, _: &[PortType]) -> Option<ModeId> {
        ModeId::new("write").ok()
    }
    fn plan(&self, ctx: &PlanCtx<'_>) -> Result<Vec<JobSpec>, Error> {
        Ok(vec![JobSpec::Generate {
            instance: None,
            node: ctx.node.id,
            provider: "test".into(),
            model: "writer".into(),
            params: Default::default(),
            inputs: Vec::new(),
            outputs: vec![nodecraft_nodes::GenerateOutput { port: "out".into(), modality: Modality::Text, style_family: None }],
        }])
    }
}

/// The builtin kinds and the model cards.
fn kinds() -> Registry {
    let text = PortType { modality: Modality::Text, many: false };
    let mut kinds = Registry::builtins().unwrap();
    for (id, label, out) in [(MODEL, "Writer", text), (PAINTER, "Painter", PortType { modality: Modality::Image, many: true })] {
        kinds
            .register(Box::new(Writer(NodeDescriptor {
                id: id.into(),
                label: label.into(),
                category: Category::Generation,
                inputs: vec![Port { name: "text".into(), port_type: text }],
                outputs: vec![Port { name: "out".into(), port_type: out }],
                params: ParamSchema::default(),
                quick_add: None,
            })))
            .unwrap();
    }
    kinds
}

/// An empty canvas that also knows the model cards.
fn empty() -> Session {
    let mut project = Project::new(nodecraft_types::ProjectId::from_bytes([2; 16]), "P").unwrap();
    Change::AddCanvas { canvas: Canvas::new(CANVAS, "C") }.apply(&mut project).unwrap();
    Session::with_registries(project, crate::commands::Registry::builtins().unwrap(), kinds()).unwrap()
}

fn node(s: &Session, id: NodeId) -> &nodecraft_graph::Node {
    s.document().canvases().get(&CANVAS).unwrap().nodes().get(&id).unwrap()
}

fn create(s: &mut Session, id: NodeId, kind: &str) {
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id, "kind": kind, "pos": {"x": 0, "y": 0}})).unwrap();
}

fn set(s: &mut Session, id: NodeId, name: &str, value: &Value) {
    s.dispatch("node.param_set", &json!({"canvas": CANVAS, "id": id, "name": name, "value": value})).unwrap();
}

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

fn wire(s: &mut Session, (from, out): (NodeId, &str), (to, port): (NodeId, &str)) {
    let edges = s.document().canvases().get(&CANVAS).unwrap().edges();
    let order = u32::try_from(edges.values().filter(|e| e.to.node == to && e.to.port == port).count()).unwrap();
    let id = EdgeId::from_bytes([200 + u8::try_from(edges.len()).unwrap(); 16]);
    let edge = Edge { id, from: Endpoint { node: from, port: out.into() }, to: Endpoint { node: to, port: port.into() }, order };
    s.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": edge})).unwrap();
}

/// A `text.replace` swapping "a " for "x ", reading `from`.
fn replace(s: &mut Session, id: NodeId, from: (NodeId, &str)) {
    create(s, id, "text.replace");
    set(s, id, "find", &text("a "));
    set(s, id, "replacement", &text("x "));
    wire(s, from, (id, "text"));
}

/// Records `outputs` as an explicit run of `id` does: stamped with the inputs it has now.
fn ran(s: &mut Session, id: NodeId, outputs: Vec<Value>) {
    let hash = nodecraft_exec::staleness::input_hash(s.document().canvases().get(&CANVAS).unwrap(), s.kinds(), id).unwrap();
    let generation = json!({"id": crate::cache::fresh_id().unwrap(), "outputs": outputs, "input_hash": hash});
    s.dispatch("run.record", &json!({"canvas": CANVAS, "results": [{"node": id, "generation": generation}]})).unwrap();
}

fn outputs(s: &Session, id: NodeId) -> Vec<Value> {
    let node = node(s, id);
    node.history.iter().find(|g| Some(g.id) == node.active).map(|g| g.outputs.clone()).unwrap_or_default()
}

fn marked_stale(s: &Session, id: NodeId) -> bool {
    nodecraft_exec::staleness::stale(s.document().canvases().get(&CANVAS).unwrap(), s.kinds()).unwrap().contains(&id)
}

/// Runs rounds until nothing is pending, remembering failures as the app does; how many it took.
fn rest(s: &mut Session) -> usize {
    let mut failed = BTreeMap::new();
    for rounds in 0..=MOST_ROUNDS {
        let Some(job) = pending(s, CANVAS, &failed).unwrap() else { return rounds };
        let outcome = compute(job).unwrap();
        failed.extend(outcome.failed.iter().filter_map(|(id, _, hash)| hash.map(|hash| (*id, hash))));
        apply(s, outcome).unwrap();
    }
    panic!("live recompute never came to rest");
}

/// A run that included the source card left it a result. Editing the source makes that result out
/// of date, but its consumers read what the source holds, not its result.
#[test]
fn cards_on_an_edited_source_that_ran_before_settle_in_one_round() {
    let mut s = empty();
    create(&mut s, WORDS, "source.text");
    set(&mut s, WORDS, "text", &text("a cat"));
    replace(&mut s, FIRST, (WORDS, "out"));
    replace(&mut s, SECOND, (WORDS, "out"));
    ran(&mut s, WORDS, vec![text("a cat")]);
    rest(&mut s);
    let steps_back = s.document().clone();
    set(&mut s, WORDS, "text", &text("a dog"));
    assert_eq!(rest(&mut s), 1, "one round brings both cards up to date");
    for card in [FIRST, SECOND] {
        assert_eq!(outputs(&s, card), vec![text("x dog")]);
        assert!(!marked_stale(&s, card), "made from what the source holds now");
        assert_eq!(node(&s, card).history.len(), 2, "one new result, not one per round");
    }
    // The edit and its results are still one step.
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &steps_back);
}

/// A batch collects the results that exist and never runs what feeds it, so what is behind one is
/// as current as it can get while a card before it waits for an explicit run.
#[test]
fn a_card_behind_a_batch_does_not_chase_a_model_card_that_waits_for_a_run() {
    let mut s = empty();
    create(&mut s, WORDS, "source.text");
    set(&mut s, WORDS, "text", &text("one"));
    create(&mut s, HEAD, MODEL);
    wire(&mut s, (WORDS, "out"), (HEAD, "text"));
    ran(&mut s, HEAD, vec![text("a cat")]);
    create(&mut s, BATCH, nodecraft_nodes::batch::ID);
    wire(&mut s, (HEAD, "out"), (BATCH, "in"));
    replace(&mut s, FIRST, (BATCH, "item"));
    rest(&mut s);
    let made = outputs(&s, FIRST);
    assert_eq!(made, vec![Value::List(vec![text("x cat")])]);
    set(&mut s, WORDS, "text", &text("two"));
    assert_eq!(rest(&mut s), 0, "nothing it reads changed");
    assert_eq!((outputs(&s, FIRST), node(&s, FIRST).history.len()), (made, 1));
    assert!(marked_stale(&s, HEAD) && marked_stale(&s, FIRST), "both still say they are out of date");
    assert_eq!(node(&s, HEAD).history.len(), 1, "the model card never ran");
    // Its own setting still recomputes it, once.
    set(&mut s, FIRST, "replacement", &text("y "));
    assert_eq!(rest(&mut s), 1);
    assert_eq!(outputs(&s, FIRST), vec![Value::List(vec![text("y cat")])]);
    // And the model card's new result reaches it.
    ran(&mut s, HEAD, vec![text("a dog")]);
    assert_eq!(rest(&mut s), 1);
    assert_eq!(outputs(&s, FIRST), vec![Value::List(vec![text("y dog")])]);
    assert!(!marked_stale(&s, FIRST));
}

/// The same with the batch inside a technique: its card reads the model card's result too.
#[test]
fn a_technique_with_a_batch_inside_waits_for_the_model_card_that_feeds_it() {
    let [brief, inner_batch, inner] = [80, 81, 82].map(|n| NodeId::from_bytes([n; 16]));
    let version = CanvasId::from_bytes([83; 16]);
    let mut s = empty();
    create(&mut s, brief, "source.text");
    set(&mut s, brief, "text", &text("a cow"));
    create(&mut s, inner_batch, nodecraft_nodes::batch::ID);
    wire(&mut s, (brief, "out"), (inner_batch, "in"));
    replace(&mut s, inner, (inner_batch, "item"));
    create(&mut s, SECOND, "text.concat");
    wire(&mut s, (inner, "out"), (SECOND, "texts"));
    let publish = json!({"canvas": CANVAS, "published": version, "seed": NodeId::from_bytes([84; 16]), "technique": nodecraft_types::TechniqueId::from_bytes([85; 16]),
        "name": "Swap", "inputs": [{"node": brief, "name": "Brief"}], "outputs": [{"node": SECOND, "name": "Swapped"}]});
    s.dispatch("technique.publish", &publish).unwrap();
    create(&mut s, WORDS, "source.text");
    set(&mut s, WORDS, "text", &text("one"));
    create(&mut s, HEAD, MODEL);
    wire(&mut s, (WORDS, "out"), (HEAD, "text"));
    ran(&mut s, HEAD, vec![text("a cat")]);
    s.dispatch("technique.place", &json!({"canvas": CANVAS, "version": version, "id": FIRST, "pos": {"x": 600.0, "y": 600.0}})).unwrap();
    wire(&mut s, (HEAD, "out"), (FIRST, "brief"));
    rest(&mut s);
    assert_eq!(outputs(&s, FIRST), vec![text("x cat")]);
    set(&mut s, WORDS, "text", &text("two"));
    assert_eq!(rest(&mut s), 0, "the model card waits for a run, and so does what reads it");
    assert!(marked_stale(&s, FIRST));
}

/// An Element whose reference sheet card has never run is made from its images alone, so a card out
/// of date before the sheet card has nothing to do with it.
#[test]
fn an_element_does_not_chase_what_is_before_its_unrun_sheet_card() {
    use nodecraft_nodes::element;
    let [picture, sheet, hero] = [90, 91, 92].map(|n| NodeId::from_bytes([n; 16]));
    let mut s = empty();
    let hash = s.import_asset(&png(8, 6)).unwrap();
    let asset = Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() });
    create(&mut s, picture, "source.image");
    set(&mut s, picture, "asset", &asset);
    create(&mut s, WORDS, "source.text");
    set(&mut s, WORDS, "text", &text("one"));
    create(&mut s, HEAD, MODEL);
    wire(&mut s, (WORDS, "out"), (HEAD, "text"));
    ran(&mut s, HEAD, vec![text("a sheet of a cat")]);
    create(&mut s, sheet, PAINTER);
    wire(&mut s, (HEAD, "out"), (sheet, "text"));
    create(&mut s, hero, element::ID);
    wire(&mut s, (picture, "out"), (hero, element::IMAGES));
    wire(&mut s, (sheet, "out"), (hero, element::SHEET));
    rest(&mut s);
    let made = outputs(&s, hero);
    assert_eq!((made.len(), node(&s, hero).history.len()), (1, 1));
    set(&mut s, WORDS, "text", &text("two"));
    assert_eq!(rest(&mut s), 0, "nothing it reads changed");
    assert_eq!((outputs(&s, hero), node(&s, hero).history.len()), (made.clone(), 1));
    assert!(marked_stale(&s, HEAD) && !marked_stale(&s, hero), "the Element is made from its picture as it is");
    // The sheet, once made, takes the place of the images; until it is made again, the Element waits.
    ran(&mut s, sheet, vec![Value::List(vec![asset.clone(), asset])]);
    assert!(marked_stale(&s, hero));
    assert_eq!(rest(&mut s), 0, "what the sheet is made from waits for a run");
    ran(&mut s, HEAD, vec![text("a sheet of a dog")]);
    let sheet_made = outputs(&s, sheet);
    ran(&mut s, sheet, sheet_made);
    assert_eq!(rest(&mut s), 1);
    assert_ne!(outputs(&s, hero), made);
    assert!(!marked_stale(&s, hero));
    assert_eq!([HEAD, sheet, hero].map(|id| node(&s, id).history.len()), [2; 3], "no model card ran live");
}

/// The same with a local card that can't make its new result: it is tried once.
#[test]
fn cards_after_one_that_fails_come_to_rest() {
    let mut s = empty();
    create(&mut s, WORDS, "source.text");
    set(&mut s, WORDS, "text", &text("a,b"));
    create(&mut s, HEAD, "text.split");
    wire(&mut s, (WORDS, "out"), (HEAD, "text"));
    create(&mut s, BATCH, nodecraft_nodes::batch::ID);
    wire(&mut s, (HEAD, "out"), (BATCH, "in"));
    replace(&mut s, FIRST, (BATCH, "item"));
    create(&mut s, SECOND, "text.concat");
    wire(&mut s, (HEAD, "out"), (SECOND, "texts"));
    rest(&mut s);
    assert!(!outputs(&s, FIRST).is_empty() && !outputs(&s, SECOND).is_empty());
    // A split with nothing to split at fails.
    set(&mut s, HEAD, "separator", &text(""));
    rest(&mut s);
    assert_eq!([HEAD, FIRST, SECOND].map(|id| node(&s, id).history.len()), [1; 3], "nothing new was made");
}

/// A result missing some of its items stays out of date until it is completed; that isn't tried
/// again and again either, directly after it or behind a batch.
#[test]
fn cards_after_a_partial_result_come_to_rest() {
    let mut s = empty();
    let mut sources = Vec::new();
    for (n, bytes) in [png(16, 12), b"not a picture".to_vec()].into_iter().enumerate() {
        let id = NodeId::from_bytes([90 + n as u8; 16]);
        let hash = s.import_asset(&bytes).unwrap();
        create(&mut s, id, "source.image");
        set(&mut s, id, "asset", &Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() }));
        sources.push(id);
    }
    let batches = [BATCH, NodeId::from_bytes([75; 16])];
    for batch in batches {
        let config = [("modality".to_owned(), text("image"))].into();
        let node = s.kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(batch, config, &Default::default()).unwrap();
        s.dispatch("node.add", &json!({"canvas": CANVAS, "node": node})).unwrap();
    }
    for id in sources {
        wire(&mut s, (id, "out"), (BATCH, "in"));
    }
    create(&mut s, HEAD, "image.flip");
    wire(&mut s, (BATCH, "item"), (HEAD, "image"));
    create(&mut s, FIRST, "image.flip");
    wire(&mut s, (HEAD, "out"), (FIRST, "image"));
    wire(&mut s, (HEAD, "out"), (batches[1], "in"));
    create(&mut s, SECOND, "image.flip");
    wire(&mut s, (batches[1], "item"), (SECOND, "image"));
    rest(&mut s);
    let head = node(&s, HEAD);
    assert!(head.history.iter().any(nodecraft_graph::Generation::is_partial), "one picture of two was flipped");
}

/// The rule for every kind that refreshes live: one round after what it reads changed, nothing is
/// pending. New kinds are covered as they are added.
#[test]
fn every_live_kind_settles_in_one_round() {
    // The picture, 3D model, PDF and SVG a kind can read, before and after the edit.
    let square = |x: u32| format!("v 0 0 0\nv {x} 0 0\nv {x} 1 0\nv 0 1 0\nf 1 2 3 4\n").into_bytes();
    let page = |word: &str| nodecraft_media::pdf_fixture::pdf(&[format!("BT /F1 12 Tf 20 150 Td ({word}) Tj ET").as_str()]);
    let drawing = |w: u32| format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="6"><rect width="4" height="6" fill="#aa44cc"/></svg>"##);
    let kinds: Vec<NodeDescriptor> = empty().kinds().descriptors().filter(|d| d.category == Category::Action).cloned().collect();
    // These need a GPU, which a test machine may not have. A run stamps every kind's result with
    // the same hash, so a recorded result stands in for theirs.
    let on_gpu = [nodecraft_nodes::shader::ID, nodecraft_nodes::mesh::PHOTO, nodecraft_nodes::mesh::VIEWS];
    let mut settled = 0;
    for kind in kinds.iter().filter(|kind| !kind.inputs.is_empty()) {
        let mut s = empty();
        for card in [FIRST, SECOND] {
            create(&mut s, card, &kind.id);
        }
        let mut sources = Vec::new();
        for (n, port) in node(&s, FIRST).inputs.clone().into_iter().enumerate() {
            let source = NodeId::from_bytes([90 + n as u8; 16]);
            let (source_kind, name, mime, before, after) = match port.port_type.modality {
                Modality::Text => ("source.text", "text", None, b"a, b".to_vec(), b"c, d, e".to_vec()),
                Modality::Image if kind.id == nodecraft_nodes::svg::RASTERIZE => {
                    ("source.image", "asset", Some("image/svg+xml"), drawing(8).into_bytes(), drawing(10).into_bytes())
                }
                Modality::Image => ("source.image", "asset", Some("image/png"), png(8, 6), png(10, 6)),
                Modality::Mesh => (nodecraft_nodes::mesh::SOURCE, "asset", Some("model/obj"), square(1), square(2)),
                Modality::Document => (nodecraft_nodes::document::SOURCE, "asset", Some("application/pdf"), page("Hello"), page("Bye")),
                Modality::Video => ("source.video", "asset", Some("video/mp4"), b"first".to_vec(), b"second".to_vec()),
                Modality::Audio => ("source.audio", "asset", Some("audio/wav"), b"first".to_vec(), b"second".to_vec()),
                other => panic!("{}: say what feeds a {other:?} input", kind.id),
            };
            let [before, after] = [before, after].map(|bytes| match mime {
                None => Value::Text(String::from_utf8(bytes).unwrap()),
                Some(mime) => {
                    let hash = s.import_asset(&bytes).unwrap();
                    Value::Media(AssetRef { hash, mime: mime.parse().unwrap(), meta: MediaMeta::default() })
                }
            });
            create(&mut s, source, source_kind);
            set(&mut s, source, name, &before);
            // As after a run of the whole selection, the source card has a result of its own.
            ran(&mut s, source, vec![before]);
            for card in [FIRST, SECOND] {
                wire(&mut s, (source, "out"), (card, &port.name));
            }
            sources.push((source, name, after));
        }
        if renders_video(&kind.id) {
            assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_none(), "{} runs only when asked", kind.id);
            continue;
        }
        let by_run = on_gpu.contains(&kind.id.as_str());
        let made = |s: &mut Session| {
            for card in [FIRST, SECOND] {
                let outputs = node(s, card).outputs.iter().map(|port| if port.port_type.many { Value::List(Vec::new()) } else { text("made") }).collect();
                ran(s, card, outputs);
            }
        };
        if by_run {
            made(&mut s)
        } else {
            assert!(rest(&mut s) >= 1, "{} runs live", kind.id)
        }
        for (source, name, after) in &sources {
            set(&mut s, *source, name, after);
        }
        assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_some(), "{} follows what it reads", kind.id);
        if by_run {
            made(&mut s)
        } else {
            assert!(settle(&mut s), "{}", kind.id)
        }
        assert!(pending(&s, CANVAS, &BTreeMap::new()).unwrap().is_none(), "{} is still pending after its round", kind.id);
        assert_eq!([FIRST, SECOND].map(|card| node(&s, card).history.len()), [2; 2], "{}", kind.id);
        settled += 1;
    }
    assert!(settled >= 25, "only {settled} kinds were checked");
}
