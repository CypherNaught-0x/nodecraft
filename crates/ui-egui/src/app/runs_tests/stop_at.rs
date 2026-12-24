//! "Stop at" in the run dialog, going on after a run stopped there, and jobs that wait for another
//! run's (#1239).
use super::super::generate::{CONTINUE_HIGHER, RunKind};
use super::*;
use nodecraft_providers::{BoxFuture, JobHandle, JobProgress, Provider, ProviderError, ProviderJob, Submission};

const SECOND: NodeId = NodeId::from_bytes([97; 16]);
const BATCH: NodeId = NodeId::from_bytes([98; 16]);
const CONSENT: &str = "Accept the unknown part of the price";

/// The mock, one job at a time, its images ones that can be shown.
#[derive(Clone)]
struct OneAtATime {
    mock: MockProvider,
    go: Arc<std::sync::atomic::AtomicBool>,
}
impl Provider for OneAtATime {
    fn id(&self) -> &str {
        "mock"
    }
    fn max_jobs_at_once(&self) -> Option<usize> {
        Some(1)
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let sent = self.mock.submit(job);
        Box::pin(async move {
            let mut sent = sent.await?;
            if let Submission::Finished(completed) = &mut sent {
                completed.outputs = batch_back::picture([200, 110, 50]).outputs;
            }
            Ok(sent)
        })
    }
    fn poll<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        if self.go.load(Ordering::SeqCst) {
            return self.mock.poll(handle);
        }
        Box::pin(async { Ok(JobProgress::Running { fraction: None, message: None, partial: None }) })
    }
    fn cancel<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        self.mock.cancel(handle)
    }
    fn poll_interval_ms(&self, _: &JobProgress) -> u64 {
        2
    }
}

/// N and a card beside it on `model`, each of whose jobs costs 0.04 USD.
fn two_on(model: &'static str, polls: u32) -> (Harness<'static, NodeCraftApp>, OneAtATime) {
    let mut each = MockModel::new(MockOutput::Image);
    each.cost = Some(nodecraft_types::Money::new(nodecraft_types::Currency::USD, 40_000));
    each.polls = polls;
    let provider = OneAtATime { mock: image(each), go: Arc::default() };
    let made = provider.clone();
    let make: Make = Box::new(move |_, _| Ok(Arc::new(made.clone())));
    let h = scene_in(MOCK_IMAGE, model, make, |project, kinds| {
        let values = [("model".into(), Value::Text(model.into())), ("prompt".into(), Value::Text("A round".into()))].into();
        let mut node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(SECOND, Default::default(), &values).unwrap();
        node.title = "Second card".into();
        node.pos = nodecraft_graph::Position { x: 600.0, y: 120.0 };
        Change::AddNode { canvas: C, node }.apply(project).unwrap();
    });
    (h, provider)
}

fn ask(h: &mut Harness<'static, NodeCraftApp>, cards: &[NodeId]) {
    h.state_mut().request_runs(cards.to_vec(), RunKind::Generate).unwrap();
    asked(h);
}

fn asked(h: &mut Harness<'static, NodeCraftApp>) {
    frames_until(h, |app| app.run_confirm.as_ref().is_some_and(|confirm| !confirm.estimating()));
    // The dialog's height settles after its text is known.
    h.run();
    h.run();
}

fn stop_field(h: &Harness<'static, NodeCraftApp>) -> egui::Rect {
    h.get_by_role_and_label(Role::TextInput, "Stop at").rect()
}

fn typed(h: &Harness<'static, NodeCraftApp>) -> String {
    h.get_by_role_and_label(Role::TextInput, "Stop at").accesskit_node().value().unwrap_or_default()
}

/// Replaces what the field holds, with the pointer and the keyboard.
fn type_amount(h: &mut Harness<'static, NodeCraftApp>, text: &str) {
    let pos = stop_field(h).center();
    h.hover_at(pos);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    h.event(egui::Event::Text(text.into()));
    h.run_steps(4);
}

fn start_button(h: &Harness<'static, NodeCraftApp>, label: &str) -> bool {
    !h.get_by_role_and_label(Role::Button, label).accesskit_node().is_disabled()
}

pub(super) fn pictured(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    super::super::tests::pictures(h);
    for (kind, theme) in [(crate::theme::ThemeKind::Light, "light"), (crate::theme::ThemeKind::Dark, "dark")] {
        h.state_mut().theme = kind;
        crate::theme::apply(&h.ctx, kind);
        h.run_steps(8);
        shoot(h, &format!("{name}-{theme}.png"));
    }
}

fn made(app: &NodeCraftApp, node: NodeId) -> usize {
    app.session.document().canvases()[&C].nodes()[&node].history.len()
}

#[test]
fn a_run_stops_at_the_amount_typed_and_goes_on_with_a_higher_one() {
    let (mut h, provider) = two_on("mock-metered", 0);
    ask(&mut h, &[N, SECOND]);
    assert_eq!(typed(&h), "", "nothing is made up for a model that never ran");
    h.get_by_label_contains("No job of mock-metered was charged here before");
    type_amount(&mut h, "0,05 or so");
    h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
    h.run();
    h.get_by_label_contains("Type an amount such as 5 or 0.25");
    assert!(!start_button(&h, "Generate now"), "what can't be read isn't guessed");
    type_amount(&mut h, "0.05");
    assert_eq!(typed(&h), "0.05");
    assert!(start_button(&h, "Generate now"));
    pictured(&mut h, "stop-at");
    click(&mut h, "Generate now");
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().filter(|view| view.state.is_final()).count() == 2));
    assert_eq!(provider.mock.billed(), 1, "a second one would have made it 0.08 USD");
    assert_eq!((made(h.state(), N), made(h.state(), SECOND)), (1, 0));
    open_queue(&mut h);
    h.get_by_label("Failed: the run reached its limit");
    h.run();
    pictured(&mut h, "stopped-at-its-limit");
    let button = h.query_all_by_role_and_label(Role::Button, CONTINUE_HIGHER).next().unwrap().rect().center();
    h.hover_at(button);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: button, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    asked(&mut h);
    assert_eq!(h.state().run_confirm.as_ref().unwrap().nodes(), [SECOND], "only what is missing");
    assert_eq!(typed(&h), "0.04", "what one usually costs");
    h.get_by_label_contains("cost up to 0.04 USD each");
    assert!(!start_button(&h, "Continue now"), "consent is asked for again");
    h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
    h.run();
    pictured(&mut h, "continue-with-a-higher-limit");
    click(&mut h, "Continue now");
    frames_until(&mut h, |app| idle(app) && made(app, SECOND) == 1);
    assert_eq!((provider.mock.billed(), made(h.state(), N)), (2, 1), "the finished card wasn't charged again");
}

/// A price that is whole asks for no amount: it is the most the run can cost already.
#[test]
fn a_known_price_asks_for_no_amount() {
    let (mut h, _) = two_on("mock-round", 0);
    ask(&mut h, &[N, SECOND]);
    assert!(h.query_by_role_and_label(Role::TextInput, "Stop at").is_none());
    assert!(h.query_by_role_and_label(Role::CheckBox, CONSENT).is_none());
    h.get_by_role_and_label(Role::Button, "Generate for 0.08 USD");
}

/// The provider takes one job at a time: the second run's waits, and says for what.
#[test]
fn a_job_that_waits_for_another_run_says_so_in_the_queue() {
    let (mut h, provider) = two_on("mock-round", 1);
    ask(&mut h, &[N]);
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|view| view.sent)));
    ask(&mut h, &[SECOND]);
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|view| view.behind_run)));
    open_queue(&mut h);
    assert!(h.query_all_by_label("Waiting for another run").count() >= 1);
    pictured(&mut h, "waiting-for-another-run");
    assert_eq!(provider.mock.requests().len(), 1);
    provider.go.store(true, Ordering::SeqCst);
    frames_until(&mut h, |app| idle(app) && made(app, SECOND) == 1);
    h.run();
    assert!(h.query_by_label("Waiting for another run").is_none());
    assert_eq!(provider.mock.billed(), 2);
}

fn press_first(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    super::super::tests::pictures(h);
    super::super::tests::cards_done(h);
    let pos = h.query_all_by_role_and_label(Role::Button, label).next().unwrap().rect().center();
    h.hover_at(pos);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
}

/// How many jobs without a price the open confirmation asks to accept.
fn unpriced(h: &Harness<'static, NodeCraftApp>) -> u64 {
    h.state().run_confirm.as_ref().unwrap().unpriced_jobs()
}

/// Generates N until `limit`, of which it makes the first two jobs.
fn stopped_after_two(h: &mut Harness<'static, NodeCraftApp>, limit: &str) {
    ask(h, &[N]);
    type_amount(h, limit);
    h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
    h.run();
    click(h, "Generate now");
    frames_until(h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
}

/// Goes on from the open confirmation with an amount that covers the rest.
fn go_on(h: &mut Harness<'static, NodeCraftApp>) {
    type_amount(h, "1");
    h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
    h.run();
    click(h, "Continue now");
}

fn limit_rows(h: &Harness<'static, NodeCraftApp>) -> usize {
    h.query_all_by_label("Failed: the run reached its limit").count()
}

/// Two of four variations were made: the card says so and goes on with the other two alone.
#[test]
fn a_card_goes_on_with_the_variations_it_lacks() {
    let (mut h, provider) = two_on("mock-metered", 0);
    h.state_mut().session.dispatch("node.variations_set", &json!({"canvas": C, "id": N, "count": 4})).unwrap();
    stopped_after_two(&mut h, "0.09");
    assert_eq!((provider.mock.billed(), made(h.state(), N)), (2, 2));
    h.run();
    h.get_by_label_contains("2 of 4 variations didn't finish.");
    pictured(&mut h, "variations-left-card");
    press_first(&mut h, CONTINUE_HIGHER);
    asked(&mut h);
    assert_eq!((h.state().run_confirm.as_ref().unwrap().nodes(), unpriced(&h)), (&[N][..], 2), "not all four again");
    pictured(&mut h, "variations-left-price");
    go_on(&mut h);
    frames_until(&mut h, |app| idle(app) && made(app, N) == 4);
    assert_eq!(provider.mock.billed(), 4, "each was paid for once");
    // The jobs that weren't sent are still listed, but nothing is missing now: going on from them would
    // buy the card again under another name.
    open_queue(&mut h);
    h.run();
    assert_eq!(limit_rows(&h), 2);
    assert_eq!(h.query_all_by_role_and_label(Role::Button, CONTINUE_HIGHER).count(), 0);
    assert_eq!(h.query_all_by_role_and_label(Role::Button, "Retry").count(), 2);
}

/// Two of a batch's five items were made: the card and the queue both offer the rest.
#[test]
fn a_batch_goes_on_with_the_items_it_lacks() {
    let (mut h, provider) = two_on("mock-metered", 0);
    let app = h.state_mut();
    let mut batch = app.session.kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(BATCH, Default::default(), &Default::default()).unwrap();
    batch.params.insert("text".into(), Value::Text("A fox\nAn owl\nA hen\nA cow\nA pig".into()));
    batch.pos = nodecraft_graph::Position { x: -230.0, y: 420.0 };
    let edge = json!({"id": EdgeId::from_bytes([99; 16]), "from": {"node": BATCH, "port": "item"}, "to": {"node": N, "port": "prompt"}, "order": 0});
    app.session.dispatch("node.add", &json!({"canvas": C, "node": batch})).unwrap();
    app.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    app.session.dispatch("node.param_set", &json!({"canvas": C, "id": N, "name": "prompt", "value": {"type": "text", "value": ""}})).unwrap();
    stopped_after_two(&mut h, "0.09");
    assert_eq!(provider.mock.billed(), 2);
    h.run();
    h.get_by_label_contains("3 of 5 items didn't finish.");
    pictured(&mut h, "items-left-card");
    press_first(&mut h, CONTINUE_HIGHER);
    asked(&mut h);
    assert_eq!(unpriced(&h), 3, "from the card");
    click(&mut h, "Cancel");
    open_queue(&mut h);
    h.run();
    assert_eq!(limit_rows(&h), 3);
    pictured(&mut h, "items-left-queue");
    // The panel is at the right of the window, beside the card.
    let buttons: Vec<_> = h.query_all_by_role_and_label(Role::Button, CONTINUE_HIGHER).map(|button| button.rect()).collect();
    assert_eq!(buttons.len(), 4, "the card's, and one for each item: {buttons:?}");
    let queued = buttons.iter().max_by(|a, b| a.left().total_cmp(&b.left())).unwrap();
    h.hover_at(queued.center());
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: queued.center(), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    asked(&mut h);
    assert_eq!(unpriced(&h), 3, "from the queue");
    go_on(&mut h);
    frames_until(&mut h, |app| idle(app) && node(app).history.iter().any(|made| made.incomplete.is_none()));
    assert_eq!(provider.mock.billed(), 5);
}
