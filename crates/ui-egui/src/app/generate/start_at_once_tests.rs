//! Start without asking (#1261), from the press to the run: which runs begin at once, and that every
//! other one asks as before. Providers are mocks whose jobs stay under way unless a test ends them.
use super::guide::{FLUX, LOCAL, SEA, at, until};
use super::*;
use crate::app::generate::RunKind;
use nodecraft_engine::settings::{BudgetSettings, RunSettings};

const WINDOW: Vec2 = Vec2::new(1100.0, 760.0);
const LONG: u32 = u32::MAX;

/// Card [`N`] at 0.03 USD, with runs up to `cents` starting without a question.
fn ready(cents: Option<u64>, polls: u32) -> Harness<'static, NodeCraftApp> {
    let (mut h, _) = at(FLUX, &["bfl", "runway"], polls, WINDOW);
    let runs = RunSettings { start_without_asking: cents.is_some(), at_most_usd_cents: cents.unwrap_or(100) };
    h.state_mut().start_at_once.settings = runs;
    h.run_steps(2);
    h
}

fn started(app: &NodeCraftApp) -> usize {
    app.runs.as_ref().unwrap().jobs().len()
}

/// Both the question and a start are ends of a press.
fn settled(app: &NodeCraftApp) -> bool {
    app.run_confirm.is_some() || started(app) > 0
}

fn run(h: &mut Harness<'static, NodeCraftApp>, nodes: Vec<NodeId>, kind: RunKind) {
    h.state_mut().press_run(nodes, kind).unwrap();
    until(h, settled);
}

fn asks(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.state().run_confirm.is_some() && started(h.state()) == 0
}

fn says(h: &Harness<'static, NodeCraftApp>, words: &str) -> bool {
    h.query_all_by_label_contains(words).next().is_some()
}

#[test]
fn off_as_it_comes_every_run_asks() {
    let mut h = ready(None, LONG);
    assert_eq!(RunSettings::default().at_most(), None);
    run(&mut h, vec![N], RunKind::Generate);
    assert!(asks(&h) && !says(&h, "You are asked because"));
}

#[test]
fn a_small_known_price_starts_at_the_press_and_the_notice_stops_it() {
    let mut h = ready(Some(5), LONG);
    // The card's own button, with the pointer.
    h.state_mut().selection.only(N);
    h.run_steps(4);
    let buttons: Vec<_> = h.query_all_by_role_and_label(Role::Button, "Generate").map(|node| node.rect().center()).collect();
    let pos = *buttons.last().unwrap();
    h.hover_at(pos);
    h.run_steps(2);
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    until(&mut h, settled);
    assert!(h.state().run_confirm.is_none() && started(h.state()) == 1);
    assert!(says(&h, "Started “By moonlight” for 0.03 USD."), "{:?}", h.state().notice);
    let stop = h.query_all_by_role_and_label(Role::Button, "Stop").count();
    assert!(stop >= 1);
    let action = crate::app::notices::Target::Stop(C, vec![N]);
    let ctx = h.ctx.clone();
    h.state_mut().notice_action(&ctx, action);
    until(&mut h, idle);
    assert!(node(h.state()).history.is_empty() && says(&h, "Stopped. A job its provider already took may still be charged."));
}

#[test]
fn a_double_click_and_a_held_key_start_one_run() {
    // Over in a moment, which is when a second press would find it idle again.
    let mut h = ready(Some(5), 0);
    h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
    until(&mut h, |app| node(app).history.len() == 1 && idle(app));
    for _ in 0..5 {
        h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
        h.run_steps(1);
    }
    assert!(h.state().run_confirm.is_none() && idle(h.state()) && node(h.state()).history.len() == 1);

    // On a run that is still going the second press asks nothing either.
    let mut h = ready(Some(5), LONG);
    run(&mut h, vec![N], RunKind::Generate);
    h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
    h.run_steps(4);
    assert!(h.state().run_confirm.is_none() && started(h.state()) == 1);
}

#[test]
fn a_price_over_the_amount_asks_and_says_why() {
    let mut h = ready(Some(0), LONG);
    run(&mut h, vec![N], RunKind::Generate);
    assert!(asks(&h) && says(&h, "You are asked because only free runs start without asking."));
    let mut h = ready(Some(5), LONG);
    // 0.06 USD together.
    let nodes = vec![N, SEA];
    run(&mut h, nodes, RunKind::Generate);
    assert!(asks(&h) && says(&h, "You are asked because only runs up to 0.05 USD start without asking."));
    assert!(says(&h, "Runs 2 cards: By moonlight, Evening sea.") || says(&h, "Runs 2 cards: Evening sea, By moonlight."), "a run of chosen cards lists them");
}

#[test]
fn whatever_the_question_warns_about_asks() {
    // Edits that aren't saved.
    let mut h = ready(None, LONG);
    run(&mut h, vec![N], RunKind::Generate);
    let app = h.state_mut();
    app.run_confirm = None;
    app.start_at_once.settings = RunSettings { start_without_asking: true, at_most_usd_cents: 5 };
    app.editors.entry(N).or_default().draft_title("At night");
    app.press_run(vec![N], RunKind::Generate).unwrap();
    assert!(asks(&h), "drafts");

    // A run that goes on with, or repeats, an earlier one.
    for kind in [RunKind::Again, RunKind::Further, RunKind::Continue] {
        let mut h = ready(Some(5), LONG);
        run(&mut h, vec![N], kind);
        assert!(asks(&h), "{kind:?}");
    }

    // A spending cap this comes close to, although it allows it.
    let mut h = ready(Some(5), LONG);
    h.state_mut().set_budget_caps(BudgetSettings { session_usd_cents: Some(3), ..Default::default() });
    run(&mut h, vec![N], RunKind::Generate);
    assert!(asks(&h) && says(&h, "You are asked because this comes close to one of your spending caps."));
    // One it would pass is refused as before.
    let mut h = ready(Some(5), LONG);
    h.state_mut().set_budget_caps(BudgetSettings { session_usd_cents: Some(2), ..Default::default() });
    run(&mut h, vec![N], RunKind::Generate);
    assert!(asks(&h) && says(&h, "This run can't start:"));
    // One that is far away.
    let mut h = ready(Some(5), LONG);
    h.state_mut().set_budget_caps(BudgetSettings { session_usd_cents: Some(100), ..Default::default() });
    run(&mut h, vec![N], RunKind::Generate);
    assert_eq!(started(h.state()), 1);
}

#[test]
fn only_a_press_in_this_window_starts() {
    // An app form, a conversion, or a saved key ask for the run by themselves.
    let mut h = ready(Some(5), LONG);
    h.state_mut().request_runs(vec![N], RunKind::Generate).unwrap();
    until(&mut h, settled);
    assert!(asks(&h));
    // An agent, a script or the control channel sends the command, which wants the price accepted.
    let mut h = ready(Some(5), LONG);
    let sent = h.state_mut().session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [N]}));
    assert!(sent.is_err() && started(h.state()) == 0);
    // A press doesn't outlive what it was for: the card was edited while its provider was set up.
    let mut h = ready(Some(5), LONG);
    h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
    assert!(h.state().runs.as_ref().unwrap().is_waiting());
    h.state_mut().session.dispatch("node.move", &json!({"canvas": C, "id": SEA, "pos": {"x": 1.0, "y": 1.0}})).unwrap();
    until(&mut h, settled);
    assert!(asks(&h) && says(&h, "You are asked because something changed since you pressed"));
}

#[test]
fn a_saved_key_never_starts_the_run_that_waited() {
    let (mut h, _) = at(FLUX, &[], LONG, WINDOW);
    h.state_mut().start_at_once.settings = RunSettings { start_without_asking: true, at_most_usd_cents: 100 };
    h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
    super::guide::set_up(&mut h, "Add a key for Black Forest Labs");
    super::guide::type_key(&mut h);
    until(&mut h, settled);
    assert!(asks(&h));
}

#[test]
fn a_card_whose_last_run_failed_asks_again() {
    let fail = MockFailure::Job(nodecraft_providers::ErrorKind::JobFailed);
    let mut h = scene(making(image(MockModel { fail: Some(fail), ..MockModel::new(MockOutput::Image) })));
    h.state_mut().start_at_once.settings = RunSettings { start_without_asking: true, at_most_usd_cents: 5 };
    // The mock is no provider a person sets up; with none at all the question would say so.
    h.state_mut().key_accounts.remember(&Account::new("bfl").unwrap());
    h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
    frames_until(&mut h, |app| app.runs.as_ref().unwrap().failure(C, N).is_some() && idle(app));
    assert!(h.state().run_confirm.is_none(), "it cost 0.04 USD at most, and started");
    // Not the second click of a double click.
    super::super::runs::LATER_MS.set(5_000);
    h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    super::super::runs::LATER_MS.set(0);
    assert!(idle(h.state()), "it may have been charged");
    h.run_steps(4);
    assert!(says(&h, "You are asked because the last run of “") && says(&h, "” failed or was stopped."));
}

/// Presses, waits until the job is sent, and stops it.
fn start_and_stop(h: &mut Harness<'static, NodeCraftApp>) {
    super::super::runs::LATER_MS.set(super::super::runs::LATER_MS.get() + 5_000);
    h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
    until(h, |app| app.run_confirm.is_some() || app.runs.as_ref().unwrap().jobs().last().is_some_and(|job| job.sent && !job.state.is_final()));
    assert!(h.state().run_confirm.is_none(), "{:?} {:?}", h.state().start_at_once.asks, h.state().run_confirm.as_ref().map(|asked| asked.told()));
    h.state_mut().stop_started(C, vec![N]);
    until(h, idle);
    let last = h.state().runs.as_ref().unwrap().jobs().last().cloned().unwrap();
    assert!(last.sent && last.may_have_been_charged() == last.priced, "{last:?}");
}

/// On a ComfyUI of one's own nothing can have been charged, so a stop is no reason to ask (#1261).
#[test]
fn a_free_card_on_a_comfyui_of_ones_own_starts_again_after_a_stop() {
    let (mut h, _) = at(LOCAL, &[], LONG, WINDOW);
    let dir = tempfile::tempdir().unwrap();
    let mut store = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(dir.path().to_path_buf())).0;
    store.update(|settings| {
        settings.providers = nodecraft_engine::settings::ProviderSettings::with_comfyui(nodecraft_engine::provider_guide::LOCAL_COMFY, "test");
        settings.runs = RunSettings { start_without_asking: true, at_most_usd_cents: 0 };
    });
    h.state_mut().start_at_once.settings = store.get().runs.clone();
    h.state_mut().store = Some(store);
    h.run_steps(2);
    start_and_stop(&mut h);
    assert!(h.state().runs.as_ref().unwrap().jobs().iter().all(|job| !job.priced));
    start_and_stop(&mut h);
    // Nor once the queue has forgotten the job.
    h.state_mut().runs.as_mut().unwrap().clear_finished();
    start_and_stop(&mut h);
    super::super::runs::LATER_MS.set(0);
}

#[test]
fn a_paid_card_that_was_stopped_asks_and_says_why() {
    let mut h = ready(Some(5), LONG);
    start_and_stop(&mut h);
    for clear in [false, true] {
        if clear {
            h.state_mut().runs.as_mut().unwrap().clear_finished();
        }
        h.state_mut().run_confirm = None;
        super::super::runs::LATER_MS.set(20_000);
        h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
        until(&mut h, |app| app.run_confirm.is_some());
        // What it would buy again is said once, and nothing else about the last run.
        let warned = "1 request of the last run may already have been charged, without bringing a result.";
        assert_eq!((h.query_all_by_label_contains(warned).count(), says(&h, "You are asked because")), (1, false), "cleared: {clear}");
    }
    super::super::runs::LATER_MS.set(0);
}

/// Live recompute made what a run of the card didn't, so its failure is no reason to ask any more; a charge
/// that may stand is, whatever the card has by now.
#[test]
fn a_failure_that_live_recompute_settled_is_no_reason_to_ask_unless_it_may_be_billed() {
    let last_run = "You are asked because the last run of “By moonlight” failed or was stopped.";
    for (reason, asked) in [("it needed a picture", false), ("the connection broke; the job may have been charged", true)] {
        for settled in [false, true] {
            let mut h = ready(Some(5), LONG);
            let runs = h.state_mut().runs.as_mut().unwrap();
            runs.test_failed(C, N, reason);
            if settled {
                assert_eq!(runs.made_live(C, N), !asked, "whether its notice goes as well");
                assert!(runs.failure(C, N).is_none());
            }
            run(&mut h, vec![N], RunKind::Generate);
            assert_eq!(asks(&h), asked || !settled, "{reason}, settled: {settled}");
            assert_eq!(says(&h, last_run), asks(&h));
        }
    }
}

/// The form of a Technique hides what runs, and may be someone else's; its own run button always asks.
#[test]
fn a_form_and_a_canvas_being_published_ask_although_the_same_run_would_start() {
    const VERSION: CanvasId = CanvasId::from_bytes([0x71; 16]);
    const PLACED: NodeId = NodeId::from_bytes([0x50; 16]);
    let place = |h: &mut Harness<'static, NodeCraftApp>| {
        let publish = json!({"canvas": C, "published": VERSION, "seed": NodeId::from_bytes([40; 16]),
            "technique": nodecraft_types::TechniqueId::from_bytes([0x7e; 16]), "name": "Sea maker", "inputs": [],
            "outputs": [{"node": N, "name": "Picture"}], "params": []});
        let session = &mut h.state_mut().session;
        session.dispatch("technique.publish", &publish).unwrap();
        session.dispatch("technique.place", &json!({"canvas": C, "version": VERSION, "id": PLACED, "pos": {"x": 560.0, "y": 420.0}})).unwrap();
        crate::app::tests::cards_done(h);
        h.run_steps(8);
    };
    // Its card is one like any other.
    let mut h = ready(Some(5), LONG);
    place(&mut h);
    run(&mut h, vec![PLACED], RunKind::Refresh);
    assert!(h.state().run_confirm.is_none() && started(h.state()) == 1, "{:?}", h.state().start_at_once.asks);

    let mut h = ready(Some(5), LONG);
    place(&mut h);
    h.state_mut().selection.only(PLACED);
    h.run_steps(8);
    crate::app::card_toolbar::press(&mut h, "Open as app");
    h.run_steps(8);
    assert!(h.state().app_mode.is_some(), "{:?}", h.state().notice);
    h.query_all_by_role_and_label(Role::Button, "Run").last().unwrap().click();
    h.run_steps(2);
    until(&mut h, settled);
    assert!(asks(&h));

    let mut h = ready(Some(5), LONG);
    h.state_mut().publish_canvas(None);
    h.run_steps(8);
    assert!(h.state().publishes_from(C), "{:?}", h.state().notice);
    run(&mut h, vec![N], RunKind::Generate);
    assert!(asks(&h) && says(&h, "You are asked because this canvas is being published as a Technique."));
}

#[test]
fn free_work_starts_unless_it_would_take_an_outdated_input() {
    let mut h = ready(Some(5), 0);
    h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
    until(&mut h, |app| node(app).history.len() == 1 && idle(app));
    let layers = NodeId::from_bytes([100; 16]);
    let session = &mut h.state_mut().session;
    session.dispatch("node.create", &json!({"canvas": C, "id": layers, "kind": nodecraft_nodes::layers::ID, "pos": {"x": 900.0, "y": 120.0}})).unwrap();
    let port = session.document().canvases()[&C].nodes()[&N].outputs[0].name.clone();
    let edge = json!({"id": EdgeId::from_bytes([102; 16]), "from": {"node": N, "port": port}, "to": {"node": layers, "port": nodecraft_nodes::layers::INPUT}, "order": 0});
    session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    // Only free runs, and this is one: it is computed here.
    h.state_mut().start_at_once.settings.at_most_usd_cents = 0;
    h.state_mut().press_run(vec![layers], RunKind::Generate).unwrap();
    // The mock's picture is none that can be opened, so it says that at the end; it did start.
    let over = |app: &NodeCraftApp| idle(app) && app.runs.as_ref().unwrap().failure(C, layers).is_some();
    until(&mut h, |app| app.run_confirm.is_some() || over(app));
    assert!(h.state().run_confirm.is_none());

    let prompt = json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text("The sea at night".into())});
    h.state_mut().session.dispatch("node.param_set", &prompt).unwrap();
    super::super::runs::LATER_MS.set(5_000);
    h.state_mut().press_run(vec![layers], RunKind::Generate).unwrap();
    until(&mut h, |app| app.run_confirm.is_some());
    assert!(says(&h, "You are asked because this would use an outdated result."));
    // With what comes before it nothing outdated is used, but that one costs something.
    h.state_mut().run_confirm = None;
    h.state_mut().press_run(vec![layers], RunKind::Refresh).unwrap();
    until(&mut h, |app| app.run_confirm.is_some());
    assert!(says(&h, "You are asked because only free runs start without asking.") && says(&h, "Runs 2 cards: By moonlight, "));
    h.state_mut().run_confirm = None;
    h.state_mut().start_at_once.settings.at_most_usd_cents = 5;
    h.state_mut().press_run(vec![layers], RunKind::Refresh).unwrap();
    assert!(h.state().run_confirm.is_none() && h.state().notice.as_deref() == Some("Started 2 cards for 0.03 USD."), "{:?}", h.state().notice);
    until(&mut h, |app| node(app).history.len() == 2 && idle(app));
    super::super::runs::LATER_MS.set(0);
}

/// Another window turned it off, or lowered the amount: what this one still holds doesn't count.
#[test]
fn another_windows_change_counts_at_the_press() {
    use nodecraft_engine::settings::{Location, open};
    let dir = tempfile::tempdir().unwrap();
    let file = || Location::Dir(dir.path().to_path_buf());
    let mut h = ready(Some(5), LONG);
    let mut mine = open(file()).0;
    mine.update(|settings| settings.runs = RunSettings { start_without_asking: true, at_most_usd_cents: 5 });
    mine.flush().unwrap();
    h.state_mut().store = Some(mine);
    h.run_steps(2);
    assert!(h.state().start_at_once.settings.start_without_asking);
    let mut theirs = open(file()).0;
    theirs.update(|settings| settings.runs.start_without_asking = false);
    theirs.flush().unwrap();
    run(&mut h, vec![N], RunKind::Generate);
    assert!(asks(&h));
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_starting_without_asking() {
    use super::guide::{SMALL, shot};
    use nodecraft_engine::settings::{Location, open};
    for (size, small) in [(WINDOW, ""), (SMALL, "-small")] {
        let window = |cents: u64| {
            let (mut h, _) = at(FLUX, &["bfl"], LONG, size);
            h.state_mut().start_at_once.settings = RunSettings { start_without_asking: true, at_most_usd_cents: cents };
            h.run_steps(2);
            h
        };
        let mut h = window(5);
        run(&mut h, vec![N], RunKind::Generate);
        assert_eq!(started(h.state()), 1);
        shot(&mut h, &format!("started-at-once{small}"));

        let mut h = window(5);
        run(&mut h, vec![N, SEA], RunKind::Generate);
        assert!(asks(&h));
        shot(&mut h, &format!("asked-because{small}"));

        let dir = tempfile::tempdir().unwrap();
        let mut h = window(5);
        let mut store = open(Location::Dir(dir.path().to_path_buf())).0;
        store.update(|settings| settings.runs = RunSettings { start_without_asking: true, at_most_usd_cents: 5 });
        h.state_mut().store = Some(store);
        h.state_mut().settings.open = true;
        h.run_steps(20);
        h.get_by_role_and_label(Role::CheckBox, "Start without asking").scroll_to_me();
        h.run_steps(20);
        shot(&mut h, &format!("setting{small}"));
    }
}
