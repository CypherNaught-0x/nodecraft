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
    let starts = |label: &str| {
        ["Generate for", "Generate now", "Retry and continue for", "Continue for", "Continue now", "Run changed for"]
            .iter()
            .any(|start| label.starts_with(start))
    };
    let labels = h.query_all_by_role(Role::Button).filter_map(|button| button.accesskit_node().label());
    labels.rev().find(|label| starts(label)).unwrap()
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

/// The dialog names `cards`, those the quote is for, and no others.
fn named(h: &Harness<'static, NodeCraftApp>, cards: &[NodeId]) {
    let canvas = &h.state().session.document().canvases()[&C];
    let title = |id: &NodeId| {
        let node = &canvas.nodes()[id];
        crate::card::title(node, h.state().session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor()))
    };
    let names: Vec<String> = cards.iter().map(title).collect();
    h.get_by_label(&format!("Runs {} cards: {}.", cards.len(), names.join(", ")));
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
    // Going on asks however little it costs.
    h.state_mut().start_at_once.settings = nodecraft_engine::settings::RunSettings { start_without_asking: true, at_most_usd_cents: 200 };
    open_queue(&mut h);
    click(&mut h, CONTINUE);
    asked(&mut h);
    assert_eq!(h.state().run_confirm.as_ref().unwrap().nodes(), CARDS);
    assert_eq!(quoted(&h), CARDS, "in the order they feed each other");
    named(&h, &CARDS);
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
    named(&h, &CARDS);
    assert_eq!(h.state().run_confirm.as_ref().unwrap().unpriced_jobs(), 2, "both paid cards");
    consent(&mut h, "1");
    go(&mut h);
    frames_until(&mut h, |app| idle(app) && results(app, EDITED) == 2);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 4);
    assert_eq!(out_of_date(&mut h), json!([]));
}

fn bypass(h: &mut Harness<'static, NodeCraftApp>, card: NodeId, on: bool) {
    assert!(h.state_mut().set_bypass(vec![card], on));
    frames_until(h, |app| idle(app) && app.live.settled());
}

/// The button that goes on, beside the job that failed first.
fn go_on(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    let queued = h.query_all_by_role_and_label(Role::Button, label).max_by(|a, b| a.rect().left().total_cmp(&b.rect().left())).unwrap();
    queued.click();
    h.run_steps(4);
    asked(h);
}

/// The run goes on with what is on the canvas now: a card between that was bypassed since is out of it, and one
/// that is back since is in it, though the run that failed had none.
#[test]
fn going_on_leaves_out_a_card_bypassed_since_and_takes_one_that_is_back() {
    for (pricing, label) in [(PRICED, CONTINUE), (METERED, CONTINUE_HIGHER)] {
        for off_since in [true, false] {
            let (mut h, painter) = row(pricing, false);
            bypass(&mut h, MIDDLE, !off_since);
            painter.refuse.store(pricing == PRICED, Ordering::SeqCst);
            let cards = if off_since { CARDS.to_vec() } else { vec![N, EDITED] };
            ask(&mut h, &cards);
            consent(&mut h, "0.01");
            go(&mut h);
            frames_until(&mut h, |app| idle(app) && failed(app, N) && failed(app, EDITED));
            assert_eq!(painter.painted.load(Ordering::SeqCst), 2, "nothing was bought");
            painter.refuse.store(false, Ordering::SeqCst);
            bypass(&mut h, MIDDLE, off_since);
            open_queue(&mut h);
            go_on(&mut h, label);
            let wanted = if off_since { vec![N, EDITED] } else { CARDS.to_vec() };
            assert_eq!(quoted(&h), wanted, "{label}, bypassed since: {off_since}");
            let middle = results(h.state(), MIDDLE);
            let last = results(h.state(), EDITED);
            consent(&mut h, "1");
            go(&mut h);
            frames_until(&mut h, |app| idle(app) && results(app, EDITED) == last + 1);
            assert_eq!(painter.painted.load(Ordering::SeqCst), 4, "each paid card once");
            assert_eq!(results(h.state(), MIDDLE) > middle, !off_since);
            assert_eq!(out_of_date(&mut h), json!([]), "{label}, bypassed since: {off_since}");
        }
    }
}

/// The card that failed is bypassed itself: what waited for it reads past it now, and can go on without it.
#[test]
fn what_waited_for_a_failed_card_goes_on_past_it_once_it_is_bypassed() {
    let (mut h, painter) = row(PRICED, true);
    painter.refuse.store(true, Ordering::SeqCst);
    ask(&mut h, &[MIDDLE, EDITED]);
    go(&mut h);
    frames_until(&mut h, |app| idle(app) && failed(app, MIDDLE) && failed(app, EDITED));
    painter.refuse.store(false, Ordering::SeqCst);
    bypass(&mut h, MIDDLE, true);
    open_queue(&mut h);
    shoot(&mut h, "queue-failed-card-bypassed.png");
    go_on(&mut h, CONTINUE);
    assert_eq!((quoted(&h), h.state().run_confirm.as_ref().unwrap().nodes()), (vec![EDITED], &[EDITED][..]));
    let start = start(&h);
    assert!(start.contains("0.04 USD"), "one paid card: {start}");
    click(&mut h, &start);
    frames_until(&mut h, |app| idle(app) && results(app, EDITED) == 2);
    assert_eq!((painter.painted.load(Ordering::SeqCst), results(h.state(), MIDDLE)), (4, 1));
    assert_eq!(out_of_date(&mut h), json!([]));

    // Asked for by name, as after a wait for a provider, it is left out all the same.
    h.state_mut().request_runs(vec![MIDDLE, EDITED], RunKind::Continue).unwrap();
    asked(&mut h);
    assert_eq!(h.state().run_confirm.as_ref().unwrap().nodes(), [EDITED]);
    click(&mut h, "Cancel");
    // Nobody waited for it: there is nothing to go on with, and running the card itself says why not.
    let error = h.state_mut().request_runs(vec![MIDDLE], RunKind::Continue).unwrap_err();
    assert!(error.message.contains("Switch bypass off to run it"), "{}", error.message);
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
    assert!(h.query_by_label_contains("Runs ").is_none(), "one card is named with its price");
    let start = start(&h);
    assert!(start.contains("0.04 USD"), "{start}");
    click(&mut h, &start);
    frames_until(&mut h, |app| idle(app) && results(app, EDITED) == 2);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 4, "only the last card");
    assert_eq!((results(h.state(), N), results(h.state(), MIDDLE)), (1, 1));
    assert_eq!(out_of_date(&mut h), json!([]));
}

/// The card between sits behind a batch, which takes results that are there and none this run makes. The
/// quote was refused for it; now it and what comes after it are left for the next run, and told of.
#[test]
fn a_card_between_that_is_behind_a_batch_is_left_for_the_next_run() {
    const BATCH: NodeId = NodeId::from_bytes([95; 16]);
    let (mut h, painter) = row(PRICED, false);
    let session = &mut h.state_mut().session;
    session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([81; 16])})).unwrap();
    let pictures = nodecraft_nodes::batch::config(nodecraft_types::Modality::Image);
    let mut batch = session.kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(BATCH, pictures, &Default::default()).unwrap();
    batch.pos = nodecraft_graph::Position { x: 380.0, y: 620.0 };
    session.dispatch("node.add", &json!({"canvas": C, "node": batch})).unwrap();
    for (n, from, to) in [(85u8, (N, "out"), (BATCH, "in")), (86, (BATCH, "item"), (MIDDLE, nodecraft_nodes::layers::INPUT))] {
        let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": from.0, "port": from.1}, "to": {"node": to.0, "port": to.1}, "order": 0});
        session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }
    frames_until(&mut h, |app| idle(app) && app.live.settled());
    let told = |h: &Harness<'static, NodeCraftApp>| h.query_by_label_contains("2 cards after a batch wait for this run's results: press").is_some();
    // Both ways to go on, the card between named by nobody, or because it had failed itself.
    for (kind, broken) in [(RunKind::Further, false), (RunKind::Continue, true), (RunKind::Continue, false)] {
        let runs = h.state_mut().runs.as_mut().unwrap();
        runs.test_failed(C, N, "it has no picture of that");
        runs.test_never_started(C, EDITED);
        if broken {
            runs.test_failed(C, MIDDLE, "it needed a picture");
        }
        let cards = if broken { vec![N, MIDDLE, EDITED] } else { vec![N, EDITED] };
        h.state_mut().request_runs(cards, kind).unwrap();
        asked(&mut h);
        assert_eq!((quoted(&h), h.state().run_confirm.as_ref().unwrap().nodes()), (vec![N], &[N][..]), "{kind:?} {broken}");
        assert!(told(&h), "{kind:?} {broken}");
        assert!(h.query_by_label_contains("Runs ").is_none(), "the cards that wait aren't among those it runs");
        assert!(h.query_by_label_contains("again once it finishes").is_none(), "nobody pressed Run changed before");
        if (kind, broken) != (RunKind::Continue, false) {
            click(&mut h, "Cancel");
        }
    }
    // Its provider's key was missing: once there is one it is asked for anew, with what it leaves for later.
    click(&mut h, "Cancel");
    let unready = [("mock".to_owned(), Readiness::NeedsKey { account: "mock".into() })];
    let app = h.state_mut();
    let missing = app.run_lacks_providers((&[N], &[MIDDLE, EDITED]), RunKind::Continue, &unready).unwrap();
    app.set_up_for((vec![N], vec![MIDDLE, EDITED]), RunKind::Continue, &missing, missing.way().unwrap());
    h.state_mut().keys_saved(&["mock".into()]);
    asked(&mut h);
    assert!(quoted(&h) == [N] && told(&h));
    shoot(&mut h, "continue-before-a-batch.png");
    // Where the first card's result is used as it is, nothing comes that the others could wait for.
    click(&mut h, "Cancel");
    let reuse = |h: &mut Harness<'static, NodeCraftApp>, on: bool| {
        h.state_mut().session.dispatch("node.cache_set", &json!({"canvas": C, "id": N, "enabled": on})).unwrap();
        h.state_mut().request_runs(vec![N, EDITED], RunKind::Continue).unwrap();
        asked(h);
    };
    reuse(&mut h, true);
    assert!(quoted(&h).is_empty() && !told(&h));
    h.get_by_label_contains("2 cards after a batch aren't part of this: press");
    click(&mut h, "Cancel");
    reuse(&mut h, false);
    assert!(told(&h));
    go(&mut h);
    frames_until(&mut h, |app| idle(app) && results(app, N) == 2);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 3, "only the first card was bought");
    // The next run finds them, with what the batch has by then.
    frames_until(&mut h, |app| app.live.settled());
    h.state_mut().request_whole(RunKind::Changed).unwrap();
    asked(&mut h);
    assert!(!told(&h) && quoted(&h).contains(&EDITED) && !quoted(&h).contains(&N), "{:?}", quoted(&h));
    go(&mut h);
    frames_until(&mut h, |app| idle(app) && results(app, EDITED) == 2);
    assert_eq!((painter.painted.load(Ordering::SeqCst), out_of_date(&mut h)), (4, json!([])));
}

/// A card a batch feeds runs once for each item. Between two others it is kept, or made anew, with all
/// its items.
#[test]
fn a_card_between_that_runs_once_per_item_is_kept_or_made_whole() {
    const BATCH: NodeId = NodeId::from_bytes([95; 16]);
    const LAST: NodeId = NodeId::from_bytes([99; 16]);
    // The last card of the row is the one in the middle here.
    let (mut h, painter) = row(PRICED, false);
    let painted = |painter: &Painter| painter.painted.load(Ordering::SeqCst);
    let session = &mut h.state_mut().session;
    for (id, kind, x, y) in [(BATCH, nodecraft_nodes::batch::ID, 150.0, 620.0), (LAST, nodecraft_nodes::layers::ID, 1400.0, 120.0)] {
        session.dispatch("node.create", &json!({"canvas": C, "id": id, "kind": kind, "pos": {"x": x, "y": y}})).unwrap();
    }
    for (card, name, value) in [(BATCH, "text", "Make it blue\nMake it red"), (EDITED, "prompt", "")] {
        session.dispatch("node.param_set", &json!({"canvas": C, "id": card, "name": name, "value": Value::Text(value.into())})).unwrap();
    }
    for (n, from, to) in [(86u8, (BATCH, "item"), (EDITED, "prompt")), (87, (EDITED, "out"), (LAST, nodecraft_nodes::layers::INPUT))] {
        let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": from.0, "port": from.1}, "to": {"node": to.0, "port": to.1}, "order": 0});
        session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }
    ask(&mut h, &[EDITED, LAST]);
    go(&mut h);
    frames_until(&mut h, |app| idle(app) && results(app, EDITED) == 2 && results(app, LAST) > 0);
    frames_until(&mut h, |app| app.live.settled());
    assert_eq!((painted(&painter), out_of_date(&mut h)), (2 + 2, json!([])), "once for each of the two items");
    let go_on = |h: &mut Harness<'static, NodeCraftApp>| {
        let runs = h.state_mut().runs.as_mut().unwrap();
        runs.test_failed(C, N, "it has no picture of that");
        runs.test_never_started(C, LAST);
        h.state_mut().request_runs(vec![N, LAST], RunKind::Continue).unwrap();
        asked(h);
    };
    go_on(&mut h);
    assert_eq!(quoted(&h), [N, MIDDLE, EDITED, LAST]);
    let start = start(&h);
    assert!(start.contains("0.12 USD"), "the first card, and both items of the one between: {start}");
    click(&mut h, "Cancel");

    // The first card's result is used as it is: all that is made from it is right, each item too.
    h.state_mut().session.dispatch("node.cache_set", &json!({"canvas": C, "id": N, "enabled": true})).unwrap();
    go_on(&mut h);
    assert_eq!(quoted(&h), []);
    assert_eq!(painted(&painter), 4);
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

/// A result chosen on a local card (#1285) holds back what is after it until the paid card before it takes
/// the result it has for its old words again: the paid card at the end, which runs then, is one that Run
/// changed sets a provider up for.
#[test]
fn run_changed_sets_up_the_provider_of_a_card_that_a_chosen_result_held_back() {
    let (mut h, painter) = row(PRICED, false);
    let says = |h: &mut Harness<'static, NodeCraftApp>, words: &str| {
        let params = json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text(words.into())});
        h.state_mut().session.dispatch("node.param_set", &params).unwrap();
    };
    h.state_mut().session.dispatch("node.cache_set", &json!({"canvas": C, "id": N, "enabled": true})).unwrap();
    for (words, made) in [("A dune", 2), ("A lake", 3)] {
        says(&mut h, words);
        ask(&mut h, &[N]);
        go(&mut h);
        frames_until(&mut h, |app| idle(app) && results(app, N) == made && results(app, MIDDLE) >= made && app.live.settled());
    }
    // The picture that the last card was made from.
    let first = h.state().session.document().canvases()[&C].nodes()[&MIDDLE].history[0].id;
    h.state_mut().session.dispatch("history.select", &json!({"canvas": C, "id": MIDDLE, "generation": first})).unwrap();
    says(&mut h, "A dune");
    let app = h.state();
    let stale = nodecraft_exec::staleness::stale(&app.session.document().canvases()[&C], app.session.kinds()).unwrap();
    assert_eq!(stale, [N].into());
    let roots = super::super::runs::whole_roots(&app.session, C, false, &stale, &app.provider_settings());
    assert!(roots.contains(&EDITED), "{roots:?}");
    h.state_mut().request_whole(RunKind::Changed).unwrap();
    asked(&mut h);
    assert_eq!(quoted(&h), [EDITED]);
    assert_eq!(painter.painted.load(Ordering::SeqCst), 4);
}
