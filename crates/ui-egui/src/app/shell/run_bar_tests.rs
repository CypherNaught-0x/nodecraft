//! The run bar: what runs, what waits for a decision and what a run would cost are in it at every
//! size, its price is the confirmation's, and working it out asks no provider for anything.
use super::*;
use crate::app::shell::run_bar::Fold;
use egui::accesskit::Role;

const RUN: &str = "Run changed (Ctrl+Enter)";
const SECOND: NodeId = NodeId::from_bytes([94; 16]);

/// Long enough after the last edit for the price to be worked out.
fn settle(h: &mut Harness<'static, NodeCraftApp>) {
    h.run_steps(20);
    h.run();
    assert!(h.state().prices.settled());
}

fn two_cards(project: &mut Project, kinds: &nodecraft_nodes::Registry) {
    let values = [("model".into(), Value::Text("mock-round".into())), ("prompt".into(), Value::Text("A round".into()))].into();
    let mut node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(SECOND, Default::default(), &values).unwrap();
    node.pos = nodecraft_graph::Position { x: 600.0, y: 120.0 };
    Change::AddNode { canvas: C, node }.apply(project).unwrap();
}

fn price(h: &Harness<'static, NodeCraftApp>) -> Option<String> {
    h.get_by_role_and_label(Role::Button, RUN).accesskit_node().value()
}

#[test]
fn the_price_is_the_confirmations_and_pressing_only_asks() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene_with(making(mock.clone()), two_cards);
    settle(&mut h);
    assert_eq!(price(&h).as_deref(), Some("0.08 USD est."), "both cards, before any provider is set up");
    press(&mut h, Role::Button, RUN);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.run();
    h.get_by_role_and_label(Role::Button, "Run changed for 0.08 USD");
    assert!(mock.requests().is_empty(), "nothing starts before it is confirmed");
    press(&mut h, Role::Button, "Run changed for 0.08 USD");
    frames_until(&mut h, |app| idle(app) && app.session.document().canvases()[&C].nodes().values().all(|node| !node.history.is_empty()));
    settle(&mut h);
    // Everything is up to date: the button says so rather than asking about nothing.
    let run = h.get_by_role_and_label(Role::Button, RUN);
    assert!(run.accesskit_node().is_disabled() && run.accesskit_node().value().is_none());
    assert_eq!(mock.requests().len(), 2);
}

#[test]
fn a_price_only_the_provider_knows_is_not_asked_for() {
    let (mut h, mock) = metered();
    settle(&mut h);
    assert_eq!(price(&h).as_deref(), Some("Price not known"));
    assert!(mock.quoted().is_empty() && mock.requests().is_empty(), "a price to look at asks no provider");
}

#[test]
fn the_price_is_worked_out_once_for_each_change_and_never_at_rest() {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    settle(&mut h);
    let quotes = h.state().prices.wholes;
    h.run_steps(40);
    assert_eq!(h.state().prices.wholes, quotes, "nothing changed");
    for n in 0..5 {
        let set = json!({"canvas": C, "id": N, "name": "prompt", "value": {"type": "text", "value": format!("A red square {n}")}});
        h.state_mut().session.dispatch("node.param_set", &set).unwrap();
        h.step();
    }
    settle(&mut h);
    assert_eq!(h.state().prices.wholes, quotes + 1, "one for all of a burst");
    assert!(h.run() <= 2, "a settled window asks for no more frames");
}

/// A press takes the focus from a prompt being written: its words belong to the run.
#[test]
fn a_prompt_being_written_is_part_of_the_run() {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    settle(&mut h);
    h.get_by_role_and_label(Role::TextInput, "Prompt").click();
    h.run();
    h.event(egui::Event::Text(" at dusk".into()));
    h.run();
    click(&mut h, RUN);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert!(!h.state().run_confirm.as_ref().unwrap().drafts(), "nothing is left out");
    let Some(Value::Text(prompt)) = node(h.state()).params.get("prompt") else { panic!() };
    assert!(prompt.contains(" at dusk"), "{prompt}");
}

/// What is being written isn't in the document yet, so nothing is out of date: the button counts it.
#[test]
fn a_prompt_being_written_on_a_finished_card_can_be_run() {
    let mut h = generated(MockModel::new(MockOutput::Image));
    settle(&mut h);
    let off = |h: &Harness<'static, NodeCraftApp>| h.get_by_role_and_label(Role::Button, RUN).accesskit_node().is_disabled();
    assert!(off(&h), "everything is up to date");
    h.get_by_role_and_label(Role::TextInput, "Prompt").click();
    h.run();
    h.event(egui::Event::Text(" at dusk".into()));
    h.run();
    assert!(!off(&h));
    click(&mut h, RUN);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert!(!h.state().run_confirm.as_ref().unwrap().drafts(), "nothing is left out");
}

/// The button never offers to run nothing, not even before the first price: from the first frame on it is
/// known what there is to run. In the browser the next frame can be long in coming.
#[test]
fn an_empty_canvas_offers_no_run_from_the_first_frame_on() {
    use crate::app::shell::changed_price::Changed;
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sees = seen.clone();
    let h = Harness::builder().with_size(Vec2::new(1000.0, 700.0)).build_ui_state(
        move |ui, app: &mut NodeCraftApp| {
            app.show(ui);
            sees.borrow_mut().push(app.prices.changed().clone());
        },
        crate::app::sheet_tests::empty_app(),
    );
    assert!(h.get_by_role_and_label(Role::Button, RUN).accesskit_node().is_disabled());
    let seen = seen.borrow();
    assert!(!seen.is_empty() && seen.iter().all(|said| *said == Changed::Nothing), "{seen:?}");
}

#[test]
fn a_running_job_and_the_price_show_at_every_size() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = scene_with(making(image(slow)), two_cards);
    press(&mut h, Role::Button, RUN);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    press(&mut h, Role::Button, "Run changed for 0.08 USD");
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().filter(|job| job.sent).count() == 2));
    for window in [Vec2::new(1440.0, 900.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0)] {
        for scale in [0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0] {
            let what = format!("{window:?} at {scale}");
            h.set_size(window / scale);
            h.run_steps(24);
            let frame = h.state().shell_frame();
            for name in ["Queue (2)", RUN] {
                let rect = h.get_by_role_and_label(Role::Button, name).rect();
                assert!(frame.actions.expand(0.6).contains_rect(rect), "{what}: {name} {rect:?} leaves {:?}", frame.actions);
            }
            assert!(frame.fold < Fold::Least, "{what}: the price stays");
            assert_eq!(h.get_by_role_and_label(Role::Button, "Queue (2)").accesskit_node().value().as_deref(), Some("2 running"), "{what}");
        }
    }
}

/// A paid result without a card, and a charge nobody has settled, wait in sight.
#[test]
fn what_needs_a_decision_shows_in_the_bar() {
    let mut h = scene(making(image(MockModel { cut_short: Some("the mock stopped before the end"), ..MockModel::new(MockOutput::Image) })));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.held().len() == 1));
    let said = |h: &Harness<'static, NodeCraftApp>, name: &str| h.get_by_role_and_label(Role::Button, name).accesskit_node().value();
    assert_eq!(said(&h, "Queue (1 held)").as_deref(), Some("1 needs you"));

    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = scene(making(image(slow)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|job| job.sent)));
    h.state_mut().session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap();
    frames_until(&mut h, idle);
    assert_eq!(said(&h, "Queue").as_deref(), Some("1 needs you"), "it was sent, so it may be billed");
}

/// The faces take the room they were given: what stands right of them ends where the bar does.
#[test]
fn the_bar_ends_with_its_last_button_however_many_are_here() {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    h.set_size(Vec2::new(1440.0, 900.0));
    for names in [&["Mara"][..], &["Mara", "Jon", "Ida"], &["Mara", "Jon", "Ida", "Noor", "Per", "Sol", "Wim"]] {
        h.state_mut().sharing = Some(crate::app::sharing::tests::crowd(names));
        h.run_steps(8);
        let frame = h.state().shell_frame();
        assert_eq!(frame.fold, Fold::Full);
        let run = h.get_by_role_and_label(Role::Button, RUN).rect();
        let [above, right] = [run.top() - frame.actions.top(), frame.actions.right() - run.right()];
        assert!((above - right).abs() <= 1.0, "{} here: {above} above, {right} right of it", names.len());
    }
}

/// What the Queue button says needs a decision.
fn yours(h: &Harness<'static, NodeCraftApp>) -> Option<String> {
    let button = h.query_all_by_label_contains("Queue").find(|node| node.accesskit_node().role() == Role::Button).unwrap();
    button.accesskit_node().value()
}

/// One card that was run with `model`, and is done with it.
fn generated(model: MockModel) -> Harness<'static, NodeCraftApp> {
    let mut h = scene(making(image(model)));
    generate(&mut h);
    frames_until(&mut h, idle);
    h
}

fn generate(h: &mut Harness<'static, NodeCraftApp>) {
    press(h, Role::Button, "Generate");
    frames_until(h, |app| app.run_confirm.is_some());
    accept(h);
}

/// Sends the card's job and stops it.
fn stopped(mut h: Harness<'static, NodeCraftApp>) -> Harness<'static, NodeCraftApp> {
    generate(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|job| job.sent)));
    h.state_mut().session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap();
    frames_until(&mut h, idle);
    h.run_steps(4);
    h
}

fn slow() -> MockModel {
    MockModel { polls: u32::MAX, ..MockModel::new(MockOutput::Image) }
}

/// Nothing was billed, so there is nothing to decide: a provider that refused the job, and free work.
#[test]
fn what_cost_nothing_needs_nobody() {
    let h = generated(MockModel { fail: Some(MockFailure::Refused(nodecraft_providers::ErrorKind::Auth)), ..MockModel::new(MockOutput::Image) });
    assert_eq!(h.state().runs.as_ref().unwrap().jobs().len(), 1);
    assert_eq!(yours(&h), None, "it was refused");

    // Its kind alone wouldn't say so; the spending log let the reservation go.
    let mut h = generated(MockModel { fail: Some(MockFailure::Refused(nodecraft_providers::ErrorKind::NotFound)), ..MockModel::new(MockOutput::Image) });
    assert_eq!(yours(&h), None, "its provider proved that it took nothing");
    assert_eq!(said_of_cost(&mut h), [None; 2]);
    h.get_by_label("Not charged");
    assert!(h.query_by_label("Unresolved").is_none(), "there is nothing to settle");

    let free = MOCK_IMAGE.replace(r#"pricing = { type = "per_call", price = "0.04 USD" }"#, r#"pricing = { type = "free" }"#);
    let mut h = scene_in(&free, "mock-square", making(image(slow())), |_, _| {});
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    press(&mut h, Role::Button, "Generate now");
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|job| job.sent)));
    h.state_mut().session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap();
    frames_until(&mut h, idle);
    h.run_steps(4);
    assert_eq!(yours(&h), None, "it was free");
    h.state_mut().queue_open = true;
    h.run_steps(8);
    assert!(h.query_by_label("Needs you").is_none() && h.query_by_label("Finished").is_some());
}

/// The charge outlives the job's row, and goes once a person has said what became of it.
#[test]
fn a_charge_waits_in_sight_until_it_is_settled() {
    let mut h = stopped(scene(making(image(slow()))));
    assert_eq!(yours(&h).as_deref(), Some("1 needs you"));
    h.state_mut().queue_open = true;
    h.run_steps(8);
    let needs = h.get_by_label("Needs you").rect().top();
    assert!(h.get_by_label("Cancelled after it was sent (cost unresolved)").rect().top() > needs);
    assert!(h.query_by_label("Finished").is_none(), "it isn't done with");
    press(&mut h, Role::Button, "Clear finished");
    assert!(h.state().runs.as_ref().unwrap().jobs().is_empty());
    assert_eq!(yours(&h).as_deref(), Some("1 needs you"), "the row is gone, the charge isn't");
    h.get_by_label("1 charge may have been billed");
    press(&mut h, Role::Button, "Review charges");
    assert!(h.state().ownership.is_some(), "there it can be settled");
    settle_charge(&mut h);
    assert_eq!(yours(&h), None);
    assert!(h.query_by_label("1 charge may have been billed").is_none());
}

/// Settled with its row still there, the row says so.
#[test]
fn a_settled_charge_needs_nobody() {
    let mut h = stopped(scene(making(image(slow()))));
    h.state_mut().queue_open = true;
    settle_charge(&mut h);
    assert_eq!(yours(&h), None);
    h.get_by_label("Cancelled after it was sent");
    assert!(h.query_by_label_contains("unresolved").is_none(), "nothing is open any more");
    assert!(h.query_by_label("Needs you").is_none() && h.query_by_label("Finished").is_some());
}

/// What a failed job's row says of its cost, with its details folded and then shown.
fn said_of_cost(h: &mut Harness<'static, NodeCraftApp>) -> [Option<&'static str>; 2] {
    h.state_mut().queue_open = true;
    h.run_steps(8);
    ["Show details", "Hide details"].map(|details| {
        let said =
            |cost: &&str| h.query_all_by_label_contains("Failed: ").any(|status| status.accesskit_node().value().is_some_and(|said| said.contains(cost)));
        let cost = ["cost unresolved", "cost settled"].into_iter().find(said);
        // The card has such a link too.
        let dock = h.state().shell_frame().dock.unwrap();
        h.query_all_by_role_and_label(Role::Link, details).find(|link| dock.contains_rect(link.rect())).unwrap().click();
        h.run_steps(4);
        cost
    })
}

/// The charge decides what a failed job's row says of it, not whether its details are shown.
#[test]
fn a_failed_jobs_charge_is_open_until_it_is_settled() {
    let mut h = generated(MockModel { fail: Some(MockFailure::Job(nodecraft_providers::ErrorKind::Timeout)), ..MockModel::new(MockOutput::Image) });
    assert_eq!(yours(&h).as_deref(), Some("1 needs you"), "it was sent, so it may be billed");
    assert_eq!(said_of_cost(&mut h), [Some("cost unresolved"); 2]);
    settle_charge(&mut h);
    assert_eq!(yours(&h), None);
    assert_eq!(said_of_cost(&mut h), [None; 2]);
    h.get_by_label("Not charged");

    let mut h = generated(MockModel { fail: Some(MockFailure::Refused(nodecraft_providers::ErrorKind::Auth)), ..MockModel::new(MockOutput::Image) });
    assert_eq!(said_of_cost(&mut h), [None; 2], "nothing was taken");
}

/// The bar gives up words and entries, never the sign that money may have been taken, though nothing
/// runs and no result is held. The project menu, which lists Queue then, says how many wait.
#[test]
fn an_open_charge_alone_keeps_its_sign_in_the_smallest_windows() {
    let mut h = stopped(scene(making(image(slow()))));
    for cleared in [false, true] {
        if cleared {
            h.state_mut().runs.as_mut().unwrap().clear_finished();
        }
        for (window, scale) in [(Vec2::new(640.0, 400.0), 1.0), (Vec2::new(320.0, 200.0), 1.0), (Vec2::new(900.0, 600.0), 2.0)] {
            let what = format!("{window:?} at {scale}, cleared {cleared}");
            h.set_size(window / scale);
            h.run_steps(24);
            let frame = h.state().shell_frame();
            let sign = h.query_by_role_and_label(Role::Button, "Queue").unwrap_or_else(|| panic!("{what}: no sign"));
            assert!(frame.actions.expand(0.6).contains_rect(sign.rect()), "{what}");
            assert_eq!(sign.accesskit_node().value().as_deref(), Some("1 needs you"), "{what}");
            if frame.fold < Fold::Few {
                continue;
            }
            click(&mut h, "File");
            h.run_steps(8);
            let said: Vec<_> = h.query_all_by_role_and_label(Role::Button, "Queue").map(|node| node.accesskit_node().value()).collect();
            assert_eq!(said, [Some("1 needs you".to_owned()), Some("1 needs you".to_owned())], "{what}: in the bar and in the menu");
            h.key_press(egui::Key::Escape);
            h.run_steps(8);
        }
    }
}

/// As a person does after a look at the provider's records.
fn settle_charge(h: &mut Harness<'static, NodeCraftApp>) {
    let session = &mut h.state_mut().session;
    let page = session.dispatch("usage.unresolved", &json!({})).unwrap();
    let charge = &page["charges"][0];
    let decision =
        json!({"provider": charge["provider"], "key": charge["key"], "token": charge["token"], "instance": charge["instance"], "outcome": "released"});
    session.dispatch("usage.resolve_unresolved", &decision).unwrap();
    // The run host reads the log again on its next turn.
    frames_until(h, |_| true);
    h.run_steps(8);
}

/// Pictures to look at: `NODECRAFT_SHELL_SHOTS=<folder> cargo test … render_the_run_bar -- --ignored`.
#[test]
#[ignore = "writes pictures for a person to look at"]
fn render_the_run_bar() {
    let Some(root) = std::env::var_os("NODECRAFT_SHELL_SHOTS").map(std::path::PathBuf::from) else { return };
    for (theme, dark) in [("Dark", true), ("Light", false)] {
        let mut slow = MockModel::new(MockOutput::Image);
        slow.polls = u32::MAX;
        let mut h = scene_with(making(image(slow)), two_cards);
        h.state_mut().request_run(N, super::super::generate::RunKind::Generate).unwrap();
        frames_until(&mut h, |app| app.run_confirm.is_some());
        accept(&mut h);
        frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|job| job.sent)));
        let app = h.into_state();
        let mut h = Harness::builder().wgpu().with_size(Vec2::new(1440.0, 900.0)).with_pixels_per_point(2.0).build_ui_state(
            move |ui, app: &mut NodeCraftApp| {
                app.look.set_theme(if dark { nodecraft_engine::settings::Theme::Dark } else { nodecraft_engine::settings::Theme::Light });
                app.show(ui);
            },
            app,
        );
        h.state_mut().set_agent_open(false);
        for size in [Vec2::new(1440.0, 900.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0), Vec2::new(320.0, 200.0)] {
            h.set_size(size);
            h.state_mut().queue_open = false;
            h.run_steps(24);
            h.render().unwrap().save(root.join(format!("{theme}-{}x{}-running.png", size.x, size.y))).unwrap();
            h.state_mut().queue_open = true;
            h.run_steps(12);
            h.render().unwrap().save(root.join(format!("{theme}-{}x{}-queue.png", size.x, size.y))).unwrap();
        }
    }
}
