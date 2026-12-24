//! Going on after a run that failed or reached its limit, when a card between two paid ones has a
//! result again by then: it still has to run after the first, or the second is bought with a picture
//! made from the first one's old one.
use super::super::generate::{CONTINUE, CONTINUE_HIGHER, RunKind};
use super::stop_at::{CONSENT, ask, asked, type_amount};
use super::*;
use nodecraft_providers::{BoxFuture, JobHandle, JobProgress, Provider, ProviderError, ProviderJob, Submission};
use std::sync::atomic::AtomicBool;

const MIDDLE: NodeId = NodeId::from_bytes([94; 16]);
const CARDS: [NodeId; 3] = [N, MIDDLE, EDITED];

/// Paints another picture each time, for 0.04 USD, and counts them.
#[derive(Clone, Default)]
struct Painter {
    painted: Arc<AtomicUsize>,
    /// Refuses every job, unbilled.
    refuse: Arc<AtomicBool>,
}
impl Provider for Painter {
    fn id(&self) -> &str {
        "mock"
    }
    fn submit<'a>(&'a self, _: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        if self.refuse.load(Ordering::SeqCst) {
            return Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::UnsupportedInput, "it has no picture of that")) });
        }
        let shade = u8::try_from(self.painted.fetch_add(1, Ordering::SeqCst)).unwrap() * 20;
        let mut made = batch_back::picture([shade, 110, 50]);
        made.usage.cost = Some(nodecraft_types::Money::new(nodecraft_types::Currency::USD, 40_000));
        Box::pin(async move { Ok(Submission::Finished(made)) })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::NotFound, "it answers at once")) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
}

/// N (paid) → MIDDLE → EDITED (paid), the paid ones at `pricing`; MIDDLE is a Layer Editor, which
/// works on this computer, or is paid for as well. Each has made its result once.
fn row(pricing: &str, paid_middle: bool) -> (Harness<'static, NodeCraftApp>, Painter) {
    let catalog = format!(
        r#"[[model]]
id = "painter"
provider = "mock"
provider_model = "mock-image"
label = "Painter"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = {{ {pricing} }}
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
[[model.modes]]
id = "image-to-image"
output = "image"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}, {{ role = "image", modality = "image", min = 1, max = 1 }}]
"#
    );
    let painter = Painter::default();
    let made = painter.clone();
    let mut h = scene_in(&catalog, "painter", Box::new(move |_, _| Ok(Arc::new(made.clone()))), |project, kinds| {
        let mut before = N;
        for (n, id) in [(1u8, MIDDLE), (2, EDITED)] {
            let mut node = if id == MIDDLE && !paid_middle {
                let small = ["width", "height"].map(|edge| (edge.into(), Value::Unsigned(nodecraft_types::Unsigned(200))));
                kinds.get(nodecraft_nodes::layers::ID).unwrap().instantiate_instance(id, Default::default(), &small.into()).unwrap()
            } else {
                let values = [("model".into(), Value::Text("painter".into())), ("prompt".into(), Value::Text("Make it blue".into()))].into();
                kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(id, Default::default(), &values).unwrap()
            };
            node.pos = nodecraft_graph::Position { x: 150.0 + 420.0 * f32::from(n), y: 120.0 };
            let image = |port: &&nodecraft_graph::Port| port.port_type.modality == nodecraft_types::Modality::Image;
            let to = node.inputs.iter().find(image).unwrap().name.clone();
            let port = project.canvases()[&C].nodes()[&before].outputs[0].name.clone();
            Change::AddNode { canvas: C, node }.apply(project).unwrap();
            let edge = nodecraft_graph::Edge {
                id: EdgeId::from_bytes([80 + n; 16]),
                from: nodecraft_graph::Endpoint { node: before, port },
                to: nodecraft_graph::Endpoint { node: id, port: to },
                order: 0,
            };
            Change::Connect { canvas: C, edge }.apply(project).unwrap();
            before = id;
        }
    });
    ask(&mut h, &CARDS);
    consent(&mut h, "1");
    go(&mut h);
    frames_until(&mut h, |app| idle(app) && results(app, EDITED) == 1);
    (h, painter)
}

const PRICED: &str = r#"type = "per_call", price = "0.04 USD""#;
const METERED: &str = r#"type = "by_usage", currency = "USD""#;

/// Accepts what isn't known of the price, up to `amount`, where the dialog asks for that.
fn consent(h: &mut Harness<'static, NodeCraftApp>, amount: &str) {
    if h.query_by_role_and_label(Role::CheckBox, CONSENT).is_some() {
        type_amount(h, amount);
        h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
        h.run();
    }
}

fn go(h: &mut Harness<'static, NodeCraftApp>) {
    let start = start(h);
    click(h, &start);
}

/// The dialog's button that starts the run.
fn start(h: &Harness<'static, NodeCraftApp>) -> String {
    let starts =
        |label: &str| ["Generate for", "Generate now", "Retry and continue for", "Continue for", "Continue now"].iter().any(|start| label.starts_with(start));
    let labels = h.query_all_by_role(Role::Button).filter_map(|button| button.accesskit_node().label());
    labels.filter(|label| starts(label)).next_back().unwrap()
}

fn results(app: &NodeCraftApp, node: NodeId) -> usize {
    app.session.document().canvases()[&C].nodes()[&node].history.len()
}

fn failed(app: &NodeCraftApp, node: NodeId) -> bool {
    app.runs.as_ref().is_some_and(|runs| runs.failure(C, node).is_some())
}

/// What the open confirmation runs, in order.
fn quoted(h: &Harness<'static, NodeCraftApp>) -> Vec<NodeId> {
    h.state().run_confirm.as_ref().unwrap().steps().to_vec()
}

fn out_of_date(h: &mut Harness<'static, NodeCraftApp>) -> serde_json::Value {
    h.state_mut().session.dispatch("canvas.stale", &json!({"canvas": C})).unwrap()["nodes"].clone()
}

/// The last run of all three ended at the first. Then the Layer Editor's frame is made larger, and live
/// recompute draws it with the picture the first card still has.
fn drawn_live(h: &mut Harness<'static, NodeCraftApp>) {
    frames_until(h, |app| idle(app) && CARDS.into_iter().all(|card| failed(app, card)));
    let width = json!({"canvas": C, "id": MIDDLE, "name": "width", "value": Value::Unsigned(nodecraft_types::Unsigned(220))});
    let before = results(h.state(), MIDDLE);
    h.state_mut().session.dispatch("node.param_set", &width).unwrap();
    frames_until(h, |app| results(app, MIDDLE) > before && !failed(app, MIDDLE));
    assert!(failed(h.state(), N) && failed(h.state(), EDITED));
}

#[test]
fn continuing_runs_a_card_between_two_paid_ones_that_was_worked_out_live() {
    let (mut h, painter) = row(PRICED, false);
    painter.refuse.store(true, Ordering::SeqCst);
    ask(&mut h, &CARDS);
    go(&mut h);
    drawn_live(&mut h);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 2, "the refused run bought nothing");
    painter.refuse.store(false, Ordering::SeqCst);
    open_queue(&mut h);
    click(&mut h, CONTINUE);
    asked(&mut h);
    assert_eq!(h.state().run_confirm.as_ref().unwrap().nodes(), CARDS);
    assert_eq!(quoted(&h), CARDS, "in the order they feed each other");
    shoot(&mut h, "continue-with-the-card-between.png");
    let start = start(&h);
    assert!(start.contains("0.08 USD"), "two paid cards: {start}");
    click(&mut h, &start);
    frames_until(&mut h, |app| idle(app) && results(app, EDITED) == 2);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 4, "each paid card once");
    assert_eq!(out_of_date(&mut h), json!([]), "the last card was made from what the first one made now");
}

#[test]
fn a_higher_limit_goes_on_with_a_card_between_that_was_worked_out_live() {
    let (mut h, painter) = row(METERED, false);
    ask(&mut h, &CARDS);
    // Less than one costs here.
    consent(&mut h, "0.01");
    go(&mut h);
    drawn_live(&mut h);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 2);
    open_queue(&mut h);
    let queued = h.query_all_by_role_and_label(Role::Button, CONTINUE_HIGHER).max_by(|a, b| a.rect().left().total_cmp(&b.rect().left())).unwrap();
    queued.click();
    h.run();
    asked(&mut h);
    assert_eq!(quoted(&h), CARDS);
    assert_eq!(h.state().run_confirm.as_ref().unwrap().unpriced_jobs(), 2, "both paid cards");
    consent(&mut h, "1");
    go(&mut h);
    frames_until(&mut h, |app| idle(app) && results(app, EDITED) == 2);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 4);
    assert_eq!(out_of_date(&mut h), json!([]));
}

/// The card between was run by hand meanwhile. It is bought again only when the one before it runs:
/// here that one reuses the result it has.
#[test]
fn a_paid_card_between_that_is_still_right_is_not_bought_again() {
    let (mut h, painter) = row(PRICED, true);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 3);
    let runs = h.state_mut().runs.as_mut().unwrap();
    runs.test_failed(C, N, "it has no picture of that");
    runs.test_never_started(C, EDITED);
    let go_on = |h: &mut Harness<'static, NodeCraftApp>| {
        frames_until(h, |app| app.runs.as_ref().unwrap().left_waiting(&app.session.document().canvases()[&C]).is_some());
        let app = h.state();
        let cards = app.runs.as_ref().unwrap().left_waiting(&app.session.document().canvases()[&C]).unwrap().with(N);
        assert_eq!(cards, [N, MIDDLE, EDITED].into_iter().collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>());
        h.state_mut().request_runs(cards, RunKind::Continue).unwrap();
        asked(h);
    };
    go_on(&mut h);
    assert_eq!(quoted(&h), CARDS, "the first card is made anew, and with it all that is made from it");
    click(&mut h, "Cancel");
    h.state_mut().session.dispatch("node.cache_set", &json!({"canvas": C, "id": N, "enabled": true})).unwrap();
    go_on(&mut h);
    assert_eq!(quoted(&h), [EDITED]);
    let start = start(&h);
    assert!(start.contains("0.04 USD"), "{start}");
    click(&mut h, &start);
    frames_until(&mut h, |app| idle(app) && results(app, EDITED) == 2);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 4, "only the last card");
    assert_eq!((results(h.state(), N), results(h.state(), MIDDLE)), (1, 1));
    assert_eq!(out_of_date(&mut h), json!([]));
}

/// A step that failed in a run and was then worked out live needs nobody any more.
#[test]
fn a_failed_job_whose_card_was_worked_out_live_is_listed_as_finished() {
    const SPLIT: NodeId = NodeId::from_bytes([97; 16]);
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    let session = &mut h.state_mut().session;
    session.dispatch("node.create", &json!({"canvas": C, "id": SPLIT, "kind": "text.split", "pos": {"x": 600.0, "y": 120.0}})).unwrap();
    let set = |session: &mut Session, name: &str, value: &str| {
        session.dispatch("node.param_set", &json!({"canvas": C, "id": SPLIT, "name": name, "value": Value::Text(value.into())})).unwrap();
    };
    set(session, "separator", "");
    let words = json!({"canvas": C, "id": NodeId::from_bytes([98; 16]), "kind": "source.text", "pos": {"x": 150.0, "y": 600.0}});
    session.dispatch("node.create", &words).unwrap();
    let edge = json!({"id": EdgeId::from_bytes([99; 16]), "from": {"node": words["id"], "port": "out"}, "to": {"node": SPLIT, "port": "text"}, "order": 0});
    session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    session.dispatch("node.param_set", &json!({"canvas": C, "id": words["id"], "name": "text", "value": Value::Text("a sea".into())})).unwrap();
    ask(&mut h, &[SPLIT]);
    go(&mut h);
    frames_until(&mut h, |app| idle(app) && failed(app, SPLIT));
    open_queue(&mut h);
    h.get_by_label("Needs you");
    shoot(&mut h, "queue-step-failed.png");
    set(&mut h.state_mut().session, "separator", " ");
    frames_until(&mut h, |app| results(app, SPLIT) == 1 && !failed(app, SPLIT));
    h.run();
    assert!(h.query_by_label("Needs you").is_none());
    h.get_by_label("Finished");
    shoot(&mut h, "queue-step-worked-out-live.png");
    assert!(h.query_by_label(super::super::queue_panel::SHOW_DETAILS).is_some(), "what happened is still there to read");
}
