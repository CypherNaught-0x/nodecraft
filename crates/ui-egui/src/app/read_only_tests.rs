//! A project whose lock file is refused, in the window: it opens read-only and says why.
use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use std::path::{Path, PathBuf};

fn harness(app: NodeCraftApp) -> Harness<'static, NodeCraftApp> {
    Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(120)
        .with_size(Vec2::new(1000.0, 700.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app)
}
/// Frames until the session's file work, on its own thread, is over and has been taken in.
fn settle(h: &mut Harness<'static, NodeCraftApp>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        h.run_steps(3);
        if h.state().session.file_status().operation.is_none() && h.state().files.idle() {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "the file work didn't end");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
/// A window over the journal `journal` in `dir`, with its lock files in `locks` there.
fn window(dir: &Path, journal: &str, locks: &str, open: Option<PathBuf>) -> NodeCraftApp {
    let setup = storage::StorageSetup { recovery: dir.join(journal), locks: Some(dir.join(locks)), open };
    NodeCraftApp::with_services_and_storage(Default::default(), setup).unwrap()
}
/// Another project file, holding a card.
fn saved(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let mut app = window(dir, &format!("{name}-journal"), "locks", None);
    let node = nodecraft_graph::Node::new(NodeId::from_bytes([7; 16]), "source.text");
    app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": node})).unwrap();
    app.session.dispatch("file.save_as", &json!({"location": path.to_str().unwrap()})).unwrap();
    app.close_storage();
    path
}
fn bar(h: &Harness<'static, NodeCraftApp>) -> String {
    h.get_by_role_and_label(egui::accesskit::Role::Button, "File").accesskit_node().value().unwrap_or_default()
}
fn said(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.query_all_by_label_contains("This project is read-only.").next().is_some()
}

#[test]
fn a_project_whose_lock_file_is_refused_says_why_until_it_can_be_written() {
    let dir = tempfile::tempdir().unwrap();
    let project = saved(dir.path(), "dune.ncraft");
    // Refused by every system, and for every account: a file is where the folder should be.
    let blocked = dir.path().join("blocked");
    std::fs::write(&blocked, b"").unwrap();
    let mut h = harness(window(dir.path(), "journal", "blocked", Some(project.clone())));
    settle(&mut h);
    let status = h.state().session.file_status();
    let reason = status.read_only_reason.expect("the open went through, read-only");
    assert_eq!((status.read_only, reason.code()), (true, "lock_refused"));
    h.get_by_label("This project is read-only. Something else is in the place of NodeCraft's lock files. Look at NodeCraft's folder project-locks-v1 and move away what isn't NodeCraft's, then open the project again. To keep changes, use Save a copy.");
    assert_eq!(bar(&h), "dune, read-only");
    // It can be changed, only not saved there; the bar keeps saying so once the notice is gone.
    let retitle = json!({"canvas": h.state().canvas, "id": NodeId::from_bytes([7; 16]), "title": "New"});
    h.state_mut().session.dispatch("node.title", &retitle).unwrap();
    let dismiss = h.get_by_label(notices::DISMISS);
    dismiss.click();
    h.run_steps(4);
    assert!(!said(&h));
    assert_eq!(bar(&h), "dune, read-only, not saved");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "File").click();
    h.run_steps(4);
    assert!(said(&h), "the project's menu says why, and what to do");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);

    // Opened again after the advice was followed, it can be written, and nothing says otherwise.
    std::fs::remove_file(&blocked).unwrap();
    let location = project.to_str().unwrap();
    h.state_mut().session.dispatch("file.open", &json!({"location": location, "discard_dirty": true})).unwrap();
    settle(&mut h);
    assert_eq!(bar(&h), "dune, saved");
    assert!(!said(&h));
}

/// The notice is about the open project, so it goes with it even when nobody dismissed it, and each
/// project that is read-only is told once.
#[test]
fn the_notice_goes_with_its_project() {
    let dir = tempfile::tempdir().unwrap();
    let project = saved(dir.path(), "dune.ncraft");
    std::fs::write(dir.path().join("blocked"), b"").unwrap();
    let mut h = harness(window(dir.path(), "journal", "blocked", Some(project.clone())));
    settle(&mut h);
    assert_eq!(h.query_all_by_label_contains("This project is read-only.").count(), 1);
    let open = json!({"location": project.to_str().unwrap(), "discard_dirty": true});
    h.state_mut().session.dispatch("file.open", &open).unwrap();
    settle(&mut h);
    assert_eq!(h.query_all_by_label_contains("This project is read-only.").count(), 1, "said again, not twice");
    h.state_mut().session.dispatch("file.new", &json!({"discard_dirty": true})).unwrap();
    settle(&mut h);
    assert!(!said(&h) && bar(&h).starts_with("Untitled"));
}

/// Another window having the project open is no refusal: it isn't opened at all, as before.
#[test]
fn a_project_open_in_another_window_is_said_to_be_open_there() {
    let dir = tempfile::tempdir().unwrap();
    let project = saved(dir.path(), "dune.ncraft");
    let mut owner = harness(window(dir.path(), "first", "locks", Some(project.clone())));
    settle(&mut owner);
    assert!(!owner.state().session.file_status().read_only);
    let mut h = harness(window(dir.path(), "second", "locks", Some(project)));
    settle(&mut h);
    let status = h.state().session.file_status();
    assert_eq!((status.location, status.read_only), (None, false));
    h.get_by_label("dune.ncraft couldn't be opened: project is already open in another session. The new project is open instead and can be saved.");
    assert!(!said(&h));
}

/// Bypassing a card is an edit like any other: a project that can't be saved over takes it, keeps saying why
/// it is read-only, and takes back only what was said about the cards that are left out (#1258).
#[test]
fn a_card_is_bypassed_in_a_read_only_project_and_the_reason_stays() {
    let dir = tempfile::tempdir().unwrap();
    let (path, card) = (dir.path().join("dune.ncraft"), NodeId::from_bytes([7; 16]));
    let mut app = window(dir.path(), "first", "locks", None);
    let layers = app.session.kinds().get(nodecraft_nodes::layers::ID).unwrap().instantiate_instance(card, Default::default(), &Default::default()).unwrap();
    app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": layers})).unwrap();
    app.session.dispatch("file.save_as", &json!({"location": path.to_str().unwrap()})).unwrap();
    app.close_storage();
    std::fs::write(dir.path().join("blocked"), b"").unwrap();
    let mut h = harness(window(dir.path(), "journal", "blocked", Some(path.clone())));
    settle(&mut h);
    let on = |h: &Harness<'static, NodeCraftApp>| h.state().session.document().canvases()[&h.state().canvas].nodes()[&card].bypass_switch();
    assert!(said(&h) && !on(&h));
    let app = h.state_mut();
    let failure = notices::Work::Run;
    app.notice = app.notices.failure(NoticeKind::Error, "Layers went wrong.", [((app.canvas, card), failure)], None);
    app.selection.only(card);
    h.run_steps(4);
    for bypassed in [true, false] {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
        h.run_steps(4);
        assert_eq!((on(&h), said(&h)), (bypassed, true), "{:?}", h.state().notice);
        assert!(h.query_by_label("Layers went wrong.").is_none());
        assert_eq!(bar(&h), "dune, read-only, not saved");
    }
    // Nothing reached the file, whose number a bypassed card would raise.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::B);
    h.run_steps(4);
    let before = std::fs::read(&path).unwrap();
    assert!(h.state_mut().session.dispatch("file.save", &json!({})).is_err());
    settle(&mut h);
    assert!(on(&h) && said(&h) && std::fs::read(&path).unwrap() == before);
}
