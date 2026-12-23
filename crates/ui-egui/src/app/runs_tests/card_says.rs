//! What a card says about its run, in every state a real run leaves it in: an icon and a word in the
//! title row, and where the result goes what happened, what it cost and what can be done.
use super::*;
use nodecraft_engine::run_jobs::{JobState, JobView};

fn run(h: &mut Harness<'static, NodeCraftApp>) {
    press(h, Role::Button, "Generate");
    frames_until(h, |app| app.run_confirm.is_some());
    accept(h);
}

/// What is written on screen.
fn written(h: &Harness<'static, NodeCraftApp>) -> Vec<String> {
    super::super::overview_tests::texts(h).into_iter().map(|(text, _)| text).collect()
}

fn slow() -> MockProvider {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    image(slow)
}

fn running(mock: &MockProvider) -> Harness<'static, NodeCraftApp> {
    let mut h = scene(making(mock.clone()));
    run(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|job| job.sent && job.state != JobState::Queued)));
    h
}

/// Makes the card's job look as `edit` leaves it.
fn job(h: &mut Harness<'static, NodeCraftApp>, edit: impl Fn(&mut nodecraft_engine::run_jobs::JobView)) {
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| jobs.iter_mut().for_each(&edit));
    h.run();
}

#[test]
fn a_running_card_says_how_far_it_is_and_what_stopping_it_leaves() {
    let mock = slow();
    let mut h = running(&mock);
    job(&mut h, |job| {
        job.state = JobState::Running { attempt: 1, waiting: false, position: None, fraction: Some(0.42), message: None, reconnecting: false };
        job.timing.elapsed_ms = Some(20_000);
        job.timing.typical_ms = Some(60_000);
    });
    let texts = written(&h);
    assert!(texts.iter().any(|text| text == "42 %"), "{texts:?}");
    assert!(texts.iter().any(|text| text == "About 0:30 left"), "{texts:?}");
    // The run button stops it, and still shows what the run was admitted at.
    let stop = h.get_by_role_and_label(Role::Button, "Stop this card");
    assert_eq!(stop.accesskit_node().value().as_deref(), Some("0.04 USD est."));
    // Before the model has a usual time, only the time so far is known.
    job(&mut h, |job| {
        job.state = JobState::Running { attempt: 1, waiting: false, position: None, fraction: None, message: None, reconnecting: false };
        job.timing.typical_ms = None;
    });
    let texts = written(&h);
    assert!(texts.iter().any(|text| text == "Running") && texts.iter().any(|text| text == "0:20 so far"), "{texts:?}");
    job(&mut h, |job| job.state = JobState::Queued);
    let texts = written(&h);
    assert!(texts.iter().any(|text| text == "Waiting") && texts.iter().any(|text| text == "Starts when there is room"), "{texts:?}");

    // Where the run button can't be pressed, a square in the title row does it.
    h.state_mut().view.zoom = 0.7;
    h.run();
    let card = h.state().view.rect_to_screen(h.state().viewport.min, *h.state().painted.get(&N).unwrap());
    let square = h
        .get_all_by_role_and_label(Role::Button, "Stop this card")
        .map(|node| node.rect())
        .find(|rect| rect.center().y < card.top())
        .expect("a stop button in the title row");
    assert_eq!(h.query_all_by_role_and_label(Role::Button, "Stop this card").count(), 1, "one square, the one that works");
    assert!(h.query_by_label("0.04 USD est.").is_some(), "and the price where it was");
    assert!(square.width() >= 23.9 && square.height() >= 23.9, "{square:?}");
    h.hover_at(square.center());
    h.run();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: square.center(), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    frames_until(&mut h, idle);
    assert_eq!(mock.cancelled().len(), 1);
    h.state_mut().view.zoom = 1.0;
    h.run();
    h.get_by_label("Stopped");
    h.get_by_label("It was already sent");
    h.get_by_label("It was stopped after that, so it may still be billed.");
    // Running it again asks about the price first.
    press(&mut h, Role::Button, "Run again");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(mock.requests().len(), 1, "nothing is sent before that is accepted");
}

#[test]
fn a_running_price_is_never_said_as_less_than_it_may_be() {
    let mut h = running(&slow());
    let price = |h: &Harness<'static, NodeCraftApp>| h.get_by_role_and_label(Role::Button, "Stop this card").accesskit_node().value();
    job(&mut h, |job| job.up_to = true);
    assert_eq!(price(&h).as_deref(), Some("up to 0.04 USD"));
    job(&mut h, |job| job.estimate = None);
    assert_eq!(price(&h).as_deref(), Some("Price not known"));
    job(&mut h, |job| job.priced = false);
    assert_eq!(price(&h).as_deref(), Some("Free"));
}

#[test]
fn a_failed_card_says_what_happened_and_whether_it_cost_something() {
    // Refused before it started: nothing to pay.
    let mut refusing = MockModel::new(MockOutput::Image);
    refusing.fail = Some(MockFailure::Submit(nodecraft_providers::ErrorKind::Auth));
    let refused = image(refusing);
    let mut h = scene(making(refused.clone()));
    run(&mut h);
    let failed = |app: &NodeCraftApp| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some());
    frames_until(&mut h, failed);
    assert!(written(&h).iter().any(|text| text == "Failed"));
    // The card and the notice about the same run agree, and the card is never the more hopeful one.
    let charged = h.state().runs.as_ref().unwrap().failure(C, N).is_some_and(|reason| reason.contains("may have been charged"));
    assert_eq!(h.query_by_label_contains("Not charged.").is_some(), !charged);
    assert_eq!(h.query_by_label_contains("It may still be billed.").is_some(), charged);
    // Details lead to the queue; trying again asks about the price first.
    press(&mut h, Role::Button, "Details");
    assert!(h.state().queue_open);
    h.state_mut().queue_open = false;
    h.run();
    let before = refused.requests().len();
    press(&mut h, Role::Button, "Try again");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(refused.requests().len(), before);
}

#[test]
fn a_finished_card_says_so_for_three_seconds() {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    run(&mut h);
    let says = |h: &Harness<'static, NodeCraftApp>| written(h).iter().any(|text| text.starts_with("Done"));
    let time = |h: &Harness<'static, NodeCraftApp>| h.ctx.input(|i| i.time);
    // One frame at a time: letting it settle would also pass the time its picture takes to decode.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !says(&h) {
        assert!(Instant::now() < deadline, "it never says so; notice: {:?}", h.state().notice);
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    let finished = time(&h);
    while time(&h) < finished + 2.0 {
        h.step();
    }
    assert!(says(&h), "long enough to be read");
    while time(&h) < finished + 3.5 {
        h.step();
    }
    assert!(!says(&h), "then it is a card like any other");
    assert!(h.query_by_label("It was already sent").is_none());
}

#[test]
fn a_paid_result_that_waits_is_kept_from_its_card_without_paying_again() {
    // The card is gone from what the run was for: its result waits for a decision.
    let mock = image(MockModel { cut_short: Some("the picture stops half way"), ..MockModel::new(MockOutput::Image) });
    let mut h = scene(making(mock.clone()));
    run(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.held().len() == 1));
    h.run();
    assert!(written(&h).iter().any(|text| text == "Needs you"));
    h.get_by_label("A paid result isn't on its card");
    h.get_by_label("The picture stops half way. Keeping it sends and charges nothing.");
    // A free one isn't said to be paid for, as in the queue.
    job(&mut h, |job| job.priced = false);
    h.get_by_label("A result isn't on its card");
    assert!(h.query_by_label("A paid result isn't on its card").is_none());
    job(&mut h, |job| job.priced = true);
    h.get_by_label("A paid result isn't on its card");
    let sent = mock.requests().len();
    press(&mut h, Role::Button, "Keep result");
    frames_until(&mut h, |app| !node(app).history.is_empty());
    assert_eq!(mock.requests().len(), sent, "nothing is sent or charged");
    assert!(h.query_by_label("A paid result isn't on its card").is_none());
}

fn ended(h: &mut Harness<'static, NodeCraftApp>) {
    frames_until(h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    h.run();
}

/// A card's last job says nothing about those sent before it.
#[test]
fn a_failed_card_is_judged_by_all_the_jobs_of_its_run() {
    let mut taken = MockModel::new(MockOutput::Image);
    (taken.polls, taken.fail) = (1, Some(MockFailure::Job(nodecraft_providers::ErrorKind::JobFailed)));
    let mut h = scene(making(image(taken)));
    run(&mut h);
    ended(&mut h);
    let first = h.state().runs.as_ref().unwrap().jobs().first().unwrap().clone();
    assert!(first.sent && first.priced && first.may_have_been_charged());
    h.get_by_label_contains("It may still be billed.");
    // Another of its variations was let go before it was sent.
    let unsent = |mut job: JobView, run: u64| {
        (job.state, job.sent) = (JobState::Cancelled, false);
        job.key.job.0 += 1;
        job.key.run += run;
        job
    };
    let jobs = |h: &mut Harness<'static, NodeCraftApp>, jobs: Vec<_>| {
        h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|listed| *listed = jobs);
        h.run();
    };
    jobs(&mut h, vec![first.clone(), unsent(first.clone(), 0)]);
    h.get_by_label_contains("It may still be billed.");
    assert!(h.query_by_label_contains("Not charged.").is_none());
    // A later run that sent nothing doesn't settle what the one before it left open.
    jobs(&mut h, vec![first.clone(), unsent(first.clone(), 1)]);
    h.get_by_label_contains("It may still be billed.");
    assert!(h.query_by_label_contains("Not charged.").is_none());
    // Nor does a free one in between that wasn't answered either.
    let mut free = first.clone();
    (free.priced, free.key.run) = (false, first.key.run + 1);
    let three = [first.clone(), free, unsent(first.clone(), 2)];
    jobs(&mut h, three.to_vec());
    h.get_by_label_contains("It may still be billed.");
    assert!(h.query_by_label_contains("Not charged.").is_none());
    // The host counts a card that starts again afresh; the request is still listed.
    assert_eq!(super::super::card_states::bill(|| three.iter().rev(), false, false), Some("It may still be billed."));
    // Nor does clearing the list.
    jobs(&mut h, Vec::new());
    h.get_by_label_contains("It may still be billed.");
}

/// A card stopped before its request went out says so, and not that it was sent, whatever an earlier
/// request of it may have cost.
#[test]
fn a_card_stopped_before_it_was_sent_only_says_an_earlier_request_may_be_billed() {
    let mut h = running(&slow());
    let earlier = h.state().runs.as_ref().unwrap().jobs()[0].clone();
    h.state_mut().runs.as_mut().unwrap().cancel(earlier.key).unwrap();
    frames_until(&mut h, idle);
    h.run();
    h.get_by_label("It was already sent");
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| {
        let mut later = jobs[0].clone();
        (later.sent, later.key.run) = (false, later.key.run + 1);
        jobs.push(later);
    });
    h.run();
    assert!(h.query_by_label("It was already sent").is_none());
    h.get_by_label("It was stopped before it was sent. An earlier request may still be billed.");
    // Nor does one that was stopped while it waited for another card, so it made no job at all.
    h.state_mut().runs.as_mut().unwrap().test_never_started(C, N);
    h.run();
    h.get_by_label("It never started");
    h.get_by_label("It was stopped, or a card it waits for was. An earlier request may still be billed.");
    // Nor does clearing the list.
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(Vec::clear);
    h.run();
    h.get_by_label("It was stopped, or a card it waits for was. An earlier request may still be billed.");
}

/// Letting go of a paid result doesn't take back what was paid for it.
#[test]
fn a_card_whose_paid_result_was_let_go_never_says_it_was_not_charged() {
    let mock = image(MockModel { cut_short: Some("the picture stops half way"), ..MockModel::new(MockOutput::Image) });
    let mut h = scene(making(mock));
    run(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.held().len() == 1));
    let id = h.state().runs.as_ref().unwrap().held()[0].id;
    h.state_mut().session.dispatch("run.held_discard", &json!({"id": id})).unwrap();
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.held().is_empty()));
    ended(&mut h);
    assert!(h.query_by_label_contains("Not charged.").is_none());
    h.get_by_label_contains("It may still be billed.");
    // One that finished, and whose result then couldn't be saved, leaves no doubt.
    let mut done = h.state().runs.as_ref().unwrap().jobs().first().unwrap().clone();
    done.state = JobState::Done;
    let bill = |done: &JobView, unsent| super::super::card_states::bill(|| std::iter::once(done), false, unsent);
    assert_eq!(bill(&done, false), Some("A request that finished was billed."));
    assert_eq!(bill(&done, true), None, "that was the run before");
    done.priced = false;
    assert_eq!(bill(&done, false), None, "what is free has no bill");
}

/// What the stop button says is the price of the run, not of what is left of it.
#[test]
fn a_running_price_does_not_fall_as_variations_come_in() {
    let mut h = running(&slow());
    let mut done = h.state().runs.as_ref().unwrap().jobs().first().unwrap().clone();
    done.state = JobState::Done;
    done.key.job.0 += 1;
    let mut before = done.clone();
    before.key.run += 1;
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| jobs.splice(0..0, [before, done]).for_each(drop));
    h.run();
    assert_eq!(h.get_by_role_and_label(Role::Button, "Stop this card").accesskit_node().value().as_deref(), Some("0.08 USD est."), "of this run");
}

/// A run can fail for a card before it makes any request for it: what the card made and paid for
/// before says nothing about that run.
#[test]
fn a_card_that_sent_nothing_is_not_judged_by_the_run_before() {
    const WRITER: NodeId = NodeId::from_bytes([97; 16]);
    const READER: NodeId = NodeId::from_bytes([98; 16]);
    let catalog = format!(
        "{MOCK_IMAGE}{}",
        r#"
[[model]]
id = "mock-reader"
provider = "mock"
provider_model = "mock-text"
label = "Mock reader"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.04 USD" }
[[model.modes]]
id = "text-to-text"
output = "text"
reads = { context_tokens = 100 }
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
"#
    );
    let mock = MockProvider::standard();
    let mut h = scene_in(&catalog, "mock-square", making(mock.clone()), |project, kinds| {
        for (id, model, x) in [(WRITER, "mock-writer", 80.0), (READER, "mock-reader", 620.0)] {
            let values = [("model".into(), Value::Text(model.into())), ("prompt".into(), Value::Text("A short line".into()))].into();
            let mut text = kinds.get(nodecraft_nodes::generation::TEXT_KIND).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
            text.pos = nodecraft_graph::Position { x, y: 120.0 };
            Change::AddNode { canvas: C, node: text }.apply(project).unwrap();
        }
        let edge = nodecraft_graph::Edge {
            id: EdgeId::from_bytes([99; 16]),
            from: nodecraft_graph::Endpoint { node: WRITER, port: "out".into() },
            to: nodecraft_graph::Endpoint { node: READER, port: "prompt".into() },
            order: 0,
        };
        Change::Connect { canvas: C, edge }.apply(project).unwrap();
    });
    let both = |h: &mut Harness<'static, NodeCraftApp>| {
        h.state_mut().request_runs(vec![WRITER, READER], super::super::generate::RunKind::Generate).unwrap();
        frames_until(h, |app| app.run_confirm.is_some());
        // The second card's price is certain only once it has the first one's text.
        h.get_by_role_and_label(Role::CheckBox, "Accept the unknown part of the price").click();
        h.run();
        accept(h);
    };
    both(&mut h);
    let written_by = |app: &NodeCraftApp| app.session.document().canvases()[&C].nodes()[&READER].history.len();
    frames_until(&mut h, |app| idle(app) && written_by(app) == 1);
    // The next text is longer than the second model reads.
    let long = json!({"canvas": C, "id": WRITER, "name": "prompt", "value": {"type": "text", "value": "long ".repeat(200)}});
    h.state_mut().session.dispatch("node.param_set", &long).unwrap();
    both(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, READER).is_some()));
    let listed: Vec<JobView> = h.state().runs.as_ref().unwrap().jobs().iter().filter(|job| job.node == READER).cloned().collect();
    assert!(matches!(listed.as_slice(), [job] if job.priced && job.state == JobState::Done), "only the run before asked it: {listed:?}");
    assert_eq!(mock.requests().len(), 3, "two from the first card, one from the second");
    h.get_by_label("Try again");
    assert!(h.query_by_label_contains("was billed").is_none(), "{:?}", written(&h));
    assert!(h.query_by_label_contains("may still be billed").is_none(), "{:?}", written(&h));
    // Had the run before failed too, its details would not be this one's.
    job(&mut h, |job| {
        if job.node == READER {
            job.state = JobState::Failed { reason: "rate limited: ask again later".into(), cause: None };
        }
    });
    h.get_by_label("Try again");
    assert!(h.state().runs.as_ref().unwrap().failed_job(C, READER).is_none());
    assert!(h.query_by_role_and_label(Role::Button, "Details").is_none());
}
