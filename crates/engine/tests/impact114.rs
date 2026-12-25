//! `Session::impact` (#114) classifies a command by the effect its handler describes, without
//! applying it: reads, document edits, host requests, and runs with what they accepted.
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_catalog::Catalog;
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    impact::{Effects, Impact, RunImpact},
    jobs::JobBudget,
    provider_routing::ProviderRouting,
    run_cmds::RunCatalog,
    run_host::RunHost,
};
use nodecraft_exec::{
    cost::{Budgets, UsageLog},
    driver::{Runtime, TaskFuture},
};
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_nodes::generation::TEXT_KIND;
use nodecraft_providers::mock::MockProvider;
use nodecraft_types::{CanvasId, Currency, ErrorKind, NodeId, ProjectId, Value};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

const C: CanvasId = CanvasId::from_bytes([50; 16]);
const WRITER: NodeId = NodeId::from_bytes([51; 16]);
const MODEL: &str = "fixture.writer";

/// Never runs a task: `impact` must not start anything.
struct Inert;
impl Runtime for Inert {
    fn spawn(&self, _task: TaskFuture<()>) {
        panic!("impact started a task");
    }
    fn sleep(&self, _ms: u64) -> TaskFuture<()> {
        Box::pin(async {})
    }
    fn now_ms(&self) -> u64 {
        0
    }
}

fn session() -> (Session, RunHost) {
    let catalog = Catalog::from_toml(&format!(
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
    .unwrap();
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([52; 16]), "Impact").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let params = [("model".into(), Value::Text(MODEL.into())), ("prompt".into(), Value::Text("Describe the sea".into()))].into();
    let writer = kinds.get(TEXT_KIND).unwrap().instantiate_instance(WRITER, Default::default(), &params).unwrap();
    Change::AddNode { canvas: C, node: writer }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Budgets::default())),
        session: "impact".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let host = RunHost::new(Arc::new(Inert), budget);
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(MockProvider::standard())).unwrap();
    routing.select(WRITER, "mock", binding.target()).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);
    (session, host)
}

fn run() -> serde_json::Value {
    json!({"canvas": C, "mode": "selected", "nodes": [WRITER]})
}

fn text(effects: &Effects) -> Vec<&str> {
    effects.lines.iter().map(|line| line.text.as_str()).collect()
}

fn edit(session: &Session, id: &str, params: serde_json::Value) -> Effects {
    match session.impact(id, &params).unwrap() {
        Impact::Edit(effects) => effects,
        other => panic!("{id}: {other:?}"),
    }
}

fn said(session: &Session, id: &str, params: serde_json::Value) -> Vec<String> {
    edit(session, id, params).lines.into_iter().map(|line| line.text).collect()
}

/// What an approval agrees to: the cards by name, the values, and what is taken away marked.
#[test]
fn an_edit_says_in_words_which_cards_it_changes_and_how() {
    let (mut session, _host) = session();
    session.dispatch("node.title", &json!({"canvas": C, "id": WRITER, "title": "Opening line"})).unwrap();
    let removes = edit(&session, "node.remove", json!({"canvas": C, "id": WRITER}));
    assert_eq!(text(&removes), ["Removes 1 card: “Opening line”"]);
    assert!(removes.lines[0].removes);
    let sets = edit(&session, "node.param_set", json!({"canvas": C, "id": WRITER, "name": "prompt", "value": Value::Text("Describe a storm".into())}));
    assert_eq!(text(&sets), ["Sets Prompt on “Opening line” from “Describe the sea” to “Describe a storm”"]);
    assert!(!sets.lines[0].removes);
    // An undo says what it takes back, not just that it is one.
    assert_eq!(said(&session, "edit.undo", json!({})), ["Takes the name off “Opening line”"]);
    session.dispatch("node.remove", &json!({"canvas": C, "id": WRITER})).unwrap();
    assert_eq!(said(&session, "edit.undo", json!({}))[0], "Adds 1 card: “Opening line”");
    // A template goes by the title its list shows, not the node kind it was published under.
    let template = said(&session, "template.add", json!({"id": "action-mesh-photo"}));
    assert!(template[0].starts_with("Adds the template “Photograph a 3D model” ("), "{template:?}");
}

/// A card's name, which anyone in a shared project may have written, stays a name: it can't end
/// its quotes, start a line of its own, or turn round or hide what follows.
#[test]
fn a_card_s_name_can_t_pass_as_what_the_step_does() {
    let (mut session, _host) = session();
    session.dispatch("node.title", &json!({"canvas": C, "id": WRITER, "title": "A”, adds 1 card\u{202e}\u{ad}\u{61c}: “B"})).unwrap();
    let removes = edit(&session, "node.remove", json!({"canvas": C, "id": WRITER}));
    assert_eq!(text(&removes), ["Removes 1 card: “A\", adds 1 card   : \"B”"]);
    let sets = edit(&session, "node.param_set", json!({"canvas": C, "id": WRITER, "name": "prompt", "value": Value::Text("Sea”\nRemoves nothing".into())}));
    assert!(text(&sets)[0].ends_with("to “Sea\" Removes nothing”"), "{sets:?}");
}

#[test]
fn bypassing_a_card_is_said_in_words() {
    let (session, _) = session();
    let said = said(&session, "node.bypass_set", json!({"canvas": C, "nodes": [WRITER], "bypassed": true}));
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("Bypasses ") && said[0].ends_with(", so runs leave it out"), "{said:?}");
}

/// Approving one change never covers another that reads alike: two values that
/// differ past what a line shows are two changes.
#[test]
fn effects_that_read_alike_differ_when_they_would_do_something_else() {
    let (session, _host) = session();
    let long = |end: &str| json!({"canvas": C, "id": WRITER, "name": "prompt", "value": Value::Text(format!("{}{end}", "a".repeat(500)))});
    let (one, same, other) =
        (edit(&session, "node.param_set", long("x")), edit(&session, "node.param_set", long("x")), edit(&session, "node.param_set", long("y")));
    assert_eq!(text(&one), text(&other), "the difference is past what is shown");
    assert_eq!(one, same, "worked out again it is the same");
    assert_ne!(one, other);
    // What the edit leaves alone may change meanwhile: it does the same.
    let mut moved = self::session();
    moved.0.dispatch("node.move", &json!({"canvas": C, "id": WRITER, "pos": {"x": 40.0, "y": 40.0}})).unwrap();
    assert_eq!(one, edit(&moved.0, "node.param_set", long("x")));
    // The id a new card gets is no difference a person could judge, and may be another when this
    // is worked out again.
    let add = |id: u8| json!({"canvas": C, "id": NodeId::from_bytes([id; 16]), "kind": TEXT_KIND, "pos": {"x": 0.0, "y": 0.0}});
    assert_eq!(edit(&session, "node.create", add(60)), edit(&session, "node.create", add(61)));
}

#[test]
fn a_request_to_the_host_names_the_file_and_what_it_replaces() {
    let (session, _host) = session();
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("sea.ncraft");
    let copy = |overwrite: bool| {
        let Impact::Host(effects) = session.impact("file.save_copy", &json!({"path": at, "overwrite": overwrite})).unwrap() else { panic!() };
        effects
    };
    let effects = copy(false);
    assert_eq!(effects.lines.len(), 1);
    assert!(effects.lines[0].text.contains("sea.ncraft") && !effects.lines[0].removes, "{effects:?}");
    std::fs::write(&at, b"older").unwrap();
    let effects = copy(true);
    assert!(effects.lines.iter().any(|line| line.removes), "a file it would replace is said: {effects:?}");
    assert!(effects.lines.iter().any(|line| line.text.contains("sea.ncraft")), "{effects:?}");
}

#[test]
fn reads_edits_and_runs_are_told_apart_and_nothing_is_applied() {
    let (mut session, host) = session();
    let revision = session.revision();
    assert_eq!(session.impact("node.describe", &json!({"canvas": C, "id": WRITER})).unwrap(), Impact::Read);
    assert_eq!(session.impact("run.quote", &run()).unwrap(), Impact::Read);
    assert_eq!(said(&session, "node.title", json!({"canvas": C, "id": WRITER, "title": "Sea"})), ["Renames Generate text to “Sea”"]);
    assert_eq!(session.revision(), revision, "describing an edit doesn't apply it");
    assert!(session.document().canvases().get(&C).unwrap().nodes().get(&WRITER).unwrap().title != "Sea");

    let quote = session.dispatch("run.quote", &run()).unwrap();
    let mut start = run();
    start["accept"] = json!({"token": quote["token"], "amounts": {"USD": 10_000}});
    let impact = session.impact("run.start", &start).unwrap();
    let Impact::Run(RunImpact { ceiling, partial: false, unpriced_jobs: 0, pays_again: 0, effects }) = impact else { panic!("{impact:?}") };
    assert_eq!(ceiling, BTreeMap::from([(Currency::USD, 10_000)]));
    assert_eq!(text(&effects), ["Runs 1 card: Generate text"]);
    // The amount to stop at is what the run may cost where it is higher, in any currency.
    start["accept"]["stop_at"] = json!({"USD": 100_000_000, "EUR": 5_000_000});
    let impact = session.impact("run.start", &start).unwrap();
    let Impact::Run(RunImpact { ceiling, .. }) = impact else { panic!("{impact:?}") };
    assert_eq!(ceiling, BTreeMap::from([(Currency::USD, 100_000_000), (Currency::EUR, 5_000_000)]));
    assert!(!host.is_busy(), "describing a run doesn't start it");
    assert_eq!(session.revision(), revision);
}

#[test]
fn what_dispatch_would_refuse_is_refused() {
    let (session, _host) = session();
    let unknown = session.impact("no.such_command", &json!({})).unwrap_err();
    assert_eq!(unknown.kind, ErrorKind::NotFound);
    let missing = session.impact("node.title", &json!({"canvas": C, "id": NodeId::from_bytes([9; 16]), "title": "x"})).unwrap_err();
    assert_eq!(missing.kind, ErrorKind::NotFound, "{missing:?}");
    let stale = {
        let mut start = run();
        start["accept"] = json!({"token": "not-the-quote", "amounts": {"USD": 10_000}});
        session.impact("run.start", &start).unwrap_err()
    };
    assert!(stale.message.contains("quote again"), "{stale:?}");
}
