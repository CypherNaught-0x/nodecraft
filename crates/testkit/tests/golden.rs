//! Golden graphs (#79): small canvases run end to end against the mock provider. Bless with
//! `NODECRAFT_BLESS=1 cargo test -p nodecraft-testkit --test golden`.

use nodecraft_exec::planner::RunMode;
use nodecraft_graph::{Canvas, Change, Changeset, Edge, Endpoint, Project};
use nodecraft_nodes::router;
use nodecraft_providers::{ErrorKind, Provider};
use nodecraft_testkit::golden;
use nodecraft_testkit::kinds::registry;
use nodecraft_testkit::mock::{MockFailure, MockModel, MockOutput, MockProvider};
use nodecraft_types::{CanvasId, EdgeId, Modality, NodeId, ProjectId, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

const C: CanvasId = CanvasId::from_bytes([1; 16]);

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden")
}
fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

/// A node: number, kind, title and text parameters.
type NodeSpec<'a> = (u8, &'a str, &'a str, &'a [(&'a str, &'a str)]);

/// A project from nodes and `(from, from port, to, order)` wires.
fn project(nodes: &[NodeSpec<'_>], wires: &[(u8, &str, u8, u32)]) -> Project {
    let kinds = registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Golden").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut changes = Vec::new();
    for (n, kind, title, params) in nodes {
        let values = params.iter().map(|(k, v)| ((*k).to_owned(), Value::Text((*v).into()))).collect();
        let config = if *kind == router::ID { router::config(Modality::Text) } else { Default::default() };
        let mut node = kinds.get(kind).unwrap().instantiate_instance(id(*n), config, &values).unwrap();
        node.title = (*title).into();
        changes.push(Change::AddNode { canvas: C, node });
    }
    for (e, (from, port, to, order)) in wires.iter().enumerate() {
        let edge = Edge {
            id: EdgeId::from_bytes([100 + u8::try_from(e).unwrap(); 16]),
            from: Endpoint { node: id(*from), port: (*port).into() },
            to: Endpoint { node: id(*to), port: "in".into() },
            order: *order,
        };
        changes.push(Change::Connect { canvas: C, edge });
    }
    Changeset::new(changes).apply(&mut project).unwrap();
    project
}

/// Runs `requested` with upstream, checks the golden report and project, and that recording
/// the results left nothing stale.
fn golden(name: &str, project: &Project, requested: &[u8], providers: &[Arc<dyn Provider>]) {
    let kinds = registry().unwrap();
    let requested: BTreeSet<NodeId> = requested.iter().map(|n| id(*n)).collect();
    // The project file round-trips: the committed one loads back to the same project.
    golden::check(&dir(), &format!("{name}.project"), &serde_json::to_value(project).unwrap()).unwrap();
    if !golden::blessing() {
        let text = std::fs::read_to_string(dir().join(format!("{name}.project.json"))).unwrap();
        let loaded: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(&loaded, project, "{name}: the committed project file loads to a different project");
    }
    let outcome = golden::run(project, C, &requested, &RunMode::WithUpstream, &kinds, providers).unwrap();
    golden::check(&dir(), name, &outcome.report).unwrap();
    // And the project with its results recorded (history, generation ids, input hashes).
    golden::check(&dir(), &format!("{name}.recorded"), &serde_json::to_value(&outcome.project).unwrap()).unwrap();
    let after = nodecraft_exec::staleness::stale(outcome.project.canvases().get(&C).unwrap(), &kinds).unwrap();
    assert!(after.is_empty(), "{name}: stale after the run: {after:?}");
}

fn standard() -> Vec<Arc<dyn Provider>> {
    vec![Arc::new(MockProvider::standard())]
}

#[test]
fn a_prompt_feeds_a_text_model_that_feeds_an_image_model() {
    let p = project(
        &[(1, "source.text", "Idea", &[("text", "a fox in the snow")]), (2, "mock.text", "Writer", &[("style", "ink")]), (3, "mock.image", "Painter", &[])],
        &[(1, "out", 2, 0), (2, "out", 3, 0)],
    );
    golden("prompt_chain", &p, &[3], &standard());
}

#[test]
fn a_router_fans_two_prompts_into_one_model_in_order() {
    let p = project(
        &[
            (1, "source.text", "Subject", &[("text", "an owl")]),
            (2, "source.text", "Mood", &[("text", "at dusk")]),
            (3, router::ID, "Hub", &[]),
            (4, "mock.text", "Writer", &[]),
        ],
        &[(1, "out", 3, 0), (2, "out", 3, 1), (3, "out", 4, 0)],
    );
    golden("router_fan_in", &p, &[4], &standard());
}

#[test]
fn a_failing_model_skips_what_comes_after_it() {
    let failing = MockProvider::new(
        "mock",
        [
            ("mock-text".to_owned(), MockModel { polls: 1, fail: Some(MockFailure::Job(ErrorKind::JobFailed)), ..MockModel::new(MockOutput::Text) }),
            ("mock-image".to_owned(), MockModel::new(MockOutput::Image)),
        ],
    );
    let p = project(
        &[(1, "source.text", "Idea", &[("text", "a fox")]), (2, "mock.text", "Writer", &[]), (3, "mock.image", "Painter", &[])],
        &[(1, "out", 2, 0), (2, "out", 3, 0)],
    );
    golden("failure_skips_downstream", &p, &[3], &[Arc::new(failing)]);
}

#[test]
fn an_export_card_downstream_of_a_model_never_runs() {
    // Running "with upstream" from an Export to folder card (#746) generates what feeds it and
    // nothing else: the card has no step, no result and writes no file.
    let mut p = project(&[(1, "source.text", "Idea", &[("text", "a lighthouse")]), (2, "mock.image", "Painter", &[])], &[(1, "out", 2, 0)]);
    let kinds = registry().unwrap();
    let card = kinds.get(nodecraft_nodes::export::ID).unwrap().instantiate_instance(id(3), Default::default(), &Default::default()).unwrap();
    let edge = Edge {
        id: EdgeId::from_bytes([120; 16]),
        from: Endpoint { node: id(2), port: "out".into() },
        to: Endpoint { node: id(3), port: "image".into() },
        order: 0,
    };
    Changeset::new(vec![Change::AddNode { canvas: C, node: card }, Change::Connect { canvas: C, edge }]).apply(&mut p).unwrap();
    golden("export_card_sink", &p, &[3], &standard());
}

/// Runs `requested` in `mode` and checks the golden report; the project with its results recorded.
fn golden_run(name: &str, project: &Project, requested: &[u8], mode: &RunMode, provider: &Arc<MockProvider>) -> Project {
    let requested: BTreeSet<NodeId> = requested.iter().map(|n| id(*n)).collect();
    let outcome = golden::run(project, C, &requested, mode, &registry().unwrap(), &[Arc::clone(provider) as Arc<dyn Provider>]).unwrap();
    golden::check(&dir(), name, &outcome.report).unwrap();
    outcome.project
}

/// `project` with node `n` changed.
fn changed(project: &Project, n: u8, change: impl FnOnce(&mut nodecraft_graph::Node)) -> Project {
    let mut project = project.clone();
    let mut node = project.canvases().get(&C).unwrap().nodes().get(&id(n)).unwrap().clone();
    change(&mut node);
    Change::SetNode { canvas: C, node }.apply(&mut project).unwrap();
    project
}

fn stale(project: &Project) -> Vec<NodeId> {
    nodecraft_exec::staleness::stale(project.canvases().get(&C).unwrap(), &registry().unwrap()).unwrap().into_iter().collect()
}

/// A text, two models that write one after the other, and one that paints.
fn relay() -> Project {
    project(
        &[
            (1, "source.text", "Idea", &[("text", "a fox in the snow")]),
            (2, "mock.text", "Writer", &[]),
            (3, "mock.text", "Editor", &[]),
            (4, "mock.image", "Painter", &[]),
        ],
        &[(1, "out", 2, 0), (2, "out", 3, 0), (3, "out", 4, 0)],
    )
}

#[test]
fn a_bypassed_model_is_never_called_and_what_follows_reads_what_goes_into_it() {
    let provider = Arc::new(MockProvider::standard());
    let p = changed(&relay(), 3, |node| {
        node.config.insert(nodecraft_graph::BYPASS_CONFIG.into(), Value::Bool(true));
    });
    let ran = golden_run("bypassed_model", &p, &[4], &RunMode::WithUpstream, &provider);
    assert_eq!(provider.billed(), 2, "the Writer and the Painter, not the Editor between them");
    assert!(stale(&ran).is_empty());
    assert!(ran.canvases().get(&C).unwrap().nodes().get(&id(3)).unwrap().history.is_empty());
    // Asked for by itself it is refused, not run.
    let alone = golden::run(&p, C, &[id(3)].into(), &RunMode::Selected, &registry().unwrap(), &[Arc::clone(&provider) as Arc<dyn Provider>]);
    assert!(alone.is_err());
    assert_eq!(provider.billed(), 2);
}

#[test]
fn a_run_from_a_card_charges_for_it_and_what_follows_and_uses_what_is_before_it() {
    // Golden runs share one run id, and a key sent before is not charged again: a provider for each.
    let billed = |name: &str, project: &Project, from: u8, mode: &RunMode| {
        let provider = Arc::new(MockProvider::standard());
        let ran = golden_run(name, project, &[from], mode, &provider);
        (ran, provider.billed())
    };
    // Nothing is made for it silently: the Writer has no result yet.
    assert_eq!(billed("from_here_missing", &relay(), 3, &RunMode::FromHere).1, 0);
    let (ran, charged) = billed("from_here_before", &relay(), 2, &RunMode::Selected);
    assert_eq!(charged, 1);
    // The Writer is out of date now, and its result is used as it is.
    let edited = changed(&ran, 1, |node| {
        node.params.insert("text".into(), Value::Text("a hare in the snow".into()));
    });
    let (ran, charged) = billed("from_here", &edited, 3, &RunMode::FromHere);
    assert_eq!(charged, 2, "the Editor and the Painter");
    let writer = |project: &Project| project.canvases().get(&C).unwrap().nodes().get(&id(2)).unwrap().history.len();
    assert_eq!(writer(&ran), 1);
    assert!(stale(&ran).contains(&id(2)), "it still says that it is out of date");
}
