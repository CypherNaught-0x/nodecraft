//! What is said about a running job when another project takes the open one's place, before and after
//! (#1264). The run goes on either way; how its results are kept is tested in the engine.
use super::*;

fn frames(h: &mut Harness<'static, NodeCraftApp>, done: impl Fn(&NodeCraftApp) -> bool) {
    frames_until(h, move |app| app.session.file_status().operation.is_none() && done(app));
}

fn notices(h: &Harness<'static, NodeCraftApp>) -> String {
    h.state().notices.visible().map(|notice| notice.text.clone()).collect::<Vec<_>>().join(" | ")
}

const WAITS: &str = "1 job is still running for";

#[test]
fn opening_another_project_says_what_still_runs_for_this_one() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str| dir.path().join(name);
    let provider = stubborn();
    let made = provider.clone();
    let mut h = scene(Box::new(move |_, _| Ok(Arc::new(made.clone()))));
    let app = h.state_mut();
    app.session.attach_storage(Box::new(nodecraft_format::NativeStorage::new(file("recovery")).unwrap())).unwrap();
    // Another project first, so that there is one to open.
    let (mut other, _) = NodeCraftApp::starter_document().map(|(project, canvas)| (Session::new(project).unwrap(), canvas)).unwrap();
    other.attach_storage(Box::new(nodecraft_format::NativeStorage::new(file("elsewhere")).unwrap())).unwrap();
    other.dispatch("file.save_as", &json!({"location": file("other.ncraft")})).unwrap();
    drop(other);
    app.session.dispatch("file.save_as", &json!({"location": file("sea.ncraft")})).unwrap();
    let ours = app.session.document().id();

    press(&mut h, Role::Button, "Generate");
    frames(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.left_for(ours).jobs == 1));

    // With unsaved work the question says it.
    let rename = json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text("The sea at dusk".into())});
    h.state_mut().session.dispatch("node.param_set", &rename).unwrap();
    let ctx = h.ctx.clone();
    h.state_mut().open_another(file("other.ncraft"), &ctx);
    h.run();
    h.get_by_label_contains(&format!("{WAITS} this project. Open it again to put the result on its card."));
    shoot(&mut h, "open-while-running-question.png");
    click(&mut h, "Discard");
    frames(&mut h, |app| app.session.document().id() != ours);
    assert!(notices(&h).contains(&format!("{WAITS} the project before. Open it again to put the result on its card.")), "{}", notices(&h));
    shoot(&mut h, "open-while-running-said.png");

    // Nothing unsaved is nothing to ask about. Its own project gets the result when it comes.
    (h.state_mut().notices, h.state_mut().notice) = Default::default();
    h.state_mut().open_another(file("sea.ncraft"), &ctx);
    frames(&mut h, |app| app.session.document().id() == ours);
    assert!(!notices(&h).contains("still running"), "{}", notices(&h));
    provider.go.store(true, Ordering::SeqCst);
    frames(&mut h, idle);
    assert_eq!(node(h.state()).history.len(), 1, "{}", notices(&h));
    assert!(h.state().runs.as_ref().unwrap().held().is_empty());
}
