//! Start without asking (#1261) next to bypassed cards and Run from here (#1258), against a mock that
//! counts what it is asked for: what may start at a press past a bypassed card, and what still asks.
use super::bypass1258::{GRADE, POSTER, WRITER, asked, bypassed, card, chain_with, choose, go, keys, made, settled};
use super::*;
use crate::app::generate::RunKind;
use nodecraft_engine::settings::RunSettings;

/// Runs up to `cents` start at the press. The mock needs no key; without the name of any the question
/// would say that no provider is set up.
fn at_once(h: &mut Harness<'static, NodeCraftApp>, cents: u64) {
    let app = h.state_mut();
    app.start_at_once.settings = RunSettings { start_without_asking: true, at_most_usd_cents: cents };
    app.key_accounts.remember(&Account::new("bfl").unwrap());
    later(5_000);
    h.run_steps(2);
}

/// So that a press isn't taken for the second one of a double click.
fn later(ms: u64) {
    super::super::runs::LATER_MS.set(super::super::runs::LATER_MS.get() + ms);
}

fn bypass(h: &mut Harness<'static, NodeCraftApp>, cards: &[NodeId]) {
    choose(h, cards);
    keys(h, egui::Modifiers::COMMAND, egui::Key::B);
}

/// Presses for a run of `nodes` and waits until it is over or asked about.
fn press_for(h: &mut Harness<'static, NodeCraftApp>, nodes: Vec<NodeId>, kind: RunKind) {
    settled(h);
    later(5_000);
    h.state_mut().press_run(nodes, kind).unwrap();
    frames_until(h, |app| app.run_confirm.is_some() || idle(app) && !app.runs.as_ref().unwrap().is_waiting());
    settled(h);
    h.run_steps(4);
}

fn asks(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.state().run_confirm.is_some()
}

fn says(h: &Harness<'static, NodeCraftApp>, words: &str) -> bool {
    h.query_all_by_label_contains(words).next().is_some()
}

fn change(h: &mut Harness<'static, NodeCraftApp>, id: NodeId, words: &str) {
    let prompt = json!({"canvas": C, "id": id, "name": "prompt", "value": Value::Text(words.into())});
    h.state_mut().session.dispatch("node.param_set", &prompt).unwrap();
    settled(h);
}

/// It takes in cards nobody chose, uses what is before it as it is, and its button promises the price
/// first: no amount makes it start by itself, from the key, the palette or a card.
#[test]
fn run_from_here_always_asks() {
    let (mut h, mock) = made();
    at_once(&mut h, 200);
    let billed = mock.billed();
    type Press = fn(&mut Harness<'static, NodeCraftApp>);
    let presses: [Press; 3] = [
        |h| keys(h, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Enter),
        |h| assert!(h.state_mut().dispatch_palette_command("run.from_here")),
        // Even where somebody lets it through the one way in for runs that may start.
        |h| h.state_mut().press_run(vec![POSTER], RunKind::FromHere).unwrap(),
    ];
    for press_it in presses {
        choose(&mut h, &[POSTER]);
        press_it(&mut h);
        frames_until(&mut h, |app| app.run_confirm.is_some());
        h.run_steps(4);
        h.get_by_role_and_label(Role::Button, "Run from here for 0.05 USD");
        assert!(!says(&h, "You are asked because"), "its own words say what it runs");
        press(&mut h, Role::Button, "Cancel");
        h.run_steps(4);
    }
    // With an outdated result before it, too, which it names.
    change(&mut h, WRITER, "Describe a wave");
    choose(&mut h, &[N]);
    keys(&mut h, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Enter);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("“Writer” is out of date. Its result is used as it is.");
    assert_eq!((mock.billed(), idle(h.state())), (billed, true), "nothing was sent or charged");
}

/// Past a bypassed card a run is as good as any other: at its price it starts, and only its card is bought.
#[test]
fn a_small_run_past_a_bypassed_card_starts_at_the_press() {
    let (mut h, mock) = made();
    bypass(&mut h, &[GRADE]);
    at_once(&mut h, 5);
    let sent = asked(&mock).len();
    press_for(&mut h, vec![POSTER], RunKind::Generate);
    assert!(!asks(&h), "{:?}", h.state().run_confirm.as_ref().map(|asked| asked.told()));
    assert_eq!(asked(&mock)[sent..], ["mock-edit"]);
    // Not looked for on the canvas: it leaves after a few seconds, which waiting for a slow preview can take.
    assert_eq!(h.state().notice.as_deref(), Some("Started “Poster” for 0.05 USD."));
    assert_eq!(card(&h, POSTER).history.len(), 2);
}

/// The wire from the bypassed card brings what is before it, which is out of date: that is used as it is
/// only after a question, here as on a direct wire.
#[test]
fn an_outdated_result_that_comes_past_a_bypassed_card_is_asked_about() {
    let (mut h, mock) = made();
    bypass(&mut h, &[GRADE]);
    at_once(&mut h, 200);
    change(&mut h, N, "A dune at night");
    let billed = mock.billed();
    press_for(&mut h, vec![POSTER], RunKind::Generate);
    assert!(asks(&h) && says(&h, "You are asked because this would use an outdated result."), "{:?}", h.state().notice);
    assert_eq!(mock.billed(), billed);
    // With the dune in the run nothing outdated is used.
    h.state_mut().run_confirm = None;
    press_for(&mut h, vec![POSTER], RunKind::Refresh);
    assert!(!asks(&h));
    assert_eq!(h.state().notice.as_deref(), Some("Started 2 cards for 0.09 USD."));
    assert_eq!(mock.billed(), billed + 2);
}

/// Bypassed or put back between the press and the price, a card changes what the run reads and costs.
#[test]
fn a_bypass_switched_after_the_press_asks_and_the_price_shown_before_is_not_taken() {
    let (mut h, mock) = chain_with("mock-writer", 20.0, MockModel::new(MockOutput::Image));
    at_once(&mut h, 200);
    settled(&mut h);
    // Its provider is still being set up when the card is bypassed.
    h.state_mut().press_run(vec![WRITER], RunKind::Generate).unwrap();
    assert!(h.state().runs.as_ref().unwrap().is_waiting());
    let switch = |h: &mut Harness<'static, NodeCraftApp>, on: bool| {
        h.state_mut().session.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [GRADE], "bypassed": on})).unwrap();
    };
    switch(&mut h, true);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.run_steps(4);
    assert!(says(&h, "You are asked because something changed since you pressed"));
    assert!(mock.requests().is_empty());
    // The open question is about the canvas before the next switch, and its token no longer counts.
    let old = h.state_mut().session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [WRITER]})).unwrap();
    switch(&mut h, false);
    h.run_steps(4);
    h.get_by_label("The canvas changed after this price was quoted. Nothing was started.");
    assert!(h.query_by_role_and_label(Role::Button, "Generate for 0.01 USD").is_none());
    let accept = json!({"token": old["token"], "amounts": {"USD": 10_000}});
    let error = h.state_mut().session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [WRITER], "accept": accept})).unwrap_err();
    assert!(error.message.contains("changed since quotation"), "{error:?}");
    assert!(mock.requests().is_empty() && idle(h.state()));
}

/// Another run asked for while a pressed one waits for its provider isn't that one changed: it asks with
/// its own words only.
#[test]
fn a_press_that_still_waits_says_nothing_about_the_next_run() {
    for kind in [RunKind::FromHere, RunKind::Again] {
        let (mut h, mock) = chain_with("mock-writer", 20.0, MockModel::new(MockOutput::Image));
        at_once(&mut h, 200);
        settled(&mut h);
        h.state_mut().press_run(vec![WRITER], RunKind::Generate).unwrap();
        assert!(h.state().runs.as_ref().unwrap().is_waiting());
        h.state_mut().request_runs(vec![WRITER], kind).unwrap();
        frames_until(&mut h, |app| app.run_confirm.is_some());
        h.run_steps(4);
        assert!(!says(&h, "You are asked because"), "{kind:?}");
        assert!(mock.requests().is_empty() && idle(h.state()));
    }
}

/// Leaving a card out and taking it in again settles nothing about its last run, nor about the cards
/// that waited for it: they are asked about as before.
#[test]
fn a_card_that_failed_is_asked_about_whatever_its_bypass_was_since() {
    let fail = MockFailure::Job(nodecraft_providers::ErrorKind::JobFailed);
    let (mut h, mock) = chain_with("mock-writer", 20.0, MockModel { fail: Some(fail), ..MockModel::new(MockOutput::Image) });
    keys(&mut h, egui::Modifiers::COMMAND, egui::Key::Enter);
    go(&mut h, "Run changed for 0.12 USD");
    let failed = |h: &Harness<'static, NodeCraftApp>, id: NodeId| h.state().runs.as_ref().unwrap().fell_out(C, id);
    assert!(failed(&h, N) && failed(&h, GRADE) && failed(&h, POSTER) && !failed(&h, WRITER));
    at_once(&mut h, 200);
    let sent = asked(&mock);
    bypass(&mut h, &[N, GRADE]);
    assert_eq!(bypassed(&h), [GRADE, N]);
    bypass(&mut h, &[N, GRADE]);
    assert!(bypassed(&h).is_empty() && failed(&h, N));
    press_for(&mut h, vec![N], RunKind::Generate);
    assert!(asks(&h) && says(&h, "You are asked because the last run of “Dune” failed or was stopped."));
    assert_eq!(asked(&mock), sent, "nothing more was sent");
    h.state_mut().run_confirm = None;
}

/// The run past a bypassed card isn't one of that card, so what happened there is no reason to ask; what
/// happened to a card of the run is.
#[test]
fn a_run_past_a_bypassed_card_asks_for_its_own_cards_failures_only() {
    let (mut h, mock) = made();
    at_once(&mut h, 200);
    let billed = mock.billed();
    h.state_mut().runs.as_mut().unwrap().test_failed(C, GRADE, "the connection broke; the job may have been charged");
    bypass(&mut h, &[GRADE]);
    press_for(&mut h, vec![POSTER], RunKind::Generate);
    assert!(!asks(&h));
    assert_eq!(mock.billed(), billed + 1);
    bypass(&mut h, &[GRADE]);
    press_for(&mut h, vec![GRADE], RunKind::Generate);
    assert!(asks(&h) && says(&h, "You are asked because the last run of “Grade” failed or was stopped."));
    h.state_mut().run_confirm = None;
    bypass(&mut h, &[GRADE]);
    h.state_mut().runs.as_mut().unwrap().test_failed(C, POSTER, "a card before it failed");
    press_for(&mut h, vec![POSTER], RunKind::Generate);
    assert!(asks(&h) && says(&h, "You are asked because the last run of “Poster” failed or was stopped."));
    assert_eq!(mock.billed(), billed + 1);
}
