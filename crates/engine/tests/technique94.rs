//! A placed technique (#94) runs end to end: quoted on the technique node, its version's
//! nodes inlined and driven through the run host and the mock provider, and only the technique
//! node's result recorded. No live calls.
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_catalog::Catalog;
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources, Services},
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
use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Project};
use nodecraft_nodes::generation::TEXT_KIND;
use nodecraft_providers::mock::{MockModel, MockOutput, MockProvider};
use nodecraft_types::{CanvasId, EdgeId, NodeId, ProjectId, TechniqueId, Value};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([40; 16]);
const WRITER: NodeId = NodeId::from_bytes([1; 16]);
const SOURCE: NodeId = NodeId::from_bytes([2; 16]);
const VERSION: CanvasId = CanvasId::from_bytes([42; 16]);
const PLACED: NodeId = NodeId::from_bytes([5; 16]);
const MOON: NodeId = NodeId::from_bytes([6; 16]);
const MODEL: &str = "fixture.writer";
const INNER_BATCH: NodeId = NodeId::from_bytes([14; 16]);

fn catalog() -> Catalog {
    Catalog::from_toml(&format!(
        r#"[[model]]
id = "{MODEL}"
provider = "mock"
provider_model = "mock-text"
label = "Fixture writer"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = {{ type = "per_call", price = "0.01 USD" }}
[[model.modes]]
id = "text-to-text"
output = "text"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
"#
    ))
    .unwrap()
}

/// Each task on its own thread; sleeps on a timer thread. Real concurrency, like the app's.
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
    session: Session,
    host: RunHost,
    mock: MockProvider,
}

/// Source → writer on C, published as a technique (Subject in, Answer out), placed on C again and
/// fed by its own source asking about the moon.
fn fixture() -> Fixture {
    fixture_with(MockProvider::standard())
}

fn fixture_with(mock: MockProvider) -> Fixture {
    fixture_built(mock, None)
}

/// The fixture, with a batch of `inner_batch` (one item per line) between the source and the
/// writer when the technique is published, so the batch is one of the version's nodes.
fn fixture_built(mock: MockProvider, inner_batch: Option<&str>) -> Fixture {
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([41; 16]), "Technique run").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let writer = kinds.get(TEXT_KIND).unwrap().instantiate_instance(WRITER, Default::default(), &[("model".into(), Value::Text(MODEL.into()))].into()).unwrap();
    Change::AddNode { canvas: C, node: writer }.apply(&mut project).unwrap();
    for (id, text) in [(SOURCE, "Describe the sea"), (MOON, "Describe the moon")] {
        let source =
            kinds.get("source.text").unwrap().instantiate_instance(id, Default::default(), &[("text".into(), Value::Text(text.into()))].into()).unwrap();
        Change::AddNode { canvas: C, node: source }.apply(&mut project).unwrap();
    }
    let wire = |id: u8, from: (NodeId, &str), to: (NodeId, &str)| Edge {
        id: EdgeId::from_bytes([id; 16]),
        from: Endpoint { node: from.0, port: from.1.into() },
        to: Endpoint { node: to.0, port: to.1.into() },
        order: 0,
    };
    let edges = match inner_batch {
        None => vec![wire(3, (SOURCE, "out"), (WRITER, "prompt"))],
        Some(items) => {
            let mut batch = kinds.get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(INNER_BATCH, Default::default(), &Default::default()).unwrap();
            batch.params.insert("text".into(), Value::Text(items.into()));
            Change::AddNode { canvas: C, node: batch }.apply(&mut project).unwrap();
            vec![wire(3, (SOURCE, "out"), (INNER_BATCH, "in")), wire(4, (INNER_BATCH, "item"), (WRITER, "prompt"))]
        }
    };
    for edge in edges {
        Change::Connect { canvas: C, edge }.apply(&mut project).unwrap();
    }
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Budgets::default())),
        session: "technique-run".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let host = RunHost::new(Arc::new(Threads(Instant::now())), budget).with_retry(RetryPolicy { max_attempts: 1, ..Default::default() });
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing(&mock, &[WRITER])).unwrap();
    host.install(&mut session);
    let publish = json!({"canvas": C, "published": VERSION, "seed": NodeId::from_bytes([7; 16]), "technique": TechniqueId::from_bytes([8; 16]), "name": "Describe",
        "inputs": [{"node": SOURCE, "name": "Subject"}], "outputs": [{"node": WRITER, "name": "Answer"}]});
    session.dispatch("technique.publish", &publish).unwrap();
    session.dispatch("technique.place", &json!({"canvas": C, "version": VERSION, "id": PLACED, "pos": {"x": 400.0, "y": 0.0}})).unwrap();
    let edge = json!({"id": EdgeId::from_bytes([9; 16]), "from": {"node": MOON, "port": "out"}, "to": {"node": PLACED, "port": "subject"}, "order": 0});
    session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    // Routes are per node, so a host routes the nodes inlined for the technique node too.
    let canvas = session.document().canvases().get(&C).unwrap();
    let expanded = nodecraft_exec::technique::expand(session.document().canvases(), canvas, session.kinds()).unwrap();
    let inner: Vec<NodeId> = expanded.inner.keys().copied().collect();
    assert_eq!(inner.len(), if inner_batch.is_some() { 3 } else { 2 }, "the version's source, batch and writer");
    session.set_provider_routing(routing(&mock, &[[WRITER].as_slice(), &inner].concat())).unwrap();
    Fixture { session, host, mock }
}

fn routing(mock: &MockProvider, nodes: &[NodeId]) -> ProviderRouting {
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(mock.clone())).unwrap();
    for node in nodes {
        routing.select(*node, "mock", binding.target()).unwrap();
    }
    routing
}

fn drive(f: &mut Fixture) -> Vec<RunNotice> {
    let mut notices = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        notices.extend(f.host.pump(&mut f.session));
        if !f.host.is_busy() {
            return notices;
        }
        assert!(Instant::now() < deadline, "the run never finished: {notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn node(s: &Session, id: NodeId) -> nodecraft_graph::Node {
    s.document().canvases().get(&C).unwrap().nodes().get(&id).unwrap().clone()
}

/// What `history.settings` says about the technique node's last result (#1232).
fn details(f: &Fixture) -> nodecraft_engine::result_settings::Details {
    let generation = node(&f.session, PLACED).history.last().unwrap().id;
    f.session.result_settings(nodecraft_engine::result_settings::Recorded { canvas: C, id: PLACED, generation, call: 0 }).unwrap()
}

#[test]
fn a_draft_is_priced_before_it_is_published_and_nothing_is_sent() {
    let mut f = fixture();
    let suggested = f.session.dispatch("technique.draft", &json!({"canvas": C, "nodes": [WRITER]})).unwrap();
    assert_eq!(suggested["draft"]["inputs"][0]["node"], json!(SOURCE));
    assert_eq!(suggested["draft"]["params"], json!([]), "its prompt comes in through the wire");
    let checked = f.session.dispatch("technique.check", &suggested["draft"]).unwrap();
    assert_eq!((checked["ok"].clone(), checked["jobs"].clone()), (json!(true), json!(1)), "{checked}");
    assert_eq!(checked["price"]["totals"]["USD"]["micros"], json!(10_000), "{checked}");
    assert_eq!((checked["price"]["complete"].clone(), checked["price"]["up_to"].clone()), (json!(true), json!(false)));
    // With nothing wired in, the prompt typed on the card is what changes from use to use.
    f.session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([3; 16])})).unwrap();
    let alone = f.session.dispatch("technique.draft", &json!({"canvas": C, "nodes": [WRITER]})).unwrap();
    assert_eq!((alone["draft"]["params"][0]["param"].clone(), alone["draft"]["inputs"].clone()), (json!("prompt"), json!([])), "{alone}");
    assert_eq!(alone["draft"]["name"], json!("Text Technique"));
    assert!(f.mock.requests().is_empty(), "checking asks no provider");
}

#[test]
fn a_placed_technique_runs_its_version_and_records_only_its_own_result() {
    let mut f = fixture();
    let request = json!({"canvas": C, "mode": "with_upstream", "nodes": [PLACED]});
    let q = f.session.dispatch("run.quote", &request).unwrap();
    assert_eq!(q["allowed"], true, "{q}");
    assert_eq!(q["totals"]["USD"]["micros"], json!(10_000), "one paid call inside: {q}");
    let priced: Vec<NodeId> = q["steps"].as_array().unwrap().iter().map(|step| serde_json::from_value(step["node"].clone()).unwrap()).collect();
    assert!(priced.iter().all(|id| [MOON, PLACED].contains(id)), "inner steps are priced on the technique node: {q}");
    assert!(priced.contains(&PLACED));
    let amounts: serde_json::Map<_, _> = q["totals"].as_object().unwrap().iter().map(|(currency, total)| (currency.clone(), total["micros"].clone())).collect();
    let mut start = request;
    start["accept"] = json!({"token": q["token"], "partial": false, "unpriced_jobs": 0, "amounts": amounts});
    f.session.dispatch("run.start", &start).unwrap();
    let notices = drive(&mut f);
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. } | RunNotice::Refused { .. })), "{notices:?}");
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: PLACED }), "{notices:?}");
    let placed = node(&f.session, PLACED);
    assert_eq!(placed.history.len(), 1);
    assert!(matches!(&placed.history[0].outputs[0], Value::Text(t) if t.starts_with("mock-text: Describe the moon #")), "{:?}", placed.history);
    assert_eq!(f.mock.requests().len(), 1, "one paid call");
    // The writer the technique was published from is untouched, and nothing inlined was added.
    assert!(node(&f.session, WRITER).history.is_empty());
    assert_eq!(f.session.document().canvases().get(&C).unwrap().nodes().len(), 4);
    assert!(f.session.document().canvases().get(&VERSION).unwrap().nodes().values().all(|n| n.kind != TEXT_KIND || n.history.is_empty()));
    // Between two cards of a run it keeps what it has, and what is in it doesn't run either.
    let mut between = json!({"canvas": C, "mode": "selected", "nodes": [PLACED, WRITER]});
    let asked = f.session.dispatch("run.quote", &between).unwrap();
    assert_eq!(asked["totals"]["USD"]["micros"], json!(20_000), "{asked}");
    between["if_outdated"] = json!([PLACED]);
    let kept = f.session.dispatch("run.quote", &between).unwrap();
    assert_eq!((kept["totals"]["USD"]["micros"].clone(), kept["reused"].clone()), (json!(10_000), json!([PLACED])), "{kept}");
    // Now fresh, it isn't planned again.
    let again = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "all_stale"})).unwrap();
    let stale: Vec<NodeId> = again["steps"].as_array().unwrap().iter().map(|step| serde_json::from_value(step["node"].clone()).unwrap()).collect();
    assert!(!stale.contains(&PLACED), "{again}");
    // Its charge is the inlined writer's, and is found all the same (#1232).
    let said = details(&f);
    assert!(!said.recorded && said.says[0].starts_with("Made by the cards inside this Technique."), "{:?}", said.says);
    assert!(!said.says.iter().any(|said| said.contains("older") || said.contains("No settings were recorded")), "{:?}", said.says);
    assert_eq!((said.cost.sent, said.cost.calls, said.cost.says.as_str()), (1, 1, "0.01 USD, estimated"));
}

#[test]
fn a_removed_version_blocks_only_its_technique_node() {
    let mut f = fixture();
    f.session.dispatch("technique.remove", &json!({"canvas": VERSION})).unwrap();
    let q = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "with_upstream", "nodes": [PLACED]})).unwrap();
    assert_eq!(q["allowed"], false, "{q}");
    assert!(!q["blocked"].as_array().unwrap().is_empty(), "{q}");
    let fine = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [SOURCE, WRITER]})).unwrap();
    assert_eq!(fine["allowed"], true, "{fine}");
}

/// A batch into a technique node runs its version once per item (#533): one paid call per item,
/// quoted on the technique node, and one result per item on it, tagged like any batch result.
#[test]
fn a_batch_into_a_technique_node_runs_it_once_per_item() {
    let mut f = fixture();
    let batch = NodeId::from_bytes([13; 16]);
    f.session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([9; 16])})).unwrap();
    f.session.dispatch("node.create", &json!({"canvas": C, "id": batch, "kind": nodecraft_nodes::batch::ID, "pos": {"x": 0, "y": 300}})).unwrap();
    f.session
        .dispatch("node.param_set", &json!({"canvas": C, "id": batch, "name": "text", "value": {"type": "text", "value": "a fox\nan owl\na hare"}}))
        .unwrap();
    let edge = json!({"id": EdgeId::from_bytes([22; 16]), "from": {"node": batch, "port": "item"}, "to": {"node": PLACED, "port": "subject"}, "order": 0});
    f.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    let request = json!({"canvas": C, "mode": "with_upstream", "nodes": [PLACED]});
    let q = f.session.dispatch("run.quote", &request).unwrap();
    assert_eq!(q["allowed"], true, "{q}");
    assert_eq!(q["totals"]["USD"]["micros"], json!(30_000), "one paid call per item: {q}");
    let priced: Vec<NodeId> = q["steps"].as_array().unwrap().iter().map(|step| serde_json::from_value(step["node"].clone()).unwrap()).collect();
    assert!(priced.iter().all(|id| [batch, PLACED].contains(id)), "inner steps are priced on the technique node: {q}");
    let amounts: serde_json::Map<_, _> = q["totals"].as_object().unwrap().iter().map(|(currency, total)| (currency.clone(), total["micros"].clone())).collect();
    let mut start = request;
    start["accept"] = json!({"token": q["token"], "partial": false, "unpriced_jobs": 0, "amounts": amounts});
    f.session.dispatch("run.start", &start).unwrap();
    let notices = drive(&mut f);
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. } | RunNotice::Refused { .. })), "{notices:?}");
    assert_eq!(f.mock.requests().len(), 3, "one paid call per item");
    let placed = node(&f.session, PLACED);
    assert_eq!(placed.history.len(), 1, "one result holding every item");
    let done = &placed.history[0];
    assert_eq!(done.items.len(), 3, "{done:?}");
    assert!(done.items.iter().all(|tag| tag.len() == 1 && tag[0].batch == batch), "tagged by the batch's items: {:?}", done.items);
    let Value::List(answers) = &done.outputs[0] else { panic!("one answer per item: {done:?}") };
    let texts: Vec<&str> = answers.iter().map(|a| if let Value::Text(t) = a { t.as_str() } else { panic!("{a:?}") }).collect();
    for (text, subject) in texts.iter().zip(["a fox", "an owl", "a hare"]) {
        assert!(text.starts_with(&format!("mock-text: {subject} #")), "{texts:?}");
    }
    assert!(node(&f.session, WRITER).history.is_empty());
}

/// A batch of `items` (one per line) into the technique node, in place of the moon.
fn batch_into_placed(f: &mut Fixture, items: &str) -> NodeId {
    let batch = NodeId::from_bytes([13; 16]);
    f.session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([9; 16])})).unwrap();
    f.session.dispatch("node.create", &json!({"canvas": C, "id": batch, "kind": nodecraft_nodes::batch::ID, "pos": {"x": 0, "y": 300}})).unwrap();
    f.session.dispatch("node.param_set", &json!({"canvas": C, "id": batch, "name": "text", "value": {"type": "text", "value": items}})).unwrap();
    let edge = json!({"id": EdgeId::from_bytes([22; 16]), "from": {"node": batch, "port": "item"}, "to": {"node": PLACED, "port": "subject"}, "order": 0});
    f.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    batch
}

fn pump_until(f: &mut Fixture, what: &str, done: impl Fn(&Fixture) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(f) {
        f.host.pump(&mut f.session);
        assert!(Instant::now() < deadline, "{what}: {:?}", f.host.jobs());
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Starts the quoted run of `request`, accepting the quote as it is; returns the quoted micros.
fn start_quoted(f: &mut Fixture, request: &serde_json::Value) -> serde_json::Value {
    let q = f.session.dispatch("run.quote", request).unwrap();
    assert_eq!(q["allowed"], true, "{q}");
    let amounts: serde_json::Map<_, _> = q["totals"].as_object().unwrap().iter().map(|(currency, total)| (currency.clone(), total["micros"].clone())).collect();
    let mut start = request.clone();
    start["accept"] = json!({"token": q["token"], "partial": false, "unpriced_jobs": 0, "amounts": amounts});
    f.session.dispatch("run.start", &start).unwrap();
    q["totals"]["USD"]["micros"].clone()
}

/// One item of a batch into a technique node that ends early leaves the technique node a
/// partial result with the other items' answers, tagged per item; running it again quotes and
/// sends only the missing item's call (#536).
#[test]
fn an_item_of_a_fanned_technique_that_ends_early_is_the_only_one_run_again() {
    let mut slow = MockModel::new(MockOutput::Text);
    slow.polls = 20;
    let mut f = fixture_with(MockProvider::new("mock", [("mock-text".to_owned(), slow)]));
    let batch = batch_into_placed(&mut f, "a fox\nan owl\na hare");
    let request = json!({"canvas": C, "mode": "with_upstream", "nodes": [PLACED]});
    assert_eq!(start_quoted(&mut f, &request), json!(30_000));
    pump_until(&mut f, "every item reached the provider", |f| f.mock.requests().len() == 3);
    let first = f.host.jobs().into_iter().find(|v| !v.state.is_final()).unwrap();
    f.host.cancel(first.key).unwrap();
    let notices = drive(&mut f);
    assert!(notices.iter().any(|n| matches!(n, RunNotice::Failed { node, .. } if *node == PLACED)), "the missing item is reported: {notices:?}");
    let placed = node(&f.session, PLACED);
    let partial = placed.history.last().cloned().unwrap();
    assert!(partial.is_partial(), "{partial:?}");
    let missing = partial.incomplete.as_ref().unwrap().missing.clone();
    assert_eq!(missing.len(), 1, "{partial:?}");
    assert_eq!(partial.items.len(), 3);
    assert!(partial.items.iter().all(|tag| tag.len() == 1 && tag[0].batch == batch), "tagged per item: {:?}", partial.items);
    let Value::List(answers) = &partial.outputs[0] else { panic!("{partial:?}") };
    let gap = usize::try_from(missing[0].item).unwrap();
    for (n, answer) in answers.iter().enumerate() {
        assert_eq!(n == gap, *answer == Value::List(Vec::new()), "only the missing item is empty: {answers:?}");
    }

    let sent = f.mock.requests().len();
    assert_eq!(start_quoted(&mut f, &request), json!(10_000), "only the missing item is quoted");
    let notices = drive(&mut f);
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. } | RunNotice::Refused { .. })), "{notices:?}");
    assert_eq!(f.mock.requests().len(), sent + 1, "the finished items are never sent again");
    let whole = node(&f.session, PLACED).history.last().cloned().unwrap();
    assert!(!whole.is_partial(), "{whole:?}");
    let Value::List(answers) = &whole.outputs[0] else { panic!("{whole:?}") };
    let texts: Vec<&str> = answers.iter().map(|a| if let Value::Text(t) = a { t.as_str() } else { panic!("{a:?}") }).collect();
    for (text, subject) in texts.iter().zip(["a fox", "an owl", "a hare"]) {
        assert!(text.starts_with(&format!("mock-text: {subject} #")), "{texts:?}");
    }
    // The two answers of the first run and the one of this run were each paid for (#1232).
    let cost = details(&f).cost;
    assert!(cost.traced && cost.amounts[0].micros >= 30_000 && cost.calls >= 3, "{cost:?}");
}

/// A provider works on a few calls at a time, so the others of a long batch wait. Those stopped while
/// they waited were never sent: Details counts the calls that were made, in the partial result and in
/// the one that completes it (#1232).
#[test]
fn calls_stopped_before_they_were_sent_are_none_of_the_results_calls() {
    let mut slow = MockModel::new(MockOutput::Text);
    // Half a second and more, so that no other call can start before the ones that wait are stopped.
    slow.polls = 500;
    let mut f = fixture_with(MockProvider::new("mock", [("mock-text".to_owned(), slow)]));
    batch_into_placed(&mut f, "a fox\nan owl\na hare\na deer\na crow\na wolf\na mole");
    let request = json!({"canvas": C, "mode": "with_upstream", "nodes": [PLACED]});
    start_quoted(&mut f, &request);
    pump_until(&mut f, "the provider is as busy as it gets", |f| f.host.jobs().iter().filter(|view| view.sent).count() >= 4);
    let waiting: Vec<_> =
        f.host.jobs().into_iter().filter(|view| view.provider.is_some() && !view.sent && !view.state.is_final()).map(|view| view.key).collect();
    for job in waiting {
        f.host.cancel(job).unwrap();
    }
    drive(&mut f);
    let sent = f.mock.requests().len();
    assert!(sent < 7, "some calls were stopped before they were sent");
    let partial = node(&f.session, PLACED).history.last().cloned().unwrap();
    assert_eq!(partial.incomplete.as_ref().unwrap().missing.len(), 7 - sent, "{partial:?}");
    let cost = details(&f).cost;
    assert_eq!((cost.sent, cost.calls, cost.says), (sent, sent, format!("0.0{sent} USD, estimated")));

    start_quoted(&mut f, &request);
    drive(&mut f);
    assert_eq!(f.mock.requests().len(), 7, "each item was sent once");
    assert!(!node(&f.session, PLACED).history.last().unwrap().is_partial());
    let cost = details(&f).cost;
    assert_eq!((cost.sent, cost.calls, cost.says.as_str()), (7, 7, "0.07 USD, estimated"));
}

/// A batch inside the technique's own graph (#1073) runs the version's writer once per item: every
/// item's call is quoted on the technique node before the run, one paid call goes out per item,
/// and the technique node records one result holding every item, tagged by the inlined batch.
#[test]
fn a_batch_inside_a_technique_runs_and_quotes_every_item() {
    let mut f = fixture_built(MockProvider::standard(), Some("by day\nby night"));
    let request = json!({"canvas": C, "mode": "with_upstream", "nodes": [PLACED]});
    let q = f.session.dispatch("run.quote", &request).unwrap();
    assert_eq!(q["allowed"], true, "{q}");
    assert_eq!(q["complete"], true, "every item is known before the run: {q}");
    // The moon, wired into the version's batch, comes before its two own items: three paid calls.
    assert_eq!(q["totals"]["USD"]["micros"], json!(30_000), "one paid call per item: {q}");
    let priced: Vec<NodeId> = q["steps"].as_array().unwrap().iter().map(|step| serde_json::from_value(step["node"].clone()).unwrap()).collect();
    assert!(priced.iter().all(|id| [MOON, PLACED].contains(id)), "inner steps are priced on the technique node: {q}");
    let amounts: serde_json::Map<_, _> = q["totals"].as_object().unwrap().iter().map(|(currency, total)| (currency.clone(), total["micros"].clone())).collect();
    let mut start = request;
    start["accept"] = json!({"token": q["token"], "partial": false, "unpriced_jobs": 0, "amounts": amounts});
    f.session.dispatch("run.start", &start).unwrap();
    let notices = drive(&mut f);
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. } | RunNotice::Refused { .. })), "{notices:?}");
    assert_eq!(f.mock.requests().len(), 3, "one paid call per item");
    let placed = node(&f.session, PLACED);
    let [done] = placed.history.as_slice() else { panic!("one result holding every item: {:?}", placed.history) };
    assert_eq!(done.items.len(), 3, "{done:?}");
    let batches: std::collections::BTreeSet<NodeId> = done.items.iter().flatten().map(|key| key.batch).collect();
    assert_eq!(batches.len(), 1, "one batch names the items: {:?}", done.items);
    assert!(!f.session.document().canvases().get(&C).unwrap().nodes().contains_key(batches.first().unwrap()), "the inlined batch, not one on the canvas");
    let Value::List(answers) = &done.outputs[0] else { panic!("one answer per item: {done:?}") };
    let texts: Vec<&str> = answers.iter().map(|a| if let Value::Text(t) = a { t.as_str() } else { panic!("{a:?}") }).collect();
    for (text, subject) in texts.iter().zip(["Describe the moon", "by day", "by night"]) {
        assert!(text.starts_with(&format!("mock-text: {subject} #")), "{texts:?}");
    }
    // Fresh now: nothing to run again.
    let again = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "all_stale"})).unwrap();
    let stale: Vec<NodeId> = again["steps"].as_array().unwrap().iter().map(|step| serde_json::from_value(step["node"].clone()).unwrap()).collect();
    assert!(!stale.contains(&PLACED), "{again}");
}
