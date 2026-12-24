//! "Stop at" in the run dialog, going on after a run stopped there, and jobs that wait for another
//! run's (#1239).
use super::super::generate::{CONTINUE_HIGHER, RunKind};
use super::*;
use nodecraft_providers::{BoxFuture, JobHandle, JobProgress, Provider, ProviderError, ProviderJob, Submission};

pub(super) const SECOND: NodeId = NodeId::from_bytes([97; 16]);
const BATCH: NodeId = NodeId::from_bytes([98; 16]);
pub(super) const CONSENT: &str = "Accept the unknown part of the price";

/// The mock, one job at a time, its images ones that can be shown.
#[derive(Clone)]
pub(super) struct OneAtATime {
    pub(super) mock: MockProvider,
    pub(super) go: Arc<std::sync::atomic::AtomicBool>,
    /// Refuses every job, unbilled.
    refuse: Arc<std::sync::atomic::AtomicBool>,
}
impl Provider for OneAtATime {
    fn id(&self) -> &str {
        "mock"
    }
    fn max_jobs_at_once(&self) -> Option<usize> {
        Some(1)
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        if self.refuse.load(Ordering::SeqCst) {
            return Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::UnsupportedInput, "it has no picture of that")) });
        }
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
pub(super) fn two_on(model: &'static str, polls: u32) -> (Harness<'static, NodeCraftApp>, OneAtATime) {
    let mut each = MockModel::new(MockOutput::Image);
    each.cost = Some(nodecraft_types::Money::new(nodecraft_types::Currency::USD, 40_000));
    each.polls = polls;
    let provider = OneAtATime { mock: image(each), go: Arc::default(), refuse: Arc::default() };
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

pub(super) fn ask(h: &mut Harness<'static, NodeCraftApp>, cards: &[NodeId]) {
    h.state_mut().request_runs(cards.to_vec(), RunKind::Generate).unwrap();
    asked(h);
}

pub(super) fn asked(h: &mut Harness<'static, NodeCraftApp>) {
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
pub(super) fn type_amount(h: &mut Harness<'static, NodeCraftApp>, text: &str) {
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
    h.get_by_label_contains("No job of Mock metered image was charged here before");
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
    let unfinished = h.state().notice.clone().unwrap();
    assert!(unfinished.contains("“Second card” isn't finished"), "{unfinished}");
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
    // An error of another kind stays, whatever runs.
    let other = "“Second card” failed: it may have been charged";
    let app = h.state_mut();
    app.notice = app.notices.failure(NoticeKind::Error, other, [((C, SECOND), super::super::notices::Work::Run)], None);
    assert!(app.notices.kind_of(&unfinished).is_some(), "asking runs nothing");
    click(&mut h, "Continue now");
    assert!(h.state().run_confirm.is_none() && h.state().notices.kind_of(&unfinished).is_none(), "it goes on");
    assert!(h.state().notices.kind_of(other).is_some());
    frames_until(&mut h, |app| idle(app) && made(app, SECOND) == 1);
    assert_eq!((provider.mock.billed(), made(h.state(), N)), (2, 1), "the finished card wasn't charged again");
}

/// What a run left of several cards is told until all of them go on.
#[test]
fn several_cards_that_stopped_at_the_limit_are_told_until_they_all_go_on() {
    const THIRD: NodeId = NodeId::from_bytes([96; 16]);
    let (mut h, provider) = two_on("mock-metered", 0);
    let session = &mut h.state_mut().session;
    let mut card = session.document().canvases()[&C].nodes()[&SECOND].clone();
    (card.id, card.title, card.pos.y) = (THIRD, "Third card".into(), 700.0);
    session.dispatch("node.add", &json!({"canvas": C, "node": card})).unwrap();
    ask(&mut h, &[N, SECOND, THIRD]);
    type_amount(&mut h, "0.05");
    h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
    h.run();
    click(&mut h, "Generate now");
    let left = |app: &NodeCraftApp| [SECOND, THIRD].iter().all(|card| app.runs.as_ref().unwrap().failure(C, *card).is_some());
    frames_until(&mut h, |app| idle(app) && left(app));
    assert_eq!(provider.mock.billed(), 1);
    let said = h.state().notice.clone().unwrap();
    assert!(said.contains("isn't finished") && said.ends_with("(and 1 more)"), "{said}");
    // It names one of them. Going on with that one leaves the other, which it only counts.
    let (named, counted) = if said.contains("Third card") { (THIRD, SECOND) } else { (SECOND, THIRD) };
    for (card, stays) in [(named, true), (counted, false)] {
        h.state_mut().request_runs(vec![card], RunKind::Further).unwrap();
        asked(&mut h);
        h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
        h.run();
        click(&mut h, "Continue now");
        assert_eq!(h.state().notices.kind_of(&said).is_some(), stays);
        frames_until(&mut h, |app| idle(app) && made(app, card) == 1);
    }
    assert_eq!(provider.mock.billed(), 3);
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
    // With something to redo no card works by itself, and none counts as done.
    if !h.state().session.can_redo() {
        super::super::tests::cards_done(h);
    }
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
    // The panel is at the right of the window, beside the card. One run makes all three, so they
    // offer it once, below the last.
    let buttons: Vec<_> = h.query_all_by_role_and_label(Role::Button, CONTINUE_HIGHER).map(|button| button.rect()).collect();
    assert_eq!(buttons.len(), 2, "the card's, and one for its three items: {buttons:?}");
    let queued = buttons.iter().max_by(|a, b| a.left().total_cmp(&b.left())).unwrap();
    assert!(h.query_all_by_label("Failed: the run reached its limit").all(|row| row.rect().bottom() <= queued.top()), "{queued:?}");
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

/// N asking for four variations, stopped at `limit`.
fn four_until(polls: u32, limit: &str) -> (Harness<'static, NodeCraftApp>, OneAtATime) {
    let (mut h, provider) = two_on("mock-metered", polls);
    provider.go.store(true, Ordering::SeqCst);
    h.state_mut().session.dispatch("node.variations_set", &json!({"canvas": C, "id": N, "count": 4})).unwrap();
    stopped_after_two(&mut h, limit);
    h.run();
    (h, provider)
}

/// Presses `button` on the card, and types `amount` for the run it asks about, which quotes `jobs`.
fn again(h: &mut Harness<'static, NodeCraftApp>, button: &str, jobs: u64, amount: &str) {
    press_first(h, button);
    asked(h);
    assert_eq!(unpriced(h), jobs);
    type_amount(h, amount);
    h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
    h.run();
    click(h, "Continue now");
}

/// The run that went on couldn't afford a single job: the card says as much is missing as before, and
/// going on once more makes that and nothing else.
#[test]
fn going_on_twice_never_buys_a_finished_variation_again() {
    for (limit, finished) in [("0.09", 2), ("0.13", 3)] {
        let (mut h, provider) = four_until(0, limit);
        let missing = 4 - finished;
        assert_eq!((provider.mock.billed(), made(h.state(), N)), (finished, finished));
        for _ in 0..2 {
            again(&mut h, CONTINUE_HIGHER, missing as u64, "0.03");
            frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
            h.run();
            assert_eq!(provider.mock.billed(), finished);
            h.get_by_label_contains(&format!("{missing} of 4 variations didn't finish."));
        }
        press_first(&mut h, CONTINUE_HIGHER);
        asked(&mut h);
        h.get_by_label_contains(if missing == 1 { "Makes the 1 variation that is missing." } else { "Makes the 2 variations that are missing." });
        if missing == 1 {
            pictured(&mut h, "one-variation-left-price");
        }
        assert_eq!(unpriced(&h), missing as u64);
        go_on(&mut h);
        frames_until(&mut h, |app| idle(app) && made(app, N) == 4);
        assert_eq!(provider.mock.billed(), 4, "four in all");
    }
}

/// It was stopped by hand: Run again goes on with what is missing too.
#[test]
fn a_stopped_card_runs_again_for_what_is_missing() {
    let (mut h, provider) = four_until(1, "0.09");
    provider.go.store(false, Ordering::SeqCst);
    again(&mut h, CONTINUE_HIGHER, 2, "1");
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|view| view.sent && !view.state.is_final())));
    h.state_mut().session.dispatch("run.cancel_all", &json!({"accept_loss": true, "canvas": C, "node": N})).unwrap();
    // The provider hears of it once it is asked how the job goes.
    provider.go.store(true, Ordering::SeqCst);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.stopped(C, N).is_some()));
    h.run();
    let before = made(h.state(), N);
    again(&mut h, "Run again", 4 - before as u64, "1");
    frames_until(&mut h, |app| idle(app) && made(app, N) == 4);
}

/// The card changed since: what it holds and asks for now decides, and where nothing is missing going on
/// isn't offered under that name.
#[test]
fn an_undo_or_another_count_changes_what_is_missing() {
    let (mut h, provider) = four_until(0, "0.09");
    let quoted = |h: &mut Harness<'static, NodeCraftApp>, button: &str, says: &str| {
        h.run();
        press_first(h, button);
        asked(h);
        h.get_by_label_contains(says);
        let jobs = unpriced(h);
        click(h, "Cancel");
        jobs
    };
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(quoted(&mut h, CONTINUE_HIGHER, "Makes the 3 variations that are missing."), 3);
    h.state_mut().session.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(quoted(&mut h, CONTINUE_HIGHER, "Makes the 2 variations that are missing."), 2);
    let count = |h: &mut Harness<'static, NodeCraftApp>, count: usize| {
        h.state_mut().session.dispatch("node.variations_set", &json!({"canvas": C, "id": N, "count": count})).unwrap();
        frames_until(h, |_| true);
        h.run();
    };
    count(&mut h, 6);
    assert_eq!(quoted(&mut h, CONTINUE_HIGHER, "Makes the 4 variations that are missing."), 4);
    count(&mut h, 2);
    assert!(h.query_by_role_and_label(Role::Button, CONTINUE_HIGHER).is_none());
    pictured(&mut h, "nothing-left-card");
    assert_eq!(quoted(&mut h, "Try again", "No variation is missing: this makes 2 more."), 2);
    assert_eq!(provider.mock.billed(), 2, "nothing ran");

    // Generate is asked for all of them, and says what the card has.
    count(&mut h, 4);
    ask(&mut h, &[N]);
    assert_eq!(unpriced(&h), 4);
    h.get_by_label_contains("The card has 2 results made this way already. This makes 4 more.");
}

/// The provider refused what was missing: Try again on the card and Retry in the queue ask for that much.
#[test]
fn a_refused_card_tries_again_for_what_is_missing() {
    let (mut h, provider) = four_until(0, "0.13");
    provider.refuse.store(true, Ordering::SeqCst);
    again(&mut h, CONTINUE_HIGHER, 1, "1");
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some_and(|why| why.contains("no picture"))));
    h.run();
    assert!(h.query_by_role_and_label(Role::Button, CONTINUE_HIGHER).is_none(), "a higher limit wouldn't help");
    press_first(&mut h, "Try again");
    asked(&mut h);
    h.get_by_label_contains("Makes the 1 variation that is missing.");
    assert_eq!(unpriced(&h), 1);
    click(&mut h, "Cancel");
    provider.refuse.store(false, Ordering::SeqCst);
    open_queue(&mut h);
    h.run();
    again(&mut h, "Retry", 1, "1");
    frames_until(&mut h, |app| idle(app) && made(app, N) == 4);
    assert_eq!(provider.mock.billed(), 4, "four in all");
}

/// The cards of a technique only run together: what is offered is the whole of it again, under that name.
#[test]
fn a_technique_goes_on_with_what_was_paid_for() {
    const VERSION: CanvasId = CanvasId::from_bytes([100; 16]);
    const PLACED: NodeId = NodeId::from_bytes([101; 16]);
    let (mut h, provider) = two_on("mock-metered", 0);
    let app = h.state_mut();
    let publish = json!({"canvas": C, "published": VERSION, "seed": NodeId::from_bytes([102; 16]), "technique": nodecraft_types::TechniqueId::from_bytes([103; 16]),
        "name": "Rounds", "inputs": [], "outputs": [{"node": N, "name": "Picture"}, {"node": SECOND, "name": "Other"}]});
    app.session.dispatch("technique.publish", &publish).unwrap();
    app.session.dispatch("technique.place", &json!({"canvas": C, "version": VERSION, "id": PLACED, "pos": {"x": 150.0, "y": 345.0}})).unwrap();
    ask(&mut h, &[PLACED]);
    let all = unpriced(&h);
    assert_eq!(all, 2);
    type_amount(&mut h, "0.05");
    h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
    h.run();
    click(&mut h, "Generate now");
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, PLACED).is_some()));
    h.run();
    assert_eq!(provider.mock.billed(), 1);
    open_queue(&mut h);
    h.run();
    // It runs as a whole: nobody is told that it makes only what is missing.
    assert_eq!(h.query_all_by_role_and_label(Role::Button, CONTINUE_HIGHER).count(), 2, "on its card and in the queue");
    assert!(h.query_by_role_and_label(Role::Button, "Retry").is_none());
    pictured(&mut h, "technique-at-its-limit");
    press_first(&mut h, CONTINUE_HIGHER);
    asked(&mut h);
    assert!(h.query_by_label_contains("missing").is_none());
    assert_eq!(unpriced(&h), all, "all of it");
    assert!(h.query_by_label_contains("A paid result waits in the queue panel").is_some(), "the finished one isn't bought again without a word");
    h.get_by_label_contains("This run uses it unless something before it changed; then it may be charged again.");
    pictured(&mut h, "technique-again-price");
    click(&mut h, "Cancel");
    h.run();
    h.get_by_label("Paid for, not on its card yet");
    let about = |app: &NodeCraftApp| {
        let facts = super::super::card_states::Facts {
            runs: app.runs.as_ref(),
            states: &app.card_states,
            stale: None,
            masks: None,
            session: &app.session,
            live: &app.live,
            videos: &app.videos,
        };
        facts.of(C, PLACED, app.theme.tokens()).message.map(|message| message.about).unwrap_or_default()
    };
    let kept = super::super::card_states::KEPT_PAID;
    assert!(about(h.state()).contains("Run it again with a higher limit.") && about(h.state()).ends_with(kept), "{}", about(h.state()));

    // Its card says so after a restart too, when how the run ended isn't known any more.
    h.state_mut().runs.as_mut().unwrap().test_forget_ends();
    h.state_mut().queue_open = false;
    h.run_steps(4);
    h.get_by_label("An earlier run didn't finish");
    pictured(&mut h, "technique-kept-after-restart");
    press_first(&mut h, "Run again");
    asked(&mut h);
    type_amount(&mut h, "1");
    h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
    h.run();
    click(&mut h, "Generate now");
    frames_until(&mut h, |app| idle(app) && made(app, PLACED) == 1);
    assert_eq!(provider.mock.billed(), 2, "one for each picture");
    assert!(h.state().runs.as_ref().unwrap().held().is_empty());
    open_queue(&mut h);
    h.run();
    h.get_by_label("Paid before");
    h.get_by_label("Done with a held result");
    pictured(&mut h, "technique-used-what-was-paid");
}

/// A run that goes on makes everything its card lacks: rows of other cards and other failures between
/// them stay where they are, and each card offers it once.
#[test]
fn each_card_offers_to_go_on_once() {
    let view = |card: u8, run: u64, job: u64| {
        let mut view = nodecraft_engine::run_jobs::JobView::fixture(C, NodeId::from_bytes([card; 16]), nodecraft_engine::run_jobs::JobState::Queued);
        (view.key.run, view.key.job) = (run, nodecraft_exec::scheduler::JobId(job));
        view
    };
    let rows = [view(1, 2, 5), view(2, 2, 4), view(1, 2, 3), view(1, 1, 9), view(1, 2, 2), view(2, 2, 1)];
    let placed = super::super::queue_panel::once_per_card(rows.iter().collect(), |view| view.key.run == 2);
    let read: Vec<_> = placed.iter().map(|(view, offers)| (view.key.job.0, *offers)).collect();
    assert_eq!(read, [(5, false), (3, false), (2, true), (4, false), (1, true), (9, true)]);
}
