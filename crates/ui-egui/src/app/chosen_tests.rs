//! Going on with several results (#1248), driven with real pointer and key events: ticks in a card's
//! results, in the image viewer, in the Library's History tab and among a batch's items, and what they
//! become. A fake run host keeps every run that is asked for; nothing reaches a provider.
use super::*;
use crate::app::appearance::look_tests::{save_both, shell};
use crate::app::batch_review::BatchReview;
use crate::app::tests::pictures;
use crate::app::viewer::tests::{asset, scene};
use crate::history::choose;
use egui::accesskit::{Role as Access, Toggled};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::{
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    provider_routing::ProviderRouting,
    run_cmds::{BudgetState, PreparedRun, RunCatalog},
};
use nodecraft_graph::{Change, Edge, Generation, ItemKey};
use nodecraft_types::{EdgeId, ItemId};
use std::sync::Mutex;

const C: CanvasId = CanvasId::from_bytes([0xc1; 16]);
const OTHER: CanvasId = CanvasId::from_bytes([0xc2; 16]);
/// Five pictures and a batch of three; the fourth is in use.
const FOX: NodeId = NodeId::from_bytes([0xa1; 16]);
/// A priced card that takes one picture a job, fed by the fox.
const TURN: NodeId = NodeId::from_bytes([0xa2; 16]);
/// Three pictures, the last in use, that feed a free card.
const SNOW: NodeId = NodeId::from_bytes([0xa5; 16]);
/// The free card, which works by itself.
const SMALL: NodeId = NodeId::from_bytes([0xa3; 16]);
/// Two texts that feed nothing.
const WORDS: NodeId = NodeId::from_bytes([0xa4; 16]);

type Window = Harness<'static, NodeCraftApp>;
type Runs = Arc<Mutex<Vec<PreparedRun>>>;

const CATALOG: &str = r#"
[[model]]
id = "mock-square"
provider = "mock"
provider_model = "mock-image"
label = "Mock image"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.04 USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]

[[model]]
id = "mock-writer"
provider = "mock"
provider_model = "mock-text"
label = "Mock writer"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.01 USD" }
[[model.modes]]
id = "text-to-text"
output = "text"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]

[[model]]
id = "mock-turn"
provider = "mock"
provider_model = "mock-image"
label = "Mock turnaround"
description = "Public deterministic test fixture that takes one picture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.25 USD" }
[[model.modes]]
id = "edit"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }, { role = "image", modality = "image", min = 1, max = 1 }]
"#;

fn g(n: u8) -> GenerationId {
    GenerationId::from_bytes([0x40 + n; 16])
}

fn text(text: &str) -> Value {
    Value::Text(text.into())
}

fn app() -> (NodeCraftApp, Runs) {
    app_with(Vec::new(), &[])
}

/// The same with more cards and the files they hold.
fn app_with(more: Vec<Node>, held: &[Vec<u8>]) -> (NodeCraftApp, Runs) {
    let snapshot = GenerationCatalog::new(RunCatalog::new(nodecraft_catalog::Catalog::from_toml(CATALOG).unwrap()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let make = |id, kind: &str, values: &[(&str, Value)], title: &str, [x, y]: [f32; 2]| {
        let values = values.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
        let mut node = kinds.get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = nodecraft_graph::Position { x, y };
        node
    };
    let size = [600, 400];
    let files: Vec<_> = (0..8).map(|n| scene(size, n, false)).collect();
    let picture = |n: usize| Value::Media(asset(&files[n], "image/png", size));
    // An image model gives a list of pictures.
    let listed = |n: usize| Value::List(vec![picture(n)]);
    let made = |n: u8, value| Generation::new(g(n), vec![value]);
    let mut fox = make(FOX, "generation.image", &[("model", text("mock-square")), ("prompt", text("A fox in the snow"))], "Fox", [-700.0, -260.0]);
    let mut series = made(6, Value::List((5..8).map(listed).collect()));
    series.items = (1..4).map(|n: u8| vec![ItemKey { batch: WORDS, item: ItemId::from_bytes([n; 16]) }]).collect();
    fox.history = (1..=5).map(|n| made(n, listed(usize::from(n) - 1))).chain([series]).collect();
    fox.active = Some(g(4));
    let turn = make(TURN, "generation.image", &[("model", text("mock-turn")), ("prompt", text("Seen from behind"))], "Turnaround", [-180.0, -260.0]);
    let mut snow = make(SNOW, "image.resize", &[], "Snow", [-700.0, 760.0]);
    snow.history = (0..3).map(|n| made(20 + n, picture(usize::from(n)))).collect();
    snow.active = Some(g(22));
    let small = make(SMALL, "image.resize", &[], "Thumbnail", [-180.0, 760.0]);
    let mut words = make(WORDS, "generation.text", &[("model", text("mock-writer")), ("prompt", text("A line"))], "Lines", [-700.0, 330.0]);
    words.history = vec![made(8, text("Snow falls.")), made(9, text("The fox waits."))];
    words.active = Some(g(9));
    let input = |node: &Node| node.inputs.iter().find(|port| port.port_type.modality == Modality::Image).unwrap().name.clone();
    let wire = |n: u8, from: &Node, to: &Node| {
        let edge = Edge {
            id: EdgeId::from_bytes([n; 16]),
            from: Endpoint { node: from.id, port: from.outputs[0].name.clone() },
            to: Endpoint { node: to.id, port: input(to) },
            order: 0,
        };
        Change::Connect { canvas: C, edge }
    };
    let wires = [wire(1, &fox, &turn), wire(2, &snow, &small)];
    let mut project = Project::new(ProjectId::from_bytes([0xc3; 16]), "Foxes").unwrap();
    let canvases = [(C, "Canvas"), (OTHER, "Second")].map(|(id, name)| Change::AddCanvas { canvas: Canvas::new(id, name) });
    let cards = [fox, turn, snow, small, words].into_iter().chain(more).map(|node| Change::AddNode { canvas: C, node });
    for change in canvases.into_iter().chain(cards).chain(wires) {
        change.apply(&mut project).unwrap();
    }
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    resources.insert(BudgetState { budgets: nodecraft_exec::cost::Budgets::default(), spent: nodecraft_exec::cost::Spent::default() });
    let runs: Runs = Arc::default();
    let sink = runs.clone();
    let mut services = Services::default();
    services
        .register_run_host(move |run| {
            sink.lock().unwrap().push(run);
            Ok(json!({"accepted": true}))
        })
        .unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(nodecraft_provider_testkit::mock::MockProvider::standard())).unwrap();
    for node in [FOX, TURN, WORDS] {
        routing.select(node, "mock", binding.target()).unwrap();
    }
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing).unwrap();
    for file in files.iter().chain(held) {
        session.import_asset(file).unwrap();
    }
    (NodeCraftApp::from_session(session, C).unwrap(), runs)
}

/// Frames until every picture is there, every card has worked and nothing moves.
fn settle(h: &mut Window) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    h.run_steps(8);
    loop {
        pictures(h);
        h.run_steps(8);
        let app = h.state();
        if app.previews.test_pending_and_failed().0 == 0 && app.viewing.loupe.settled() && !app.live.working() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert!(std::time::Instant::now() < deadline, "the window never came to rest");
    }
}

fn window_of(size: Vec2) -> (Window, Runs) {
    shown(app(), size)
}

fn shown((app, runs): (NodeCraftApp, Runs), size: Vec2) -> (Window, Runs) {
    let mut h = Harness::builder().with_step_dt(1.0 / 60.0).with_max_steps(200).with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    settle(&mut h);
    (h, runs)
}

fn window() -> (Window, Runs) {
    window_of(Vec2::new(1400.0, 900.0))
}

fn click(h: &mut Window, pos: Pos2) {
    h.hover_at(pos);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    settle(h);
}

/// Presses what is called `name` with the pointer.
fn press(h: &mut Window, role: Access, name: &str) {
    settle(h);
    let at = h.get_by_role_and_label(role, name).rect().center();
    click(h, at);
}

fn key(h: &mut Window, modifiers: egui::Modifiers, key: egui::Key) {
    h.key_press_modifiers(modifiers, key);
    settle(h);
}

/// Opens the fox's results with boxes to tick.
fn choosing(h: &mut Window) {
    press(h, Access::Button, "Results: 4 of 6");
    press(h, Access::Button, choose::CHOOSE);
}

fn box_of(h: &Window, name: &str) -> Option<Toggled> {
    h.get_by_role_and_label(Access::CheckBox, name).accesskit_node().toggled()
}

fn canvas(h: &Window) -> &Canvas {
    h.state().session.document().canvases().get(&C).unwrap()
}

/// What feeds the picture input of `node`.
fn feeds(h: &Window, node: NodeId) -> Vec<NodeId> {
    canvas(h).edges().values().filter(|edge| edge.to.node == node).map(|edge| edge.from.node).collect()
}

fn ticks(h: &Window) -> usize {
    h.state().chosen.shown.picks.len()
}

/// What the notice says.
fn told(h: &Window) -> String {
    let said = h.state().notice.clone().unwrap_or_default();
    assert!(
        h.query_all_by(|node| [node.label(), node.value()].into_iter().flatten().any(|shown| shown.contains(&said))).next().is_some(),
        "{said:?} isn't shown"
    );
    said
}

fn run(h: &mut Window, command: &str) {
    h.state_mut().session.dispatch(command, &serde_json::Value::Null).unwrap();
    settle(h);
}

#[test]
fn ticked_results_go_on_in_one_step_and_say_how_many_jobs_and_what_they_cost() {
    let (mut h, runs) = window();
    let before = h.state().session.document().clone();
    choosing(&mut h);
    assert_eq!(h.get_all_by_role(Access::CheckBox).filter(|node| node.accesskit_node().label().unwrap_or_default().starts_with("Result ")).count(), 6);
    assert!(h.get_by_role_and_label(Access::Button, "Continue").accesskit_node().is_disabled(), "nothing is ticked");
    for name in ["Result 1 of 6", "Result 3 of 6", "Result 4 of 6, in use"] {
        press(&mut h, Access::CheckBox, name);
        assert_eq!(box_of(&h, name), Some(Toggled::True));
    }
    // A tick can be taken away again.
    press(&mut h, Access::CheckBox, "Result 3 of 6");
    assert_eq!((box_of(&h, "Result 3 of 6"), ticks(&h)), (Some(Toggled::False), 2));
    press(&mut h, Access::CheckBox, "Result 5 of 6");
    assert_eq!(h.state().session.document(), &before, "ticks are view state");
    press(&mut h, Access::Button, "Continue with 3");
    let batch = feeds(&h, TURN);
    assert_eq!(batch.len(), 1, "the wire is taken over");
    assert_eq!(canvas(&h).nodes()[&batch[0]].kind, nodecraft_nodes::batch::ID);
    let sources = feeds(&h, batch[0]);
    assert_eq!(sources.len(), 3);
    assert_eq!(h.state().selection.nodes().iter().copied().collect::<Vec<_>>(), batch, "the Batch is selected");
    let fox = &canvas(&h).nodes()[&FOX];
    assert_eq!((fox, fox.active), (&before.canvases()[&C].nodes()[&FOX], Some(g(4))), "the card stays as it was");
    assert_eq!(ticks(&h), 0);
    // None of the new cards lies on another card.
    let t = *h.state().theme.tokens();
    let rects: Vec<Rect> = canvas(&h).nodes().values().map(|node| payload_rect(&h.state().session, C, node, &t)).collect();
    for (n, a) in rects.iter().enumerate() {
        assert!(rects.iter().skip(n + 1).all(|b| !a.shrink(1.0).intersects(*b)), "{rects:?}");
    }
    let said = told(&h);
    assert!(
        said.contains("3 pictures go on into") && said.contains("“Turnaround”") && said.contains("3 jobs, 0.75 USD") && said.contains("Nothing has run yet"),
        "{said}"
    );
    assert!(runs.lock().unwrap().is_empty() && canvas(&h).nodes()[&TURN].history.is_empty());
    // Its button asks the usual question, with the same number and price, also where such a run may start without one.
    h.state_mut().start_at_once.settings = nodecraft_engine::settings::RunSettings { start_without_asking: true, at_most_usd_cents: 200 };
    press(&mut h, Access::Button, "Review and run");
    let question: Vec<String> = h.query_all_by(|_| true).flat_map(|node| [node.accesskit_node().label(), node.accesskit_node().value()]).flatten().collect();
    let question = question.join(" | ");
    assert!(question.contains("3 jobs · Mock turnaround") && question.contains("0.75 USD"), "{question}");
    assert!(runs.lock().unwrap().is_empty(), "asking runs nothing");
    let accept = h.get_by_label_contains("Generate for").accesskit_node().label().unwrap();
    assert!(accept.contains("0.75 USD"), "{accept}");
    press(&mut h, Access::Button, &accept);
    assert_eq!(runs.lock().unwrap().len(), 1);
}

/// What comes next is said as long as that is so: not once it was taken back, or runs already.
#[test]
fn what_comes_next_goes_when_it_is_no_longer_so() {
    let go_on = |h: &mut Window| {
        let t = *h.state().theme.tokens();
        let results = values_of_all(canvas(h), &[(FOX, g(1)), (FOX, g(2))]);
        assert!(h.state_mut().continue_with(&results, &t));
        settle(h);
        let said = told(h);
        assert!(said.contains("2 jobs, 0.50 USD. Nothing has run yet."), "{said}");
        said
    };
    let (mut h, runs) = window();
    let said = go_on(&mut h);
    run(&mut h, "edit.undo");
    assert!(h.state().notices.kind_of(&said).is_none(), "the pictures go nowhere now");
    let said = go_on(&mut h);
    // The card is run by its own button, not the notice's.
    h.state_mut().request_runs(vec![TURN], generate::RunKind::Generate).unwrap();
    settle(&mut h);
    assert!(h.state().notices.kind_of(&said).is_some(), "asking runs nothing");
    press(&mut h, Access::Button, "Generate for 0.50 USD");
    assert_eq!(runs.lock().unwrap().len(), 1);
    assert!(h.state().notices.kind_of(&said).is_none());
}

/// What costs nothing and works by itself does so for each of them; nothing else runs.
#[test]
fn a_free_card_behind_it_works_for_each_by_itself() {
    let (mut h, runs) = window();
    let used = |h: &Window| {
        let small = &canvas(h).nodes()[&SMALL];
        small.history.iter().find(|result| Some(result.id) == small.active).unwrap().clone()
    };
    assert!(used(&h).items.is_empty());
    h.state_mut().bring_into_view(&[SNOW, SMALL]);
    settle(&mut h);
    press(&mut h, Access::Button, "Results: 3 of 3");
    press(&mut h, Access::Button, choose::CHOOSE);
    press(&mut h, Access::CheckBox, "Result 1 of 3");
    press(&mut h, Access::CheckBox, "Result 2 of 3");
    press(&mut h, Access::Button, "Continue with 2");
    settle(&mut h);
    assert_eq!(used(&h).items.len(), 2, "one thumbnail of each");
    assert!(runs.lock().unwrap().is_empty());
    let said = told(&h);
    assert!(said.contains("2 pictures go on into") && said.contains("no charge"), "{said}");
    // It is part of the same step.
    run(&mut h, "edit.undo");
    assert_eq!(feeds(&h, SMALL), [SNOW]);
    settle(&mut h);
    assert!(used(&h).items.is_empty(), "and undone with it");
}

#[test]
fn undo_takes_all_of_it_back_at_once_and_redo_brings_it_again() {
    let (mut h, _) = window();
    // What a free card made by itself is no step of its own.
    let cards = |h: &Window| (canvas(h).nodes().keys().copied().collect::<Vec<_>>(), canvas(h).edges().clone());
    let before = cards(&h);
    choosing(&mut h);
    press(&mut h, Access::CheckBox, "Result 1 of 6");
    press(&mut h, Access::CheckBox, "Result 2 of 6");
    press(&mut h, Access::Button, "Continue with 2");
    let after = cards(&h);
    assert_ne!(before, after);
    h.state_mut().session.dispatch("node.title", &json!({"canvas": C, "id": TURN, "title": "Behind"})).unwrap();
    settle(&mut h);
    run(&mut h, "edit.undo");
    assert_eq!(cards(&h), after, "the later change is undone first");
    run(&mut h, "edit.undo");
    assert_eq!(cards(&h), before);
    run(&mut h, "edit.redo");
    assert_eq!(cards(&h), after);
}

#[test]
fn the_boxes_work_from_the_keyboard_and_cancel_lets_go() {
    let (mut h, _) = window();
    h.get_by_role_and_label(Access::Button, "Results: 4 of 6").focus();
    settle(&mut h);
    key(&mut h, egui::Modifiers::NONE, egui::Key::Enter);
    h.get_by_role_and_label(Access::Button, choose::CHOOSE).focus();
    settle(&mut h);
    key(&mut h, egui::Modifiers::NONE, egui::Key::Space);
    h.get_by_role_and_label(Access::CheckBox, "Result 1 of 6").focus();
    settle(&mut h);
    key(&mut h, egui::Modifiers::NONE, egui::Key::Space);
    key(&mut h, egui::Modifiers::NONE, egui::Key::Tab);
    assert!(h.get_by_role_and_label(Access::CheckBox, "Result 2 of 6").accesskit_node().is_focused());
    key(&mut h, egui::Modifiers::NONE, egui::Key::Space);
    assert_eq!(ticks(&h), 2);
    // An arrow is no step to another result while the boxes are there.
    key(&mut h, egui::Modifiers::NONE, egui::Key::ArrowLeft);
    assert_eq!(canvas(&h).nodes()[&FOX].active, Some(g(4)));
    let before = h.state().session.revision();
    press(&mut h, Access::Button, "Cancel choosing");
    assert_eq!((ticks(&h), h.state().session.revision()), (0, before));
    assert!(h.query_by_role_and_label(Access::CheckBox, "Result 1 of 6").is_none(), "the numbers are back");
    assert!(h.query_by_role_and_label(Access::Button, choose::CHOOSE).is_some());
}

#[test]
fn the_viewer_ticks_what_it_shows_and_both_of_a_comparison() {
    let (mut h, runs) = window();
    h.state_mut().view_picture(FOX, None, None);
    settle(&mut h);
    let one = "Choose this one: Result 4 of 6";
    assert_eq!(box_of(&h, one), Some(Toggled::False));
    key(&mut h, egui::Modifiers::NONE, egui::Key::T);
    assert_eq!((box_of(&h, one), ticks(&h)), (Some(Toggled::True), 1));
    // To an older one, whose box is empty.
    key(&mut h, egui::Modifiers::NONE, egui::Key::ArrowLeft);
    press(&mut h, Access::CheckBox, "Choose this one: Result 3 of 6");
    assert_eq!(ticks(&h), 2);
    // Compared, each of the two has a box: T is the second's, Shift+T the first's.
    key(&mut h, egui::Modifiers::NONE, egui::Key::C);
    assert_eq!((box_of(&h, "Choose A: Result 3 of 6"), box_of(&h, "Choose B: Result 4 of 6")), (Some(Toggled::True), Some(Toggled::True)));
    key(&mut h, egui::Modifiers::NONE, egui::Key::T);
    assert_eq!((box_of(&h, "Choose A: Result 3 of 6"), box_of(&h, "Choose B: Result 4 of 6")), (Some(Toggled::True), Some(Toggled::False)));
    key(&mut h, egui::Modifiers::SHIFT, egui::Key::T);
    assert_eq!(ticks(&h), 0);
    press(&mut h, Access::CheckBox, "Choose A: Result 3 of 6");
    // One picture of a batch, by itself.
    for _ in 0..2 {
        key(&mut h, egui::Modifiers::NONE, egui::Key::ArrowRight);
    }
    press(&mut h, Access::CheckBox, "Choose B: Result 6 of 6, picture 1 of 3");
    assert_eq!(h.state().chosen.shown.picks.iter().map(|pick| (pick.generation, pick.item)).collect::<Vec<_>>(), [(g(3), Some(0)), (g(6), Some(0))]);
    press(&mut h, Access::Button, "Continue with 2");
    assert!(h.state().viewer.is_none(), "what was made can be seen");
    assert_eq!(feeds(&h, feeds(&h, TURN)[0]).len(), 2);
    assert!(runs.lock().unwrap().is_empty());
}

#[test]
fn items_of_a_batch_are_ticked_where_they_are_looked_through() {
    let (mut h, _) = window();
    h.state_mut().session.dispatch("history.select", &json!({"canvas": C, "id": FOX, "generation": g(6)})).unwrap();
    h.state_mut().batch_review = Some(BatchReview::new(FOX));
    settle(&mut h);
    press(&mut h, Access::CheckBox, "Choose this item");
    press(&mut h, Access::Button, "Next");
    assert_eq!(box_of(&h, "Choose this item"), Some(Toggled::False));
    press(&mut h, Access::Button, "Next");
    press(&mut h, Access::CheckBox, "Choose this item");
    assert_eq!(h.state().chosen.shown.picks.iter().map(|pick| pick.item).collect::<Vec<_>>(), [Some(0), Some(2)]);
    // The strip shows the same ticks, as part of that result.
    press(&mut h, Access::Button, "Continue with 2");
    let sources = feeds(&h, feeds(&h, TURN)[0]);
    let titles: BTreeSet<&str> = sources.iter().map(|id| canvas(&h).nodes()[id].title.as_str()).collect();
    assert_eq!(titles, ["Fox · 6/6 · 1", "Fox · 6/6 · 3"].into());
}

/// A batch of fifty items of two pictures each: whichever item is looked at can be chosen, whole.
#[test]
fn items_far_into_a_large_batch_are_ticked_too() {
    let (mut h, _) = window();
    let fox = &canvas(&h).nodes()[&FOX];
    let pictures = fox.history[..2].iter().flat_map(|result| result.outputs.clone()).flat_map(|value| match value {
        Value::List(values) => values,
        value => vec![value],
    });
    let mut result = Generation::new(g(30), vec![Value::List(vec![Value::List(pictures.collect()); 50])]);
    result.items = (1..=50).map(|n: u8| vec![ItemKey { batch: WORDS, item: ItemId::from_bytes([n; 16]) }]).collect();
    h.state_mut().session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": FOX, "generation": result}]})).unwrap();
    let mut review = BatchReview::new(FOX);
    review.item = 40;
    h.state_mut().batch_review = Some(review);
    settle(&mut h);
    press(&mut h, Access::CheckBox, "Choose this item");
    assert_eq!(h.state().chosen.shown.picks.iter().map(|pick| pick.item).collect::<Vec<_>>(), [Some(80), Some(81)]);
    // All of it is too much for one Batch; the number isn't guessed at.
    press(&mut h, Access::CheckBox, "Choose this item");
    h.state_mut().tick_result(FOX, g(30));
    settle(&mut h);
    assert_eq!(ticks(&h), 0);
    assert_eq!(told(&h), "At most 32 results go on at once, and this would be more. A batch’s items can be ticked one by one.");
}

/// A card wired into a Batch with nothing behind it yet: the new one is connected already.
#[test]
fn a_batch_that_feeds_nothing_yet_is_named_and_not_to_be_connected_again() {
    let (mut h, _) = window();
    let through = NodeId::from_bytes([0xa7; 16]);
    let kind = h.state().session.kinds().get(nodecraft_nodes::batch::ID).unwrap();
    let mut batch = kind.instantiate_instance(through, nodecraft_nodes::batch::config(Modality::Text), &Default::default()).unwrap();
    batch.title = "Lines to read".into();
    h.state_mut().session.dispatch("node.add", &json!({"canvas": C, "node": batch})).unwrap();
    let from = Endpoint { node: WORDS, port: canvas(&h).nodes()[&WORDS].outputs[0].name.clone() };
    let edge = Edge { id: EdgeId::from_bytes([9; 16]), from, to: Endpoint { node: through, port: "in".into() }, order: 0 };
    h.state_mut().session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    let t = *h.state().theme.tokens();
    let results = values_of_all(canvas(&h), &[(WORDS, g(8)), (WORDS, g(9))]);
    assert!(h.state_mut().continue_with(&results, &t));
    settle(&mut h);
    assert_eq!(told(&h), "2 texts go on into “Lines to read”. No card is connected behind that yet.");
}

/// Into a bypassed card that nothing goes on from: that it is bypassed is said, and shown with one press.
#[test]
fn a_bypassed_card_that_leads_nowhere_is_named_as_such() {
    let (mut h, _) = window();
    let through = NodeId::from_bytes([0xa7; 16]);
    let make = json!({"canvas": C, "id": through, "kind": "text.replace", "pos": {"x": 900, "y": 900}});
    h.state_mut().session.dispatch("node.create", &make).unwrap();
    let from = Endpoint { node: WORDS, port: canvas(&h).nodes()[&WORDS].outputs[0].name.clone() };
    let edge = Edge { id: EdgeId::from_bytes([9; 16]), from, to: Endpoint { node: through, port: "text".into() }, order: 0 };
    h.state_mut().session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    h.state_mut().session.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [through], "bypassed": true})).unwrap();
    let t = *h.state().theme.tokens();
    let results = values_of_all(canvas(&h), &[(WORDS, g(8)), (WORDS, g(9))]);
    assert!(h.state_mut().continue_with(&results, &t));
    settle(&mut h);
    assert_eq!(told(&h), "2 texts go on into “Replace text”. No card takes them now, as “Replace text” is bypassed.");
    press(&mut h, Access::Button, "Show card");
    assert_eq!(h.state().selection.nodes().iter().copied().collect::<Vec<_>>(), [through]);
}

/// The same with a router or a Batch before the bypassed card: it is still that card that takes nothing. One
/// that is on takes them.
#[test]
fn a_bypassed_card_behind_a_router_or_a_batch_is_named_too() {
    for kind in [nodecraft_nodes::router::ID, nodecraft_nodes::batch::ID] {
        let (mut h, _) = window();
        let [between, swap] = [0xa7, 0xa9].map(|n| NodeId::from_bytes([n; 16]));
        let config =
            if kind == nodecraft_nodes::batch::ID { nodecraft_nodes::batch::config(Modality::Text) } else { nodecraft_nodes::router::config(Modality::Text) };
        let mut through = h.state().session.kinds().get(kind).unwrap().instantiate_instance(between, config, &Default::default()).unwrap();
        through.title = "Lines to read".into();
        h.state_mut().session.dispatch("node.add", &json!({"canvas": C, "node": through})).unwrap();
        let make = json!({"canvas": C, "id": swap, "kind": "text.replace", "pos": {"x": 900, "y": 900}});
        h.state_mut().session.dispatch("node.create", &make).unwrap();
        for (n, from, (to, port)) in [(9, WORDS, (between, "in")), (10, between, (swap, "text"))] {
            let from = Endpoint { node: from, port: canvas(&h).nodes()[&from].outputs[0].name.clone() };
            let edge = Edge { id: EdgeId::from_bytes([n; 16]), from, to: Endpoint { node: to, port: port.into() }, order: 0 };
            h.state_mut().session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
        }
        h.state_mut().session.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [swap], "bypassed": true})).unwrap();
        let t = *h.state().theme.tokens();
        let results = values_of_all(canvas(&h), &[(WORDS, g(8)), (WORDS, g(9))]);
        assert!(h.state_mut().continue_with(&results, &t));
        settle(&mut h);
        assert_eq!(told(&h), "2 texts go on into “Lines to read”. No card takes them now, as “Replace text” is bypassed.", "{kind}");
        press(&mut h, Access::Button, "Show card");
        assert_eq!(h.state().selection.nodes().iter().copied().collect::<Vec<_>>(), [swap]);
    }
}

/// A Layer Editor behind the snow, with a layer placed for its result in use.
fn poster(h: &mut Window) -> NodeId {
    let editor = NodeId::from_bytes([0xa8; 16]);
    let mut node = h.state().session.kinds().get("image.layers").unwrap().instantiate_instance(editor, Default::default(), &Default::default()).unwrap();
    node.title = "Poster".into();
    node.pos = nodecraft_graph::Position { x: 340.0, y: 760.0 };
    let from = Endpoint { node: SNOW, port: canvas(h).nodes()[&SNOW].outputs[0].name.clone() };
    let edge = Edge { id: EdgeId::from_bytes([9; 16]), from, to: Endpoint { node: editor, port: "layers".into() }, order: 0 };
    let content = json!({"kind": "source", "origin": SNOW, "nth": 0, "fit": true});
    let layers = json!([{"id": "snow", "name": "Snow", "x": 300, "y": 300, "width": 500, "height": 400, "content": content}]);
    let session = &mut h.state_mut().session;
    session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
    session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    session.dispatch("node.layers_set", &json!({"canvas": C, "id": editor, "layers": layers})).unwrap();
    settle(h);
    editor
}

/// Layers placed for the result in use go on with a chosen one, and the notice says so.
#[test]
fn a_layer_editor_behind_it_keeps_its_layers_and_the_notice_says_so() {
    let (mut h, _) = window();
    let editor = poster(&mut h);
    let t = *h.state().theme.tokens();
    let results = values_of_all(canvas(&h), &[(SNOW, g(20)), (SNOW, g(21))]);
    assert!(h.state_mut().continue_with(&results, &t));
    settle(&mut h);
    let said = told(&h);
    assert!(said.contains("What you cut or placed in “Poster” is kept, now with chosen results."), "{said}");
    let listed = h.state_mut().session.dispatch("layers.list", &json!({"canvas": C, "id": editor})).unwrap();
    let shown: Vec<_> = listed["layers"].as_array().unwrap().iter().map(|layer| (layer["x"].as_f64().unwrap(), layer["content"]["nth"].clone())).collect();
    assert_eq!(shown[0], (300.0, json!(0)));
    assert_eq!(shown.len(), 2, "the other one is a layer of its own");
}

/// Such a Layer Editor behind a Batch, in which another card has no result.
fn poster_behind_a_batch(h: &mut Window) {
    let through = NodeId::from_bytes([0xa9; 16]);
    let editor = poster(h);
    let (config, port) = (nodecraft_nodes::batch::config(Modality::Image), canvas(h).nodes()[&SNOW].outputs[0].name.clone());
    let node = h.state().session.kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(through, config, &Default::default()).unwrap();
    let empty = NodeId::from_bytes([0xaa; 16]);
    let session = &mut h.state_mut().session;
    session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
    // The card without a result: a Thumbnail that was given nothing.
    session.dispatch("node.create", &json!({"canvas": C, "id": empty, "kind": "image.resize", "pos": {"x": -180, "y": 1200}})).unwrap();
    session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([9; 16])})).unwrap();
    let wires = [(9, SNOW, port.as_str(), through, "in"), (10, empty, port.as_str(), through, "in"), (11, through, "item", editor, "layers")];
    for (order, (n, from, output, to, input)) in wires.into_iter().enumerate() {
        let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": output}, "to": {"node": to, "port": input}, "order": order});
        session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }
    let content = json!({"kind": "source", "origin": through, "nth": 0, "fit": true});
    let layers = json!([{"id": "snow", "name": "Snow", "x": 300, "y": 300, "width": 500, "height": 400, "content": content}]);
    session.dispatch("node.layers_set", &json!({"canvas": C, "id": editor, "layers": layers})).unwrap();
    settle(h);
}

/// Nobody can say then which layer shows what.
#[test]
fn layers_that_cant_be_followed_are_named_in_the_notice() {
    let (mut h, _) = window();
    poster_behind_a_batch(&mut h);
    let t = *h.state().theme.tokens();
    let results = values_of_all(canvas(&h), &[(SNOW, g(20)), (SNOW, g(21))]);
    assert!(h.state_mut().continue_with(&results, &t));
    settle(&mut h);
    let said = told(&h);
    assert!(
        said.contains("but that can’t run yet: “Poster” needs the results in “Batch”, and a card in there has none. Run that card first. “Poster” takes all 2"),
        "{said}"
    );
    assert!(said.contains("A Batch before “Poster” has no result for one of its cards") && said.contains("Check it before you run it."), "{said}");
    // Nothing else says so: it waits for the person, but not for longer than there is something to check.
    h.run_steps((notices::TIMEOUT_SECS * 60.0) as usize + 60);
    assert_eq!(told(&h), said);
    run(&mut h, "edit.undo");
    assert!(h.state().notices.kind_of(&said).is_none());
}

/// The card in the way is bypassed and has nothing to pass on: running it would not help, so that is what is said.
#[test]
fn a_bypassed_card_that_stops_the_next_run_is_named_in_the_notice() {
    let (mut h, _) = window();
    poster_behind_a_batch(&mut h);
    h.state_mut().session.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [NodeId::from_bytes([0xaa; 16])], "bypassed": true})).unwrap();
    let t = *h.state().theme.tokens();
    let results = values_of_all(canvas(&h), &[(SNOW, g(20)), (SNOW, g(21))]);
    assert!(h.state_mut().continue_with(&results, &t));
    settle(&mut h);
    let said = told(&h);
    assert!(said.contains("but that can’t run yet: Resize is bypassed and has nothing to pass on to Batch; switch bypass off or remove the wire."), "{said}");
}

/// A result file is looked at with its own colours, and so is the card it goes on in, whose menu offers the
/// profile as that of a file that was added.
#[test]
fn a_chosen_picture_shows_the_same_colours_in_its_card() {
    let p3 = nodecraft_media::display_p3_png(64, 64, [200, 100, 50]).unwrap();
    let mut file = asset(&p3, "image/png", [64, 64]);
    file.meta = nodecraft_types::MediaMeta { color_profile: nodecraft_format::image_color_profile(&p3), ..Default::default() };
    let made = NodeId::from_bytes([0xab; 16]);
    let mut node = Node::new(made, "test.gen");
    node.title = "Wide".into();
    node.outputs = vec![nodecraft_graph::Port { name: "out".into(), port_type: nodecraft_types::PortType { modality: Modality::Image, many: false } }];
    (node.history, node.active) = (vec![Generation::new(g(30), vec![Value::Media(file.clone())])], Some(g(30)));
    let (mut h, _) = shown(app_with(vec![node], std::slice::from_ref(&p3)), Vec2::new(1400.0, 900.0));
    let t = *h.state().theme.tokens();
    h.state_mut().continue_chosen(Some((made, g(30))), &t);
    settle(&mut h);
    let card = canvas(&h).nodes().values().find(|node| node.title.starts_with("Wide ·")).unwrap().clone();
    let Some(Value::Media(held)) = card.params.get("asset") else { panic!("no file: {card:?}") };
    let pixel = |meta| nodecraft_format::decode_image(meta, &p3, &Default::default()).unwrap().1.into_rgba8().get_pixel(9, 9).0;
    assert_eq!(pixel(&held.meta), pixel(&file.meta));
    assert_ne!(pixel(&held.meta), [200, 100, 50, 255], "the profile is used");
    assert_eq!((held.meta.width, held.meta.color_space), (Some(64), Some(nodecraft_types::ColorSpace::IccProfile)));
    // It still counts as a copy of that result, also with its profile ignored.
    for apply in [true, false] {
        h.state_mut().session.dispatch("image.use_profile", &json!({"canvas": C, "id": card.id, "apply": apply})).unwrap();
        h.state_mut().selection.only(card.id);
        h.state_mut().open_details(None);
        settle(&mut h);
        assert!(h.query_by_label("The selected card holds a copy of this result.").is_some(), "{apply}");
    }
}

#[test]
fn the_history_tab_goes_on_with_ticked_results() {
    let (mut h, _) = window();
    h.state_mut().library.open = true;
    h.state_mut().library.browsers.tab = library_browsers::Tab::History;
    settle(&mut h);
    for name in ["Fox · 5/6", "Fox · 2/6"] {
        h.get_by_role_and_label(Access::CheckBox, name).scroll_to_me();
        h.run_steps(24);
        press(&mut h, Access::CheckBox, name);
    }
    if h.query_by_role_and_label(Access::Button, "Continue with 2").is_none() {
        press(&mut h, Access::Button, "More for the ticked");
    }
    press(&mut h, Access::Button, "Continue with 2");
    let sources = feeds(&h, feeds(&h, TURN)[0]);
    let titles: Vec<&str> = sources.iter().map(|id| canvas(&h).nodes()[id].title.as_str()).collect();
    assert_eq!(titles.iter().copied().collect::<BTreeSet<_>>(), ["Fox · 2/6", "Fox · 5/6"].into());
    assert!(
        !h.state_mut().library.browsers.ticked(&Session::new(Project::new(ProjectId::from_bytes([1; 16]), "x").unwrap()).unwrap(), C).is_some_and(|_| true)
    );
}

#[test]
fn results_that_feed_nothing_become_a_batch_and_one_needs_none() {
    let (mut h, _) = window();
    press(&mut h, Access::Button, "Results: 2 of 2");
    press(&mut h, Access::Button, choose::CHOOSE);
    press(&mut h, Access::CheckBox, "Result 1 of 2");
    press(&mut h, Access::CheckBox, "Result 2 of 2, in use");
    let wires = canvas(&h).edges().len();
    press(&mut h, Access::Button, "Continue with 2");
    assert_eq!(canvas(&h).edges().len(), wires + 2, "only into the Batch");
    let said = told(&h);
    assert!(said.contains("2 texts are in a Batch now. Connect it to the card that should go on with them."), "{said}");
    // Text and pictures don't go in one Batch, and the strip says so before anything is pressed.
    press(&mut h, Access::Button, "Results: 2 of 2");
    press(&mut h, Access::Button, choose::CHOOSE);
    press(&mut h, Access::CheckBox, "Result 1 of 2");
    h.state_mut().tick_result(FOX, g(1));
    settle(&mut h);
    assert!(h.get_by_role_and_label(Access::Button, "Continue with 2").accesskit_node().is_disabled());
    assert!(h.query_by_label_contains("A Batch holds one kind of thing").is_some());
    assert!(h.query_by_label("1 more ticked on other cards").is_some());
    press(&mut h, Access::Button, "Cancel choosing");
    // One result goes on without a Batch, from its own menu.
    let t = *h.state().theme.tokens();
    h.state_mut().continue_chosen(Some((FOX, g(2))), &t);
    settle(&mut h);
    let from = feeds(&h, TURN);
    assert_eq!(canvas(&h).nodes()[&from[0]].kind, "source.image");
    let said = told(&h);
    assert!(said.contains("1 picture goes on into") && said.contains("1 job, 0.25 USD"), "{said}");
}

#[test]
fn details_of_a_card_made_this_way_are_those_of_the_result_it_holds() {
    let (mut h, _) = window();
    let t = *h.state().theme.tokens();
    h.state_mut().continue_chosen(Some((FOX, g(2))), &t);
    settle(&mut h);
    let made = feeds(&h, TURN)[0];
    h.state_mut().selection.only(made);
    h.state_mut().open_details(None);
    settle(&mut h);
    assert!(h.query_by_label("The selected card holds a copy of this result.").is_some());
    assert!(h.query_by_label("Result 2 of 6").is_some());
    // With another picture in it, it says nothing of that result.
    let other = canvas(&h).nodes()[&SNOW].history[0].outputs[0].clone();
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": C, "id": made, "name": "asset", "value": other})).unwrap();
    settle(&mut h);
    assert!(h.query_by_label("The selected card holds a copy of this result.").is_none());
}

#[test]
fn ticks_stay_with_their_canvas_and_go_with_their_result() {
    let (mut h, _) = window();
    choosing(&mut h);
    press(&mut h, Access::CheckBox, "Result 1 of 6");
    press(&mut h, Access::CheckBox, "Result 2 of 6");
    h.state_mut().show_canvas(OTHER);
    settle(&mut h);
    assert_eq!(ticks(&h), 0);
    h.state_mut().show_canvas(C);
    settle(&mut h);
    assert_eq!(ticks(&h), 2);
    h.state_mut().session.dispatch("history.delete", &json!({"canvas": C, "id": FOX, "generation": g(1)})).unwrap();
    settle(&mut h);
    assert_eq!(ticks(&h), 1);
}

#[test]
fn who_may_only_look_at_a_project_is_told_so() {
    let (mut h, _) = window();
    h.state_mut().session.set_access(nodecraft_engine::access::Access::new(nodecraft_sync::Role::View, None).unwrap());
    settle(&mut h);
    press(&mut h, Access::Button, "Results: 4 of 6");
    assert!(h.get_by_role_and_label(Access::Button, choose::CHOOSE).accesskit_node().is_disabled());
    h.state_mut().tick_result(FOX, g(1));
    h.state_mut().view_picture(FOX, None, None);
    settle(&mut h);
    assert_eq!(ticks(&h), 0);
    key(&mut h, egui::Modifiers::NONE, egui::Key::T);
    assert_eq!(ticks(&h), 0);
    assert!(h.query_by_role_and_label(Access::CheckBox, "Choose this one: Result 4 of 6").is_none());
}

#[test]
fn no_more_than_one_batch_takes_can_be_ticked() {
    let (mut h, _) = window();
    // Thirty more results.
    let picture = canvas(&h).nodes()[&FOX].history[0].outputs[0].clone();
    for n in 0..30u8 {
        let results = json!([{"node": FOX, "generation": {"id": GenerationId::from_bytes([0x80 + n; 16]), "outputs": [picture]}}]);
        h.state_mut().session.dispatch("run.record", &json!({"canvas": C, "results": results})).unwrap();
    }
    settle(&mut h);
    let all: Vec<_> = canvas(&h).nodes()[&FOX].history.iter().map(|result| result.id).collect();
    h.state_mut().choose_results(Some(FOX));
    all.iter().for_each(|id| h.state_mut().tick_result(FOX, *id));
    settle(&mut h);
    assert_eq!(ticks(&h), 32);
    assert_eq!(h.state().chosen.shown.full(), Some(choose::FULL));
    press(&mut h, Access::Button, "Results: 36 of 36");
    assert!(h.query_by_role_and_label(Access::Button, "Continue with 32").is_some());
    // Those that don't fit scroll into view.
    let boxes = h.get_all_by_role(Access::CheckBox).filter(|node| node.accesskit_node().label().unwrap_or_default().starts_with("Result ")).count();
    assert!(boxes > 0 && boxes < 36, "{boxes}");
}

/// All of the boxes and buttons lie in the window, in the smallest one and at twice the size.
#[test]
fn it_fits_the_smallest_window_and_a_large_interface() {
    for (size, percent) in [(Vec2::new(320.0, 240.0), 100), (Vec2::new(640.0, 480.0), 200), (Vec2::new(1280.0, 720.0), 200)] {
        let (mut h, _) = window_of(size);
        h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
        h.state_mut().view_picture(FOX, None, None);
        settle(&mut h);
        key(&mut h, egui::Modifiers::NONE, egui::Key::T);
        key(&mut h, egui::Modifiers::NONE, egui::Key::C);
        key(&mut h, egui::Modifiers::NONE, egui::Key::T);
        assert_eq!(ticks(&h), 2, "{size} {percent}");
        let area = h.ctx.content_rect();
        for (role, name) in [(Access::CheckBox, "Choose A: Result 4 of 6"), (Access::CheckBox, "Choose B: Result 3 of 6"), (Access::Button, "Continue with 2")]
        {
            h.get_by_role_and_label(role, name).scroll_to_me();
            h.run_steps(24);
            let rect = h.get_by_role_and_label(role, name).rect();
            assert!(area.expand(1.0).contains_rect(rect), "{size} {percent}: {name} at {rect:?} leaves {area:?}");
        }
        press(&mut h, Access::Button, "Continue with 2");
        assert_eq!(feeds(&h, feeds(&h, TURN)[0]).len(), 2, "{size} {percent}");
    }
}

#[test]
fn workers_can_ask_for_frames_while_results_are_chosen() {
    let (mut h, _) = window();
    choosing(&mut h);
    press(&mut h, Access::CheckBox, "Result 1 of 6");
    crate::app::tool_escape_tests::while_workers_ask(&mut h, 40);
    h.state_mut().view_picture(FOX, None, None);
    crate::app::tool_escape_tests::while_workers_ask(&mut h, 40);
    h.state_mut().batch_review = Some(BatchReview::new(FOX));
    crate::app::tool_escape_tests::while_workers_ask(&mut h, 40);
}

/// `NODECRAFT_SHOTS=/abs/folder … nextest run --run-ignored only -E 'test(pictures_of_chosen)'`.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_chosen_results() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    let open = |size| {
        let mut h = shell(app().0, size, ThemeKind::Dark);
        let ctx = h.ctx.clone();
        // The fox and the card behind it, whole.
        h.state_mut().dispatch_navigation(&ctx, "canvas.pan_to", &json!({"x": -280.0, "y": 0.0})).unwrap();
        settle(&mut h);
        h
    };
    let big = Vec2::new(1280.0, 860.0);
    let mut h = open(big);
    save_both(&mut h, &folder, "before");
    choosing(&mut h);
    for name in ["Result 1 of 6", "Result 3 of 6", "Result 5 of 6"] {
        press(&mut h, Access::CheckBox, name);
    }
    save_both(&mut h, &folder, "ticks");
    press(&mut h, Access::Button, "Continue with 3");
    h.run_steps(30);
    settle(&mut h);
    save_both(&mut h, &folder, "on-the-canvas");
    press(&mut h, Access::Button, "Review and run");
    save_both(&mut h, &folder, "price-question");
    let mut h = open(big);
    h.state_mut().tick_result(FOX, g(1));
    h.state_mut().view_picture(FOX, None, None);
    settle(&mut h);
    save_both(&mut h, &folder, "viewer");
    key(&mut h, egui::Modifiers::NONE, egui::Key::T);
    key(&mut h, egui::Modifiers::NONE, egui::Key::C);
    save_both(&mut h, &folder, "compare");
    let mut h = open(big);
    h.state_mut().session.dispatch("history.select", &json!({"canvas": C, "id": FOX, "generation": g(6)})).unwrap();
    h.state_mut().batch_review = Some(BatchReview::new(FOX));
    settle(&mut h);
    press(&mut h, Access::CheckBox, "Choose this item");
    save_both(&mut h, &folder, "batch-items");
    let mut h = open(big);
    h.state_mut().library.open = true;
    h.state_mut().library.browsers.tab = library_browsers::Tab::History;
    settle(&mut h);
    for name in ["Fox · 5/6", "Fox · 4/6"] {
        press(&mut h, Access::CheckBox, name);
    }
    save_both(&mut h, &folder, "history");
    let mut h = open(big);
    poster(&mut h);
    let t = *h.state().theme.tokens();
    let results = values_of_all(canvas(&h), &[(SNOW, g(20)), (SNOW, g(21))]);
    assert!(h.state_mut().continue_with(&results, &t));
    settle(&mut h);
    save_both(&mut h, &folder, "layers-kept");
    let mut h = open(big);
    poster_behind_a_batch(&mut h);
    assert!(h.state_mut().continue_with(&results, &t));
    settle(&mut h);
    save_both(&mut h, &folder, "layers-to-check");
    let ticked = |size, percent| {
        let mut h = open(size);
        h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
        settle(&mut h);
        h.state_mut().choose_results(Some(FOX));
        h.state_mut().tick_result(FOX, g(1));
        h.state_mut().tick_result(FOX, g(3));
        h
    };
    for (size, percent, name) in [(Vec2::new(320.0, 240.0), 100, "smallest"), (Vec2::new(640.0, 480.0), 100, "small"), (big, 200, "twice")] {
        let mut h = ticked(size, percent);
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_navigation(&ctx, "canvas.pan_to", &json!({"x": -470.0, "y": -40.0})).unwrap();
        settle(&mut h);
        h.get_by_role_and_label(Access::Button, "Results: 4 of 6").click();
        settle(&mut h);
        save_both(&mut h, &folder, &format!("{name}-ticks"));
        let mut h = ticked(size, percent);
        h.state_mut().view_picture(FOX, None, None);
        settle(&mut h);
        key(&mut h, egui::Modifiers::NONE, egui::Key::C);
        h.get_by_role_and_label(Access::Button, "Continue with 2").scroll_to_me();
        settle(&mut h);
        save_both(&mut h, &folder, &format!("{name}-compare"));
    }
}
