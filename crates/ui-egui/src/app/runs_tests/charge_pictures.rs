//! Pictures of what is said about money, for a person to look at beside the design (#1264):
//! `NODECRAFT_SHOTS=/abs/folder … --run-ignored only -E 'test(pictures_of_what_a_job_cost)'`.
use super::*;
use crate::app::appearance::look_tests::save_both;

const REFERENCE: NodeId = NodeId::from_bytes([94; 16]);
fn free() -> String {
    MOCK_IMAGE.replace(r#"pricing = { type = "per_call", price = "0.04 USD" }"#, r#"pricing = { type = "free" }"#)
}

/// A card that is to make a picture, beside the one it goes by.
fn dune(catalog: &str, make: Make) -> Harness<'static, NodeCraftApp> {
    let mut h = scene_in(catalog, "mock-square", make, |_, _| {});
    let app = h.state_mut();
    app.key_accounts.remember(&nodecraft_engine::secrets::Account::new("mock").unwrap());
    for (command, params) in [
        ("node.title", json!({"canvas": C, "id": N, "title": "Dune at dusk"})),
        (
            "node.param_set",
            json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text("Dunes at dusk, low sun behind the ridge. Nobody in the frame.".into())}),
        ),
    ] {
        app.session.dispatch(command, &params).unwrap();
    }
    let at = nodecraft_graph::Position { x: 500.0, y: 120.0 };
    let picture = crate::app::card_surface_tests::picture();
    let files = [nodecraft_engine::import::Incoming { name: "Dune reference.png", bytes: &picture }];
    nodecraft_engine::import::import_files(&mut app.session, C, at, 300.0, &files, &[REFERENCE]).unwrap();
    h.run();
    h
}

fn run(h: &mut Harness<'static, NodeCraftApp>) {
    ask(h);
    // What is free has no price in it.
    let accept = h.query_all_by_label_contains("Generate").rfind(|node| node.accesskit_node().role() == Role::Button);
    accept.unwrap().click();
    h.run();
}

fn ask(h: &mut Harness<'static, NodeCraftApp>) {
    h.state_mut().request_runs(vec![N], super::super::generate::RunKind::Generate).unwrap();
    frames_until(h, |app| app.run_confirm.is_some());
}

/// Both cards in sight beside an open panel, as sharp as on a good screen.
fn save(mut h: Harness<'static, NodeCraftApp>, name: &str) {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    h.set_pixels_per_point(2.0).step();
    h.set_size(Vec2::new(1200.0, 850.0)).step();
    h.state_mut().view.pan = Vec2::new(-40.0, 60.0);
    // No more frames than that, since a notice goes after a while.
    std::thread::sleep(Duration::from_millis(300));
    h.step();
    save_both(&mut h, std::path::Path::new(&folder), name);
}

/// The provider took the job and lost it: it may have been billed.
fn lost() -> Harness<'static, NodeCraftApp> {
    let mut taken = MockModel::new(MockOutput::Image);
    (taken.polls, taken.fail) = (1, Some(MockFailure::Job(nodecraft_providers::ErrorKind::Expired)));
    let mut h = dune(MOCK_IMAGE, making(image(taken)));
    run(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    h.run();
    h
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_what_a_job_cost() {
    // A person found out that nothing was charged.
    let mut h = lost();
    let page = h.state_mut().session.dispatch("usage.unresolved", &json!({})).unwrap();
    let charge = &page["charges"][0];
    let decision = json!({"provider": charge["provider"], "key": charge["key"], "token": charge["token"], "outcome": "released"});
    h.state_mut().session.dispatch("usage.resolve_unresolved", &decision).unwrap();
    for _ in 0..5 {
        frames_until(&mut h, |_| true);
    }
    h.state_mut().queue_open = true;
    save(h, "released-charge");

    // Running it again buys it again.
    let mut h = lost();
    ask(&mut h);
    save(h, "paying-again");

    // Work that costs nothing is stopped, and its result waits.
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = dune(&free(), making(image(slow)));
    run(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|job| job.sent)));
    let mut second = h.state().runs.as_ref().unwrap().jobs()[0].clone();
    second.key.job.0 += 1;
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| jobs.push(second.clone()));
    h.state_mut().queue_open = true;
    save(h, "stopping-free-work");
    let short = MockModel { cut_short: Some("the picture stops half way"), ..MockModel::new(MockOutput::Image) };
    let mut h = dune(&free(), making(image(short)));
    run(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.held().len() == 1));
    h.state_mut().queue_open = true;
    save(h, "held-free-result");
}

/// Another project is opened while a job is going, with unsaved work.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_what_a_job_cost_when_the_project_changes() {
    for said in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        let mut slow = MockModel::new(MockOutput::Image);
        slow.polls = u32::MAX;
        let mut h = dune(MOCK_IMAGE, making(image(slow)));
        let app = h.state_mut();
        app.session.attach_storage(Box::new(nodecraft_format::NativeStorage::new(file("recovery")).unwrap())).unwrap();
        let (mut other, _) = NodeCraftApp::starter_document().map(|(project, canvas)| (Session::new(project).unwrap(), canvas)).unwrap();
        other.attach_storage(Box::new(nodecraft_format::NativeStorage::new(file("elsewhere")).unwrap())).unwrap();
        other.dispatch("file.save_as", &json!({"location": file("Harbour.ncraft")})).unwrap();
        drop(other);
        app.session.dispatch("file.save_as", &json!({"location": file("Dunes.ncraft")})).unwrap();
        let ours = app.session.document().id();
        run(&mut h);
        frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|job| job.sent)));
        h.state_mut().session.dispatch("node.title", &json!({"canvas": C, "id": N, "title": "Dune at night"})).unwrap();
        let ctx = h.ctx.clone();
        h.state_mut().open_another(file("Harbour.ncraft"), &ctx);
        h.run();
        if said {
            click(&mut h, "Discard");
            frames_until(&mut h, |app| app.session.file_status().operation.is_none() && app.session.document().id() != ours);
            save(h, "opened-while-running");
        } else {
            save(h, "opening-while-running");
        }
    }
}
