//! What a card says about its last run once a named version is back in its place.
use super::*;
use nodecraft_types::VersionId;

const KEPT: VersionId = VersionId::from_bytes([7; 16]);

fn words(h: &Harness<'static, NodeCraftApp>) -> Vec<String> {
    super::super::overview_tests::texts(h).into_iter().map(|(text, _)| text).collect()
}
/// A frame of the app, which the runs go along with.
fn frame(h: &mut Harness<'static, NodeCraftApp>) {
    let ctx = h.ctx.clone();
    h.state_mut().tick_runs(&ctx);
    h.run();
}
fn ask(h: &mut Harness<'static, NodeCraftApp>, command: &str, params: serde_json::Value) {
    h.state_mut().session.dispatch(command, &params).unwrap();
    frame(h);
}
fn prompt(h: &mut Harness<'static, NodeCraftApp>, text: &str) {
    ask(h, "node.param_set", json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text(text.into())}));
}

fn kept(fail: Option<MockFailure>) -> Harness<'static, NodeCraftApp> {
    let mut h = scene(making(image(MockModel { polls: 1, fail, ..MockModel::new(MockOutput::Image) })));
    ask(&mut h, "version.save", json!({"id": KEPT, "name": "Before"}));
    prompt(&mut h, "something else");
    h
}
/// The run asked for with what the card holds now was stopped before anything of it was sent.
fn never_started(h: &mut Harness<'static, NodeCraftApp>) {
    h.state_mut().runs.as_mut().unwrap().test_never_started(C, N);
    frame(h);
    h.get_by_label("It never started");
}
fn stopped(h: &Harness<'static, NodeCraftApp>) -> bool {
    words(h).iter().any(|text| text == "Stopped")
}

/// It was stopped for what the card asked for since, not for what it asks for again.
#[test]
fn a_restored_card_does_not_say_how_a_later_request_ended() {
    let mut h = kept(None);
    never_started(&mut h);
    // An ordinary edit is no reason to forget it.
    prompt(&mut h, "something else again");
    assert!(stopped(&h));
    ask(&mut h, "version.restore", json!({"id": KEPT}));
    assert!(!stopped(&h) && h.query_by_label("It never started").is_none(), "{:?}", words(&h));
    h.get_by_role_and_label(Role::Button, "Generate");
}

/// The version holds the card as it was when it was stopped.
#[test]
fn a_card_restored_as_it_was_when_it_stopped_still_says_so() {
    let mut h = kept(None);
    never_started(&mut h);
    let after = VersionId::from_bytes([8; 16]);
    ask(&mut h, "version.save", json!({"id": after, "name": "After"}));
    prompt(&mut h, "something else again");
    ask(&mut h, "version.restore", json!({"id": after}));
    assert!(stopped(&h));
}

/// Nothing takes back what a request may have cost.
#[test]
fn a_restored_card_still_says_what_may_be_billed() {
    let mut h = kept(Some(MockFailure::Job(nodecraft_providers::ErrorKind::JobFailed)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    h.run();
    h.get_by_label_contains("It may still be billed.");
    ask(&mut h, "version.restore", json!({"id": KEPT}));
    assert!(words(&h).iter().any(|text| text == "Failed"));
    h.get_by_label_contains("It may still be billed.");
}
