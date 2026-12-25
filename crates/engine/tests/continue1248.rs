//! `history.continue` (#1248): several chosen results go on at once, through a Batch that takes over
//! the wires of the result in use. Prices come from the normal quote; runs use the mock provider.
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_catalog::Catalog;
use nodecraft_engine::{
    Session,
    access::Access,
    commands::{Registry, Resources, Services},
    continue_cmds::{ORIGIN_CONFIG, holds, origin, values_of_item},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    provider_routing::ProviderRouting,
    run_cmds::RunCatalog,
    run_host::{RunHost, RunNotice},
};
use nodecraft_exec::{
    cost::{Budgets, UsageLog},
    driver::{Runtime, TaskFuture},
    scheduler::RetryPolicy,
};
use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Generation, ItemKey, Node, Port, Project};
use nodecraft_nodes::generation::{KIND as IMAGE_KIND, VIDEO_KIND};
use nodecraft_providers::mock::MockProvider;
use nodecraft_types::{AssetRef, Blake3, CanvasId, EdgeId, ErrorKind, GenerationId, ItemId, Modality, NodeId, PortType, ProjectId, Value};
use serde_json::{Value as Json, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([1; 16]);
/// Pictures: four results, the last in use.
const FOX: NodeId = NodeId::from_bytes([2; 16]);
/// A video from one picture.
const CLIP: NodeId = NodeId::from_bytes([3; 16]);
/// A picture from up to four references.
const BOARD: NodeId = NodeId::from_bytes([4; 16]);
/// A text card with two results.
const WRITER: NodeId = NodeId::from_bytes([5; 16]);
const NEW: NodeId = NodeId::from_bytes([0xaa; 16]);

fn n(byte: u8) -> NodeId {
    NodeId::from_bytes([byte; 16])
}

fn g(byte: u8) -> GenerationId {
    GenerationId::from_bytes([byte; 16])
}

fn catalog() -> Catalog {
    let model = |id: &str, remote: &str, price: &str, modes: &str| {
        format!(
            "[[model]]\nid = \"{id}\"\nprovider = \"mock\"\nprovider_model = \"{remote}\"\nlabel = \"{id}\"\ndescription = \"Public deterministic test fixture\"\n\
             quality = 1\nlatency_s = 0\npricing = {{ type = \"per_call\", price = \"{price} USD\" }}\n{modes}"
        )
    };
    let prompt = "{ role = \"prompt\", modality = \"text\", min = 1, max = 1, inline = true }";
    let mode = |id: &str, output: &str, more: &str| format!("[[model.modes]]\nid = \"{id}\"\noutput = \"{output}\"\ninputs = [{prompt}{more}]\n");
    let reference = ", { role = \"image_reference\", modality = \"image\", min = 1, max = 4 }";
    let frame = ", { role = \"first_frame\", modality = \"image\", min = 1, max = 1 }";
    Catalog::from_toml(
        &[
            model("fixture.painter", "mock-image", "0.01", &(mode("text-to-image", "image", "") + &mode("image-to-image", "image", reference))),
            model("fixture.clip", "mock-video", "0.05", &(mode("text-to-video", "video", "") + &mode("image-to-video", "video", frame))),
            model("fixture.writer", "mock-text", "0.02", &mode("text-to-text", "text", "")),
        ]
        .join("\n"),
    )
    .unwrap()
}

struct Threads(Instant);
impl Runtime for Threads {
    fn spawn(&self, task: TaskFuture<()>) {
        std::thread::spawn(move || futures::executor::block_on(task));
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        let (tx, rx) = futures::channel::oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            let _ = tx.send(());
        });
        Box::pin(async move {
            let _ = rx.await;
        })
    }
    fn now_ms(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

struct Fixture {
    s: Session,
    host: RunHost,
    mock: MockProvider,
}

fn png(shade: u8) -> Vec<u8> {
    nodecraft_media::encode_png(4, 4, &[shade; 4 * 4 * 4], &Default::default()).unwrap()
}

fn asset(bytes: &[u8], mime: &str) -> Value {
    let hash = Blake3::from_bytes(*blake3::hash(bytes).as_bytes());
    Value::Media(AssetRef { hash, mime: mime.parse().unwrap(), meta: Default::default() })
}

fn text(text: &str) -> Value {
    Value::Text(text.into())
}

fn port(name: &str, modality: Modality, many: bool) -> Port {
    Port { name: name.into(), port_type: PortType { modality, many } }
}

/// A card of no kind the app knows, holding `results`; the newest is in use.
fn made(id: NodeId, title: &str, outputs: Vec<Port>, results: Vec<(GenerationId, Vec<Value>)>) -> Node {
    let mut node = Node::new(id, "test.gen");
    node.title = title.into();
    node.outputs = outputs;
    node.active = results.last().map(|(id, _)| *id);
    node.history = results.into_iter().map(|(id, outputs)| Generation::new(id, outputs)).collect();
    node
}

fn fixture() -> Fixture {
    fixture_with(|_| Vec::new())
}

/// The same with more cards.
fn fixture_with(more: impl FnOnce(&nodecraft_nodes::Registry) -> Vec<Node>) -> Fixture {
    let mock = MockProvider::standard();
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([9; 16]), "Continue").unwrap();
    let card = |id, kind: &str, model: &str, title: &str| {
        let values = [("model".into(), text(model)), ("prompt".into(), text("A fox in the snow"))].into();
        let mut node = kinds.get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        node.title = title.into();
        node
    };
    let mut fox = card(FOX, IMAGE_KIND, "fixture.painter", "Fox");
    fox.history = (1..=4).map(|k| Generation::new(g(k), vec![Value::List(vec![asset(&png(k), "image/png")])])).collect();
    fox.active = Some(g(4));
    let writer =
        made(WRITER, "Writer", vec![port("out", Modality::Text, false)], vec![(g(0x51), vec![text("A fox asleep")]), (g(0x52), vec![text("A fox awake")])]);
    let nodes = [fox, card(CLIP, VIDEO_KIND, "fixture.clip", "Clip"), card(BOARD, IMAGE_KIND, "fixture.painter", "Board"), writer];
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    for node in nodes.into_iter().chain(more(&kinds)) {
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Budgets::default())),
        session: "continue".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let host = RunHost::new(Arc::new(Threads(Instant::now())), budget).with_retry(RetryPolicy { max_attempts: 1, ..Default::default() });
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(mock.clone())).unwrap();
    for card in [FOX, CLIP, BOARD] {
        routing.select(card, "mock", binding.target()).unwrap();
    }
    let mut s = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    s.set_provider_routing(routing).unwrap();
    host.install(&mut s);
    for shade in 1..=6 {
        s.import_asset(&png(shade)).unwrap();
    }
    Fixture { s, host, mock }
}

fn canvas(s: &Session) -> &Canvas {
    &s.document().canvases()[&C]
}

fn batch(kinds: &nodecraft_nodes::Registry, id: NodeId, modality: Modality, words: &str) -> Node {
    let mut node =
        kinds.get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(id, nodecraft_nodes::batch::config(modality), &Default::default()).unwrap();
    if modality == Modality::Text {
        node.params.insert("text".into(), text(words));
    }
    node
}

fn photo() -> Node {
    made(n(0x21), "Photo", vec![port("out", Modality::Image, false)], vec![(g(0x21), vec![asset(&png(5), "image/png")])])
}

fn wire(s: &mut Session, from: (NodeId, &str), to: (NodeId, &str), order: u32) -> EdgeId {
    let mut id = [0x30; 16];
    id[0] = u8::try_from(canvas(s).edges().len()).unwrap();
    let id = EdgeId::from_bytes(id);
    let edge = Edge { id, from: Endpoint { node: from.0, port: from.1.into() }, to: Endpoint { node: to.0, port: to.1.into() }, order };
    s.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    id
}

/// The wires into an input, by their order.
fn into(s: &Session, node: NodeId, port: &str) -> Vec<(NodeId, String, u32)> {
    let mut wires: Vec<_> =
        canvas(s).edges().values().filter(|e| e.to.node == node && e.to.port == port).map(|e| (e.from.node, e.from.port.clone(), e.order)).collect();
    wires.sort_by_key(|(_, _, order)| *order);
    wires
}

fn chosen(node: NodeId, generations: &[u8]) -> Vec<Json> {
    generations.iter().map(|k| json!({"node": node, "generation": g(*k)})).collect()
}

fn request(results: Vec<Json>) -> Json {
    json!({"canvas": C, "results": results, "id": NEW, "at": {"x": 1000, "y": 50}})
}

fn go(s: &mut Session, results: Vec<Json>) -> Json {
    s.dispatch("history.continue", &request(results)).unwrap()
}

fn refused(s: &mut Session, results: Vec<Json>, kind: ErrorKind, says: &str) {
    let (before, params) = (s.document().clone(), request(results));
    assert_eq!(s.enabled("history.continue", &params).unwrap_err().kind, kind);
    let error = s.dispatch("history.continue", &params).unwrap_err();
    assert_eq!(error.kind, kind, "{error:?}");
    assert!(error.message.contains(says), "{error:?}");
    assert_eq!(s.document(), &before, "nothing changed");
}

fn quote(s: &mut Session, nodes: &[NodeId]) -> Json {
    s.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": nodes})).unwrap()
}

/// The jobs and the price of running `node`, which must be known and allowed.
fn price(s: &mut Session, node: NodeId) -> (u64, u64) {
    let quoted = quote(s, &[node]);
    assert_eq!((&quoted["allowed"], &quoted["complete"]), (&json!(true), &json!(true)), "{quoted}");
    let step = quoted["steps"].as_array().unwrap().iter().find(|step| step["node"] == json!(node)).unwrap();
    (step["jobs"].as_u64().unwrap(), quoted["totals"]["USD"]["micros"].as_u64().unwrap())
}

#[test]
fn chosen_pictures_take_over_the_wire_and_the_next_card_runs_once_for_each() {
    let mut f = fixture();
    let old = wire(&mut f.s, (FOX, "out"), (CLIP, "first_frame"), 0);
    assert_eq!(price(&mut f.s, CLIP), (1, 50_000));
    let before = f.s.document().clone();
    let fox = canvas(&f.s).nodes()[&FOX].clone();

    let answer = go(&mut f.s, chosen(FOX, &[3, 1, 4]));
    assert_eq!(answer["batch"], json!(NEW));
    assert_eq!(answer["replaced"], json!([old]));
    assert_eq!(answer["kept"], json!([]));
    assert_eq!(answer["feeds"], json!([{"node": CLIP, "port": "first_frame", "takes": "each"}]));
    assert_eq!(canvas(&f.s).nodes()[&FOX], fox, "the card, its results and the one in use stay as they are");
    assert!(canvas(&f.s).nodes()[&CLIP].history.is_empty(), "nothing ran");
    assert!(f.mock.requests().is_empty());

    // The chosen results in their order, each titled after where it came from and remembering it.
    let sources: Vec<NodeId> = answer["sources"].as_array().unwrap().iter().map(|s| serde_json::from_value(s["id"].clone()).unwrap()).collect();
    let cards: Vec<&Node> = sources.iter().map(|id| &canvas(&f.s).nodes()[id]).collect();
    assert_eq!(cards.iter().map(|card| card.title.as_str()).collect::<Vec<_>>(), ["Fox · 3/4", "Fox · 1/4", "Fox · 4/4"]);
    assert_eq!(cards.iter().map(|card| origin(card).unwrap().generation).collect::<Vec<_>>(), [g(3), g(1), g(4)]);
    assert_eq!((origin(cards[0]).unwrap().port.as_deref(), origin(cards[0]).unwrap().item), (Some("out"), Some(0)));
    let (Value::Media(held), Value::Media(file)) = (&cards[0].params["asset"], asset(&png(3), "image/png")) else { panic!("files") };
    assert_eq!((held.hash, &held.mime, held.meta.width), (file.hash, &file.mime, Some(4)), "the same file, and what its header says");
    let places: Vec<_> = cards.iter().map(|card| (card.pos.x, card.pos.y)).collect();
    assert_eq!(places[..2], [(1000.0, 50.0), (1320.0, 50.0)]);
    assert_eq!(canvas(&f.s).nodes()[&NEW].title, "3 chosen pictures");
    assert_eq!(canvas(&f.s).nodes()[&NEW].pos.x, 1640.0, "the Batch goes right of them");
    assert_eq!(into(&f.s, NEW, "in").iter().map(|wire| wire.0).collect::<Vec<_>>(), sources);
    assert_eq!(into(&f.s, CLIP, "first_frame"), [(NEW, "item".into(), 0)], "only the Batch feeds it: no path is paid for twice");
    assert_eq!(price(&mut f.s, CLIP), (3, 150_000), "one job each, priced before anything runs");

    // One step back and forth, also once more was changed after it.
    let after = f.s.document().clone();
    f.s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(f.s.document(), &before);
    f.s.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(f.s.document(), &after);
    f.s.dispatch("node.move", &json!({"canvas": C, "id": NEW, "pos": {"x": 5, "y": 5}})).unwrap();
    f.s.dispatch("edge.disconnect", &json!({"canvas": C, "id": canvas(&f.s).edges().values().find(|e| e.to.node == CLIP).unwrap().id})).unwrap();
    for _ in 0..3 {
        f.s.dispatch("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(f.s.document(), &before);
}

#[test]
fn the_run_makes_what_the_price_said_from_the_pictures_chosen() {
    let mut f = fixture();
    wire(&mut f.s, (FOX, "out"), (CLIP, "first_frame"), 0);
    go(&mut f.s, chosen(FOX, &[2, 3]));
    let request = json!({"canvas": C, "mode": "selected", "nodes": [CLIP]});
    let quoted = f.s.dispatch("run.quote", &request).unwrap();
    let mut start = request;
    start["accept"] = json!({"token": quoted["token"], "partial": false, "unpriced_jobs": 0, "amounts": {"USD": 100_000}});
    f.s.dispatch("run.start", &start).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut notices = Vec::new();
    loop {
        notices.extend(f.host.pump(&mut f.s));
        if !f.host.is_busy() {
            break;
        }
        assert!(Instant::now() < deadline, "the run never finished: {notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. } | RunNotice::Refused { .. })), "{notices:?}");
    assert_eq!(f.mock.requests().len(), 2);
    let clip = &canvas(&f.s).nodes()[&CLIP];
    let [result] = clip.history.as_slice() else { panic!("one result: {:?}", clip.history) };
    assert_eq!(result.items.len(), 2, "a clip for each picture");
    assert!(canvas(&f.s).nodes()[&FOX].history.len() == 4);
    // Up to date: no card asks to be run again.
    let stale = f.s.dispatch("canvas.stale", &json!({"canvas": C})).unwrap();
    assert!(!stale.to_string().contains(&CLIP.to_string()), "{stale}");
}

#[test]
fn an_input_that_takes_several_gets_them_together_and_other_wires_stay_in_order() {
    let mut f = fixture_with(|_| vec![photo()]);
    wire(&mut f.s, (n(0x21), "out"), (BOARD, "image_reference"), 0);
    wire(&mut f.s, (FOX, "out"), (BOARD, "image_reference"), 1);
    wire(&mut f.s, (FOX, "out"), (CLIP, "first_frame"), 0);
    let answer = go(&mut f.s, chosen(FOX, &[1, 2]));
    assert_eq!(
        answer["feeds"],
        json!([{"node": CLIP, "port": "first_frame", "takes": "each"}, {"node": BOARD, "port": "image_reference", "takes": "together"}]),
        "both inputs get the Batch"
    );
    assert_eq!(into(&f.s, BOARD, "image_reference"), [(n(0x21), "out".into(), 0), (NEW, "item".into(), 1)]);
    assert_eq!(price(&mut f.s, BOARD), (1, 10_000), "all of them in one job");
    assert_eq!(price(&mut f.s, CLIP), (2, 100_000));
    // More than the model takes says so before anything is paid.
    f.s.dispatch("edit.undo", &json!({})).unwrap();
    go(&mut f.s, chosen(FOX, &[1, 2, 3, 4]));
    let quoted = quote(&mut f.s, &[BOARD]);
    assert_eq!(quoted["allowed"], json!(false), "{quoted}");
    assert!(!quoted["blocked"].as_array().unwrap().is_empty(), "{quoted}");
}

#[test]
fn one_result_needs_no_batch() {
    let mut f = fixture();
    wire(&mut f.s, (FOX, "out"), (CLIP, "first_frame"), 0);
    let answer = go(&mut f.s, chosen(FOX, &[2]));
    assert_eq!(answer["batch"], Json::Null);
    assert_eq!(into(&f.s, CLIP, "first_frame"), [(NEW, "out".into(), 0)]);
    assert_eq!(canvas(&f.s).nodes()[&NEW].kind, "source.image");
    assert_eq!(price(&mut f.s, CLIP), (1, 50_000));
}

#[test]
fn a_card_that_feeds_nothing_yet_gives_the_batch_to_wire_up() {
    let mut f = fixture();
    let answer = go(&mut f.s, chosen(FOX, &[1, 2]));
    assert_eq!((&answer["batch"], &answer["wired"], &answer["feeds"], &answer["replaced"]), (&json!(NEW), &json!([]), &json!([]), &json!([])));
    assert_eq!(into(&f.s, NEW, "in").len(), 2);
    wire(&mut f.s, (NEW, "item"), (CLIP, "first_frame"), 0);
    assert_eq!(price(&mut f.s, CLIP), (2, 100_000));
}

#[test]
fn an_input_that_already_gets_a_batch_joins_or_multiplies_as_batches_do() {
    // The card feeds a Batch: its chosen results join the others there. And another input of the
    // same card runs over a Batch of prompts: every pair is a job.
    let mut f = fixture_with(|kinds| vec![photo(), batch(kinds, n(0x22), Modality::Image, ""), batch(kinds, n(0x23), Modality::Text, "walks\nsleeps\nruns")]);
    wire(&mut f.s, (n(0x21), "out"), (n(0x22), "in"), 0);
    wire(&mut f.s, (FOX, "out"), (n(0x22), "in"), 1);
    wire(&mut f.s, (n(0x22), "item"), (CLIP, "first_frame"), 0);
    wire(&mut f.s, (n(0x23), "item"), (CLIP, "prompt"), 0);
    assert_eq!(price(&mut f.s, CLIP), (6, 300_000));
    let answer = go(&mut f.s, chosen(FOX, &[1, 2, 3]));
    assert_eq!(answer["wired"], json!([{"node": n(0x22), "port": "in"}]));
    assert_eq!(answer["feeds"], json!([{"node": CLIP, "port": "first_frame", "takes": "each"}]), "seen through the Batch");
    assert_eq!(price(&mut f.s, CLIP), (12, 600_000), "four pictures by three prompts");
}

#[test]
fn single_items_of_a_batch_and_whole_results_both_go_on() {
    let mut node = made(n(0x24), "", vec![port("out", Modality::Image, true)], Vec::new());
    let inner = |shades: &[u8]| Value::List(shades.iter().map(|k| asset(&png(*k), "image/png")).collect());
    let mut result = Generation::new(g(0x24), vec![Value::List(vec![inner(&[1, 2]), inner(&[3])])]);
    result.items = (1..=2).map(|k| vec![ItemKey { batch: n(0x29), item: ItemId::from_bytes([k; 16]) }]).collect();
    node.history = vec![result, Generation::new(g(0x25), vec![inner(&[4, 5])])];
    node.active = Some(g(0x25));
    let mut f = fixture_with(|_| vec![node]);
    let one = |item: usize| json!({"node": n(0x24), "generation": g(0x24), "port": "out", "item": item});
    let answer = go(&mut f.s, vec![one(2), one(0), json!({"node": n(0x24), "generation": g(0x25)})]);
    let held: Vec<Node> = answer["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| canvas(&f.s).nodes()[&serde_json::from_value::<NodeId>(s["id"].clone()).unwrap()].clone())
        .collect();
    assert_eq!(held.len(), 4);
    assert!(held.iter().zip([3, 1, 4, 5]).all(|(card, k)| holds(card, &asset(&png(k), "image/png"))), "{held:?}");
    let titles: Vec<Json> =
        answer["sources"].as_array().unwrap().iter().map(|s| json!(canvas(&f.s).nodes()[&serde_json::from_value(s["id"].clone()).unwrap()].title)).collect();
    assert_eq!(titles, ["test.gen · 1/2 · 3", "test.gen · 1/2 · 1", "test.gen · 2/2 · 1", "test.gen · 2/2 · 2"]);
    f.s.dispatch("edit.undo", &json!({})).unwrap();
    refused(&mut f.s, vec![one(3)], ErrorKind::NotFound, "no such item");
    refused(&mut f.s, vec![one(0), one(0)], ErrorKind::InvalidInput, "chosen twice");
    refused(&mut f.s, vec![json!({"node": n(0x24), "generation": g(0x24)}), one(0)], ErrorKind::InvalidInput, "chosen twice");
}

/// Every kind of result, from an output that isn't the first, into a card that only passes it on.
#[test]
fn each_kind_of_result_goes_on() {
    let wav = b"RIFF\x24\0\0\0WAVEfmt ".to_vec();
    let files: Vec<(Modality, &str, Vec<u8>, Vec<u8>)> = vec![
        (Modality::Image, "image/png", png(1), png(2)),
        (Modality::Audio, "audio/wav", wav.clone(), [wav, vec![1, 2]].concat()),
        (Modality::Video, "video/mp4", b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom".to_vec(), b"\0\0\0\x18ftypmp42\0\0\0\x01mp42isom".to_vec()),
        (Modality::Mesh, "model/gltf-binary", glb(1), glb(2)),
        (Modality::Document, "application/pdf", b"%PDF-1.4\n1".to_vec(), b"%PDF-1.4\n2".to_vec()),
    ];
    let values = files.into_iter().map(|(modality, mime, a, b)| (modality, asset(&a, mime), asset(&b, mime), vec![a, b]));
    let texts = (Modality::Text, text("one"), text("two"), Vec::new());
    for (modality, first, second, files) in values.chain([texts]) {
        let outputs = vec![port("seed", Modality::Style, false), port("made", modality, false)];
        let results = vec![(g(0x31), vec![text("-"), first.clone()]), (g(0x32), vec![text("-"), second.clone()])];
        let mut f = fixture_with(|kinds| {
            let config = nodecraft_nodes::router::config(modality);
            let router = kinds.get(nodecraft_nodes::router::ID).unwrap().instantiate_instance(n(0x32), config, &Default::default()).unwrap();
            vec![made(n(0x31), "Maker", outputs, results), router]
        });
        for file in &files {
            f.s.import_asset(file).unwrap_or_else(|error| panic!("{modality:?}: {error:?}"));
        }
        wire(&mut f.s, (n(0x31), "made"), (n(0x32), "in"), 0);
        let answer = go(&mut f.s, chosen(n(0x31), &[0x31, 0x32]));
        assert_eq!(into(&f.s, n(0x32), "in"), [(NEW, "item".into(), 0)], "{modality:?}: the output that feeds something is the one meant");
        let kept: Vec<Node> = into(&f.s, NEW, "in").iter().map(|wire| canvas(&f.s).nodes()[&wire.0].clone()).collect();
        assert_eq!(kept.len(), 2, "{modality:?}");
        assert!(holds(&kept[0], &first) && holds(&kept[1], &second), "{modality:?}: {kept:?}");
        assert!(!holds(&kept[0], &second) && !holds(&kept[1], &first), "{modality:?}: {kept:?}");
        assert_eq!(answer["kept"], json!([]));
    }
}

/// The smallest binary glTF, told apart by `n`.
fn glb(n: u8) -> Vec<u8> {
    let mut text = format!(r#"{{"asset":{{"version":"2.0","generator":"{n}"}}}}"#).into_bytes();
    while text.len() % 4 != 0 {
        text.push(b' ');
    }
    let mut out = b"glTF\x02\0\0\0".to_vec();
    out.extend(u32::try_from(20 + text.len()).unwrap().to_le_bytes());
    out.extend(u32::try_from(text.len()).unwrap().to_le_bytes());
    out.extend(b"JSON");
    out.extend(text);
    out
}

#[test]
fn wires_a_batch_cant_take_over_stay_and_are_named() {
    let mut f = fixture_with(|kinds| {
        let values = [("model".into(), text("fixture.painter")), ("prompt".into(), text("Another"))].into();
        let mut other = kinds.get(IMAGE_KIND).unwrap().instantiate_instance(n(0x42), Default::default(), &values).unwrap();
        other.title = "Other".into();
        other.history = vec![Generation::new(g(0x41), vec![Value::List(vec![asset(&png(5), "image/png")])])];
        other.active = Some(g(0x41));
        vec![other]
    });
    // Its prompt names the writer, and one text is all a name can stand for.
    let mentions = nodecraft_nodes::mention::token("Writer", WRITER);
    f.s.dispatch("node.param_set", &json!({"canvas": C, "id": BOARD, "name": "prompt", "value": {"type": "text", "value": format!("Paint {mentions}")}}))
        .unwrap();
    wire(&mut f.s, (WRITER, "out"), (CLIP, "prompt"), 0);
    let answer = go(&mut f.s, chosen(WRITER, &[0x51, 0x52]));
    assert_eq!(answer["feeds"], json!([{"node": CLIP, "port": "prompt", "takes": "each"}]));
    assert_eq!(answer["kept"][0]["node"], json!(BOARD), "{answer}");
    assert_eq!(price(&mut f.s, CLIP), (2, 100_000));
    f.s.dispatch("edit.undo", &json!({})).unwrap();

    // Results of two cards, one made from the other: the wire between them isn't part of going on.
    let between = wire(&mut f.s, (FOX, "out"), (BOARD, "image_reference"), 0);
    wire(&mut f.s, (FOX, "out"), (n(0x42), "image_reference"), 0);
    wire(&mut f.s, (n(0x42), "out"), (CLIP, "first_frame"), 0);
    let answer = go(&mut f.s, [chosen(FOX, &[1]), chosen(n(0x42), &[0x41])].concat());
    assert_eq!(answer["kept"], json!([{"node": n(0x42), "port": "image_reference", "reason": "it is one of the cards you go on from"}]));
    assert_eq!(answer["replaced"].as_array().unwrap().len(), 2);
    assert!(answer["replaced"].as_array().unwrap().contains(&json!(between)));
    assert_eq!(into(&f.s, CLIP, "first_frame"), [(NEW, "item".into(), 0)]);
    assert_eq!(price(&mut f.s, CLIP), (2, 100_000), "results of both cards");
}

/// A Technique card is a card like any other: it runs once for each result, with the price of what is in it.
#[test]
fn a_technique_card_takes_the_chosen_results_but_its_own_canvas_and_a_sheet_dont() {
    let mut f = fixture_with(|kinds| {
        let held = [("asset".into(), asset(&png(6), "image/png"))].into();
        let shots = [5, 6].map(|k| (g(0x20 + k), vec![asset(&png(k), "image/png")]));
        let photo = made(n(0x68), "Photo", vec![port("out", Modality::Image, false)], shots.into());
        vec![photo, kinds.get("source.image").unwrap().instantiate_instance(n(0x67), Default::default(), &held).unwrap()]
    });
    wire(&mut f.s, (n(0x67), "out"), (CLIP, "first_frame"), 0);
    let (version, sheet, used) = (CanvasId::from_bytes([0x61; 16]), CanvasId::from_bytes([0x62; 16]), n(0x63));
    let publish = json!({"canvas": C, "published": version, "seed": n(0x64), "technique": nodecraft_types::TechniqueId::from_bytes([0x65; 16]),
        "name": "Animate", "inputs": [{"node": n(0x67), "name": "Frame"}], "outputs": [{"node": CLIP, "name": "Film"}]});
    f.s.dispatch("technique.publish", &publish).unwrap();
    f.s.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": used, "pos": {"x": 900, "y": 0}})).unwrap();
    let port = canvas(&f.s).nodes()[&used].inputs[0].name.clone();
    let canvases = f.s.document().canvases();
    let inner = nodecraft_exec::technique::expand(canvases, &canvases[&C], f.s.kinds()).unwrap().inner;
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(f.mock.clone())).unwrap();
    for card in inner.keys().chain([&FOX, &CLIP, &BOARD]) {
        routing.select(*card, "mock", binding.target()).unwrap();
    }
    f.s.set_provider_routing(routing).unwrap();
    wire(&mut f.s, (n(0x68), "out"), (used, &port), 0);
    let answer = go(&mut f.s, chosen(n(0x68), &[0x25, 0x26]));
    assert_eq!(answer["feeds"][0]["node"], json!(used), "{answer}");
    assert_eq!(into(&f.s, used, &port), [(NEW, "item".into(), 0)]);
    let quoted = quote(&mut f.s, &[used]);
    assert_eq!((&quoted["allowed"], &quoted["totals"]["USD"]["micros"]), (&json!(true), &json!(100_000)), "{quoted}");

    f.s.dispatch("sheet.create", &json!({"canvas": sheet, "title": "Mugs"})).unwrap();
    for (place, says) in [(version, "a published technique can't change"), (sheet, "a sheet's rows feed no cards")] {
        let mut params = request(chosen(FOX, &[1]));
        params["canvas"] = json!(place);
        params["id"] = json!(n(0x66));
        let before = f.s.document().clone();
        let error = f.s.dispatch("history.continue", &params).unwrap_err();
        assert!(error.message.contains(says), "{error:?}");
        assert_eq!(f.s.document(), &before);
    }
}

#[test]
fn what_cant_go_on_is_refused_whole_and_says_why() {
    let many = |count: u8| Value::List((0..count).map(|k| text(&format!("line {k}"))).collect());
    let image = |results| made(n(0x61), "Lost", vec![port("out", Modality::Image, false)], results);
    let mut f = fixture_with(|_| {
        vec![
            image(vec![
                (g(0x61), vec![asset(&png(1), "image/png")]),
                (g(0x62), vec![asset(&png(77), "image/png")]),
                (g(0x66), vec![asset(b"film", "video/mp4")]),
            ]),
            made(n(0x63), "Ink", vec![port("style", Modality::Style, false)], vec![(g(0x63), vec![asset(b"style", "application/octet-stream")])]),
            made(n(0x64), "Lines", vec![port("out", Modality::Text, true)], vec![(g(0x64), vec![many(33)]), (g(0x65), vec![many(32)])]),
        ]
    });
    wire(&mut f.s, (FOX, "out"), (CLIP, "first_frame"), 0);
    refused(&mut f.s, Vec::new(), ErrorKind::InvalidInput, "at least one");
    refused(&mut f.s, chosen(FOX, &[1, 9]), ErrorKind::NotFound, "no such result");
    refused(&mut f.s, chosen(n(0x77), &[1]), ErrorKind::NotFound, "not on this canvas");
    refused(&mut f.s, chosen(FOX, &[1, 1]), ErrorKind::InvalidInput, "chosen twice");
    refused(&mut f.s, [chosen(FOX, &[1]), chosen(WRITER, &[0x51])].concat(), ErrorKind::InvalidInput, "pictures and texts");
    // A file that isn't here: gone, or not fetched yet from the person who has it.
    refused(&mut f.s, chosen(n(0x61), &[0x61, 0x62]), ErrorKind::NotFound, "“Lost · 2/3” is missing");
    refused(&mut f.s, chosen(n(0x61), &[0x61, 0x66]), ErrorKind::InvalidInput, "“Lost · 3/3” holds videos, but its card gives pictures now");
    refused(&mut f.s, chosen(n(0x63), &[0x63]), ErrorKind::Unsupported, "style");
    // At most 32 values, however they are named.
    refused(&mut f.s, chosen(n(0x64), &[0x64]), ErrorKind::InvalidInput, "at most 32");
    refused(&mut f.s, (0..33).map(|k| json!({"node": n(0x64), "generation": g(0x64), "item": k})).collect(), ErrorKind::InvalidInput, "");
    go(&mut f.s, chosen(n(0x64), &[0x65]));
    // The same new id again.
    refused(&mut f.s, chosen(FOX, &[1, 2]), ErrorKind::Conflict, "already taken");
    f.s.dispatch("edit.undo", &json!({})).unwrap();
    for (key, value) in [("at", json!({"x": 1e30, "y": 0})), ("at", json!({"x": 9_999_999, "y": 0})), ("step", json!(0))] {
        let mut params = request(chosen(FOX, &[1, 2]));
        params[key] = value;
        assert_eq!(f.s.dispatch("history.continue", &params).unwrap_err().kind, ErrorKind::InvalidInput, "{params}");
    }
    // Someone who may only look can't, and is told so.
    f.s.set_access(Access::new(nodecraft_sync::Role::View, None).unwrap());
    assert!(f.s.enabled("history.continue", &request(chosen(FOX, &[1, 2]))).is_err());
    assert!(f.s.dispatch("history.continue", &request(chosen(FOX, &[1, 2]))).is_err());
}

/// A card set to make several variations can't run over a list: its price says so, and nothing is
/// bought meanwhile.
#[test]
fn a_card_that_makes_variations_says_what_to_change_before_it_runs() {
    let mut f = fixture();
    wire(&mut f.s, (FOX, "out"), (CLIP, "first_frame"), 0);
    f.s.dispatch("node.variations_set", &json!({"canvas": C, "id": CLIP, "count": 3})).unwrap();
    go(&mut f.s, chosen(FOX, &[1, 2]));
    let quoted = quote(&mut f.s, &[CLIP]);
    assert_eq!(quoted["allowed"], json!(false));
    assert!(quoted["blocked"].to_string().contains("set its variations to 1"), "{quoted}");
}

#[test]
fn a_recorded_origin_that_was_tampered_with_reads_as_none() {
    let mut node = Node::new(NEW, "source.image");
    assert_eq!(origin(&node), None);
    for value in [text("{"), text("{\"node\":3}"), Value::Bool(true)] {
        node.config.insert(ORIGIN_CONFIG.into(), value);
        assert_eq!(origin(&node), None);
    }
}

/// Any item of a large batch can be gone on with, and all of what it made (Batch items ticks them).
#[test]
fn values_of_an_item_are_found_wherever_it_is_in_a_large_batch() {
    let item = |k: usize| ItemKey { batch: n(0x29), item: ItemId::from_bytes([u8::try_from(k).unwrap(); 16]) };
    let maker = |per_item: usize| {
        let mut node = made(n(0x24), "Maker", vec![port("out", Modality::Text, per_item != 1)], Vec::new());
        let words = |k: usize| text(&format!("line {k}"));
        let lists = (0..50).map(|k| match per_item {
            1 => words(k),
            // One that failed made nothing.
            _ if k == 7 => Value::List(Vec::new()),
            _ => Value::List((0..per_item).map(|v| words(k * per_item + v)).collect()),
        });
        let mut result = Generation::new(g(0x24), vec![Value::List(lists.collect())]);
        result.items = (0..50).map(|k| vec![item(k)]).collect();
        node.active = Some(result.id);
        node.history = vec![result];
        node
    };
    let places = |node: &Node, item: usize| values_of_item(node, &node.history[0], "out", item).iter().map(|v| v.item.unwrap()).collect::<Vec<_>>();
    let single = maker(1);
    assert_eq!((places(&single, 0), places(&single, 40), places(&single, 49), places(&single, 50)), (vec![0], vec![40], vec![49], vec![]));
    let several = maker(4);
    assert_eq!((places(&several, 6), places(&several, 7), places(&several, 8)), (vec![24, 25, 26, 27], vec![], vec![28, 29, 30, 31]));
    assert_eq!(places(&several, 40), [156, 157, 158, 159]);
    assert_eq!(places(&maker(40), 1).len(), 33, "no more than one past what can go on");
    for (node, item, line) in [(single, 40, 40), (several, 40, 160)] {
        let picks = values_of_item(&node, &node.history[0], "out", item);
        let mut f = fixture_with(|_| vec![node]);
        let answer = go(&mut f.s, picks.iter().map(|pick| json!(pick)).collect());
        let first = serde_json::from_value::<NodeId>(answer["sources"][0]["id"].clone()).unwrap();
        assert_eq!(canvas(&f.s).nodes()[&first].params["text"], text(&format!("line {line}")));
    }
}

fn film(n: u8) -> Vec<u8> {
    [b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom".as_slice(), &[n]].concat()
}

/// Two video cards and a Timeline: takes 1 to 3 of the first, the third in use, and take 4 of the second.
/// Take 1 is result 0x81, and so on.
fn cut() -> Fixture {
    const CUT: NodeId = NodeId::from_bytes([0x73; 16]);
    let mut f = fixture_with(|kinds| {
        let takes = |id, results: &[u8]| {
            let results = results.iter().map(|k| (g(0x80 + *k), vec![asset(&film(*k), "video/mp4")])).collect();
            made(id, "Take", vec![port("out", Modality::Video, false)], results)
        };
        vec![
            takes(n(0x71), &[1, 2, 3]),
            takes(n(0x72), &[4]),
            kinds.get("video.timeline").unwrap().instantiate_instance(CUT, Default::default(), &Default::default()).unwrap(),
        ]
    });
    for k in 1..=4 {
        f.s.import_asset(&film(k)).unwrap();
    }
    f
}

/// A Timeline's clips: the file each shows, where it starts in it, and its fade.
fn clips(s: &mut Session) -> Vec<(Json, u64, u64)> {
    let listed = s.dispatch("timeline.list", &json!({"canvas": C, "id": n(0x73)})).unwrap();
    let file = |hash: &Json| (1..=4u8).find(|k| json!(blake3::hash(&film(*k)).to_hex().as_str()) == *hash);
    let clip = |clip: &Json| (json!(file(&clip["source_hash"])), clip["in_us"].as_u64().unwrap(), clip["fade_in_us"].as_u64().unwrap());
    listed["clips"].as_array().unwrap().iter().map(clip).collect()
}

/// Trims the first card's clip, splits it and puts the second card's between.
fn edit(s: &mut Session, origins: [(NodeId, u32); 2]) {
    let clip = |id: &str, (origin, nth): (NodeId, u32), from: u64| json!({"id": id, "origin": origin, "nth": nth, "in_us": from, "out_us": from + 500_000, "fade_in_us": from / 10});
    let clips = [clip("a", origins[0], 1_000_000), clip("b", origins[1], 0), clip("c", origins[0], 2_000_000)];
    s.dispatch("node.timeline_set", &json!({"canvas": C, "id": n(0x73), "clips": clips})).unwrap();
}

#[test]
fn a_timeline_keeps_its_cuts_with_a_chosen_take_in_the_place_of_the_one_in_use() {
    let (scene, other, cutting) = (n(0x71), n(0x72), n(0x73));
    let edited = |takes: [u8; 2]| {
        let [a, b] = takes.map(|k| json!(k));
        vec![(a.clone(), 1_000_000, 100_000), (b, 0, 0), (a, 2_000_000, 200_000)]
    };
    let mut f = cut();
    wire(&mut f.s, (scene, "out"), (cutting, "clips"), 0);
    wire(&mut f.s, (other, "out"), (cutting, "clips"), 1);
    edit(&mut f.s, [(scene, 0), (other, 0)]);
    assert_eq!(clips(&mut f.s), edited([3, 4]));
    let before = f.s.document().clone();

    // The first chosen take has its place in the edit; the second comes last, whole.
    let answer = go(&mut f.s, chosen(scene, &[0x82, 0x81]));
    assert_eq!(answer["edits"], json!([{"node": cutting, "port": "clips", "edits": "moved"}]));
    assert_eq!(clips(&mut f.s), [edited([2, 4]), vec![(json!(1), 0, 0)]].concat());
    f.s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(f.s.document(), &before, "one step");

    // One result, without a Batch.
    let answer = go(&mut f.s, chosen(scene, &[0x81]));
    assert_eq!((&answer["batch"], &answer["edits"][0]["edits"]), (&Json::Null, &json!("moved")));
    assert_eq!(clips(&mut f.s), edited([1, 4]));
    f.s.dispatch("edit.undo", &json!({})).unwrap();

    // The take the cuts were made for keeps them where it is chosen too.
    go(&mut f.s, chosen(scene, &[0x81, 0x83]));
    assert_eq!(clips(&mut f.s), [edited([3, 4]), vec![(json!(1), 0, 0)]].concat());
    f.s.dispatch("edit.undo", &json!({})).unwrap();

    // Of two cards, each clip goes on with a take of its own card, whatever the order.
    let answer = go(&mut f.s, [chosen(other, &[0x84]), chosen(scene, &[0x81])].concat());
    assert_eq!(answer["edits"], json!([{"node": cutting, "port": "clips", "edits": "moved"}]));
    assert_eq!(clips(&mut f.s), edited([1, 4]));
}

/// The clips name places in a Batch then, which move when more is wired into it.
#[test]
fn a_timeline_behind_a_batch_keeps_each_clip_with_its_file() {
    let (scene, other, cutting, through) = (n(0x71), n(0x72), n(0x73), n(0x74));
    let mut f = cut();
    let node = batch(f.s.kinds(), through, Modality::Video, "");
    f.s.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
    wire(&mut f.s, (scene, "out"), (through, "in"), 0);
    wire(&mut f.s, (other, "out"), (through, "in"), 1);
    wire(&mut f.s, (through, "item"), (cutting, "clips"), 0);
    edit(&mut f.s, [(through, 0), (through, 1)]);
    let shows = |f: &mut Fixture| clips(&mut f.s).into_iter().map(|clip| clip.0).collect::<Vec<_>>();
    assert_eq!(shows(&mut f), [3, 4, 3].map(|k| json!(k)), "the editor sees a Batch's items");
    go(&mut f.s, chosen(scene, &[0x81, 0x82]));
    assert_eq!(shows(&mut f), [1, 4, 1, 2].map(|k| json!(k)), "what comes after them moved up a place");
}

/// Puts a Reverse card, `id`, which is bypassed, between `from` and an input.
fn past_reverse(f: &mut Fixture, id: NodeId, from: (NodeId, &str), to: (NodeId, &str)) {
    f.s.dispatch("node.create", &json!({"canvas": C, "id": id, "kind": "video.reverse", "pos": {"x": 0, "y": 0}})).unwrap();
    wire(&mut f.s, from, (id, "video"), 0);
    wire(&mut f.s, (id, "out"), to, 0);
    f.s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [id], "bypassed": true})).unwrap();
}

/// Past a bypassed card the clips count as that card's, and go on with what is chosen all the same.
#[test]
fn a_timeline_behind_a_bypassed_card_goes_on_with_the_chosen_takes() {
    let (scene, other, cutting, reverse) = (n(0x71), n(0x72), n(0x73), n(0x77));
    let mut f = cut();
    past_reverse(&mut f, reverse, (scene, "out"), (cutting, "clips"));
    wire(&mut f.s, (other, "out"), (cutting, "clips"), 1);
    edit(&mut f.s, [(reverse, 0), (other, 0)]);
    let shows = |f: &mut Fixture| clips(&mut f.s).into_iter().map(|clip| clip.0).collect::<Vec<_>>();
    assert_eq!(shows(&mut f), [3, 4, 3].map(|k| json!(k)));
    let before = clips(&mut f.s);
    // The one that is chosen takes the place; the take the cuts were made for keeps them.
    for (picks, wanted) in [(vec![0x82, 0x81], vec![2, 4, 2, 1]), (vec![0x81, 0x83], vec![3, 4, 3, 1]), (vec![0x81], vec![1, 4, 1])] {
        let answer = go(&mut f.s, chosen(scene, &picks));
        assert_eq!(answer["feeds"], json!([{"node": cutting, "port": "clips", "takes": "together"}]), "{answer}");
        assert_eq!(answer["wired"], json!([{"node": reverse, "port": "video"}]));
        assert_eq!(shows(&mut f), wanted.iter().map(|k| json!(k)).collect::<Vec<_>>(), "{picks:?}");
        assert!(clips(&mut f.s).iter().zip(&before).all(|(now, was)| (now.1, now.2) == (was.1, was.2)), "the cuts stay");
        f.s.dispatch("edit.undo", &json!({})).unwrap();
        assert_eq!(clips(&mut f.s), before);
    }
    // From the bypassed card itself: its own result goes into its wires, with the cuts made on what it passed on.
    let own = Generation::new(g(0x77), vec![asset(&film(1), "video/mp4")]);
    f.s.dispatch("run.record", &json!({"canvas": C, "results": [{"node": reverse, "generation": own}]})).unwrap();
    assert_eq!(shows(&mut f), [3, 4, 3].map(|k| json!(k)), "it still passes on what comes in");
    assert_eq!(go(&mut f.s, chosen(reverse, &[0x77]))["edits"], json!([{"node": cutting, "port": "clips", "edits": "moved"}]));
    assert_eq!(shows(&mut f), [1, 4, 1].map(|k| json!(k)));
    assert_eq!(clips(&mut f.s).iter().map(|clip| (clip.1, clip.2)).collect::<Vec<_>>(), before.iter().map(|clip| (clip.1, clip.2)).collect::<Vec<_>>());
}

/// A Timeline that is bypassed itself keeps its cuts, for when it is back, and is no card the takes go into.
#[test]
fn a_bypassed_timeline_keeps_its_cuts_with_the_chosen_take() {
    let (scene, cutting) = (n(0x71), n(0x73));
    let mut f = cut();
    wire(&mut f.s, (scene, "out"), (cutting, "clips"), 0);
    edit(&mut f.s, [(scene, 0), (scene, 0)]);
    let cuts = clips(&mut f.s);
    f.s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [cutting], "bypassed": true})).unwrap();
    let answer = go(&mut f.s, chosen(scene, &[0x81]));
    assert_eq!((&answer["feeds"], &answer["edits"][0]["edits"]), (&json!([]), &json!("moved")), "{answer}");
    f.s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [cutting], "bypassed": false})).unwrap();
    assert_eq!(clips(&mut f.s), cuts.into_iter().map(|clip| (json!(1), clip.1, clip.2)).collect::<Vec<_>>());
}

/// A Batch that can't be read is one behind a bypassed card too.
#[test]
fn clips_of_an_unreadable_batch_past_a_bypassed_card_are_named_not_moved() {
    let (scene, other, cutting, through, reverse) = (n(0x71), n(0x72), n(0x73), n(0x74), n(0x77));
    let mut f = cut();
    let node = batch(f.s.kinds(), through, Modality::Video, "");
    f.s.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
    wire(&mut f.s, (scene, "out"), (through, "in"), 0);
    wire(&mut f.s, (other, "out"), (through, "in"), 1);
    past_reverse(&mut f, reverse, (through, "item"), (cutting, "clips"));
    edit(&mut f.s, [(reverse, 0), (reverse, 1)]);
    let readable = clips(&mut f.s);
    assert_eq!(readable.iter().map(|clip| clip.0.clone()).collect::<Vec<_>>(), [3, 4, 3].map(|k| json!(k)), "a Batch's items, past the bypassed card");
    f.s.dispatch("history.clear", &json!({"canvas": C, "id": other})).unwrap();
    let cuts = canvas(&f.s).nodes()[&cutting].clone();
    let answer = go(&mut f.s, chosen(scene, &[0x81, 0x82]));
    assert_eq!(answer["edits"], json!([{"node": cutting, "port": "clips", "edits": "unfollowed"}]));
    assert_eq!(canvas(&f.s).nodes()[&cutting], cuts);
}

/// While another card in the Batch has no result, nobody can say which clip shows what (#1248).
#[test]
fn clips_behind_a_batch_that_cant_be_read_are_named_not_moved() {
    let (scene, other, cutting, through) = (n(0x71), n(0x72), n(0x73), n(0x74));
    let mut f = cut();
    let node = batch(f.s.kinds(), through, Modality::Video, "");
    f.s.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
    wire(&mut f.s, (scene, "out"), (through, "in"), 0);
    wire(&mut f.s, (other, "out"), (through, "in"), 1);
    wire(&mut f.s, (through, "item"), (cutting, "clips"), 0);
    edit(&mut f.s, [(through, 0), (through, 1)]);
    f.s.dispatch("history.clear", &json!({"canvas": C, "id": other})).unwrap();
    let cuts = canvas(&f.s).nodes()[&cutting].clone();
    let answer = go(&mut f.s, chosen(scene, &[0x81, 0x82]));
    assert_eq!(answer["edits"], json!([{"node": cutting, "port": "clips", "edits": "unfollowed"}]));
    assert_eq!(canvas(&f.s).nodes()[&cutting], cuts);
    f.s.dispatch("edit.undo", &json!({})).unwrap();

    // Clips nobody made have nothing to follow, and neither have those that come from another card.
    f.s.dispatch("node.timeline_set", &json!({"canvas": C, "id": cutting, "clips": []})).unwrap();
    assert_eq!(go(&mut f.s, chosen(scene, &[0x81, 0x82]))["edits"], json!([]));
    f.s.dispatch("edit.undo", &json!({})).unwrap();
    wire(&mut f.s, (scene, "out"), (cutting, "clips"), 1);
    edit(&mut f.s, [(scene, 0), (scene, 0)]);
    assert_eq!(go(&mut f.s, chosen(scene, &[0x81]))["edits"][0]["edits"], "moved");
}

#[test]
fn layers_of_what_wasnt_chosen_are_named_and_layers_keep_their_look() {
    let (sheet, editor) = (n(0x75), n(0x76));
    let mut f = fixture_with(|kinds| {
        let result = |k: u8, shades: [u8; 2]| (g(0x80 + k), vec![Value::List(shades.map(|shade| asset(&png(shade), "image/png")).into())]);
        vec![
            made(sheet, "Pair", vec![port("out", Modality::Image, true)], vec![result(1, [1, 2]), result(2, [3, 4])]),
            photo(),
            kinds.get("image.layers").unwrap().instantiate_instance(editor, Default::default(), &Default::default()).unwrap(),
        ]
    });
    wire(&mut f.s, (sheet, "out"), (editor, "layers"), 0);
    wire(&mut f.s, (n(0x21), "out"), (editor, "layers"), 1);
    let layer = |id: &str, origin: NodeId, nth: u32, x: u32| {
        let content = json!({"kind": "source", "origin": origin, "nth": nth, "fit": true});
        json!({"id": id, "name": id, "x": x, "y": 50, "width": 80, "height": 90, "opacity": 0.5, "content": content})
    };
    let layers = json!([layer("photo", n(0x21), 0, 10), layer("left", sheet, 0, 20), layer("right", sheet, 1, 30)]);
    f.s.dispatch("node.layers_set", &json!({"canvas": C, "id": editor, "layers": layers})).unwrap();
    let list = |f: &mut Fixture| {
        let listed = f.s.dispatch("layers.list", &json!({"canvas": C, "id": editor})).unwrap();
        let place =
            |layer: &Json| (layer["x"].as_f64().unwrap(), layer["opacity"].as_f64(), layer["content"]["origin"].clone(), layer["content"]["nth"].clone());
        listed["layers"].as_array().unwrap().iter().map(place).collect::<Vec<_>>()
    };
    let before = list(&mut f);
    let one = |item: usize| json!({"node": sheet, "generation": g(0x81), "item": item});
    // Both pictures of the other result: each layer takes the one in its place.
    let answer = go(&mut f.s, vec![one(0), one(1)]);
    assert_eq!(answer["edits"], json!([{"node": editor, "port": "layers", "edits": "moved"}]));
    let batch = |nth: u32, x: f64| (x, Some(0.5), json!(NEW), json!(nth));
    assert_eq!(list(&mut f), [before[0].clone(), batch(0, 20.0), batch(1, 30.0)]);
    f.s.dispatch("edit.undo", &json!({})).unwrap();
    // One of them: the other layer has nothing to show, and the answer says so.
    let answer = go(&mut f.s, vec![one(1)]);
    assert_eq!(answer["edits"], json!([{"node": editor, "port": "layers", "edits": "moved"}, {"node": editor, "port": "layers", "edits": "left"}]));
    assert_eq!(list(&mut f), [before[0].clone(), batch(0, 20.0), before[2].clone()]);
    f.s.dispatch("edit.undo", &json!({})).unwrap();
    // An editor nobody changed has nothing to keep.
    f.s.dispatch("node.layers_set", &json!({"canvas": C, "id": editor, "layers": []})).unwrap();
    assert_eq!(go(&mut f.s, vec![one(1)])["edits"], json!([]));
}

#[path = "continue1248/limits.rs"]
mod limits;
#[path = "continue1248/media.rs"]
mod media;
