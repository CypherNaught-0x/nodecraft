use super::*;
use crate::app::export_tests::{EXPORT_TESTS, finish};
use crate::app::storage::StorageSetup;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::library::LibraryStore;
use nodecraft_types::NodeId;
use std::time::Duration;

type Window = Harness<'static, NodeCraftApp>;
const WORDS: &str = "correct horse battery";

/// An app whose settings folder is `dir`/`desk`, with a shader in its library and a card.
fn at_desk(dir: &Path, desk: &str, shader: bool) -> NodeCraftApp {
    let folder = dir.join(desk);
    std::fs::create_dir_all(&folder).unwrap();
    let setup = StorageSetup { recovery: folder.join("session.journal"), locks: None, open: None };
    let (session, canvas, _, _) = NodeCraftApp::storage_session(setup).unwrap();
    let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
    let (store, _) = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(folder.clone()));
    app.store = Some(store);
    if shader {
        let library = json!({"version": 1, "shaders": [{"name": "Glow", "next": 2, "versions": [{"version": 1, "shader": {"source": "a", "params": []}}]}]});
        nodecraft_engine::shader_library::file_store(folder.join("shaders")).save(&serde_json::to_vec(&library).unwrap()).unwrap();
    }
    app.set_libraries_folder(Some(folder));
    let node = json!({"canvas": app.canvas, "id": NodeId::from_bytes([81; 16]), "kind": "source.text", "pos": {"x": 40.0, "y": 40.0}});
    app.session.dispatch("node.create", &node).unwrap();
    app
}
fn window(app: NodeCraftApp) -> Window {
    let show = |ui: &mut egui::Ui, app: &mut NodeCraftApp| {
        app.export_close_request(ui.ctx());
        app.show(ui);
    };
    let mut h = Harness::builder().with_size(egui::Vec2::new(1000.0, 900.0)).build_ui_state(show, app);
    h.run();
    h
}
/// A few frames: a dialog measures itself, takes the keyboard, then draws.
fn settle(h: &mut Window) {
    h.run_steps(8);
}
fn menu(h: &mut Window, item: &str) {
    crate::app::topbar_tests::open_entry(h, item);
    settle(h);
}
fn click(h: &mut Window, role: Role, label: &str) {
    h.get_by_role_and_label(role, label).click();
    settle(h);
}
fn write(h: &mut Window, label: &str, text: &str) {
    h.get_by_role_and_label(Role::PasswordInput, label).click();
    settle(h);
    h.get_by_role_and_label(Role::PasswordInput, label).type_text(text);
    settle(h);
}
fn shown(h: &Window, dialog: &str) -> bool {
    h.query_by_role_and_label(Role::Dialog, dialog).is_some()
}
/// Steps until no backup is being restored.
fn restored(h: &mut Window) {
    for _ in 0..5000 {
        h.step();
        if !matches!(h.state().backups.shown, Some(Shown::Working(..))) {
            settle(h);
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("it did not settle: {:?}", h.state().notice);
}
/// Backs the app's project and libraries up to `path`.
fn back_up(h: &mut Window, path: &Path) {
    menu(h, "Back up…");
    write(h, "Passphrase", WORDS);
    write(h, "Passphrase again", WORDS);
    h.state_mut().exports.answer = Some(path.to_owned());
    h.get_by_role_and_label(Role::Button, "Choose where to save…").click();
    h.step();
    finish(h);
}

#[test]
fn a_project_and_libraries_go_from_one_computer_to_the_next() {
    let _serial = EXPORT_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Sea.ncbackup");
    let mut h = window(at_desk(dir.path(), "old", true));
    back_up(&mut h, &path);
    assert_eq!(h.state().notice.as_deref(), Some("Backed up as Sea.ncbackup."));
    assert!(std::fs::read(&path).unwrap().starts_with(b"NCBACKUP\x01\x00\x01"), "encrypted");
    let project = h.state().session.document().clone();
    drop(h);

    let mut h = window(at_desk(dir.path(), "new", false));
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.state_mut().backups.answer = Some(path);
    menu(&mut h, "Restore a backup…");
    assert!(shown(&h, "Restore a backup"));
    fits(&mut h, "nodecraft.backup.restore");
    let folder = dir.path().join("new");
    h.state_mut().backups.answer = Some(folder.clone());
    click(&mut h, Role::Button, "Change folder…");
    h.get_by_label("Its project goes to new");

    // A wrong passphrase is said where it is entered, and changes nothing.
    write(&mut h, "Passphrase", "wrong horse battery");
    h.key_press(egui::Key::Enter);
    h.step();
    restored(&mut h);
    assert!(shown(&h, "Restore a backup"));
    h.get_by_label("Wrong passphrase, or the backup is damaged or was changed.");
    assert!(!folder.join("shaders").exists());

    h.get_by_role_and_label(Role::PasswordInput, "Passphrase").click();
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    write(&mut h, "Passphrase", "");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    settle(&mut h);
    h.get_by_role_and_label(Role::PasswordInput, "Passphrase").type_text(WORDS);
    settle(&mut h);
    h.get_by_role_and_label(Role::Button, "Restore").click();
    h.step();
    restored(&mut h);
    assert!(shown(&h, "Backup restored"), "{:?}", h.state().notice);
    h.get_by_label("Added to your libraries: 1 shader.");
    assert!(folder.join("shaders/shaders.json").exists());
    let file = std::fs::read_dir(&folder).unwrap().flatten().map(|entry| entry.path()).find(|path| path.extension().is_some_and(|e| e == "ncraft")).unwrap();

    // As Open does, it waits for what is typed here and in no file.
    let (canvas, text) = (h.state().canvas, NodeId::from_bytes([46; 16]));
    let create = json!({"canvas": canvas, "id": text, "kind": "source.text", "pos": {"x": 0, "y": 0}});
    h.state_mut().session.dispatch("node.create", &create).unwrap();
    let here = h.state().session.document().clone();
    crate::app::publish_technique::tests::fill_in(h.state_mut(), "Tides");
    click(&mut h, Role::Button, "Open the project");
    assert_eq!(h.state().session.document(), &here);
    assert_eq!(h.state().notice.as_deref(), Some("A Technique you are filling in isn't published yet. Publish or cancel it first."));
    h.run_steps(4);
    assert!(h.query_by_role_and_label(Role::Button, "Open the project").is_none(), "not while that is so");
    // Once that is done it is offered again, right there.
    h.state_mut().publishing = None;
    h.run_steps(4);
    assert!(h.query_by_label_contains("can be opened now.").is_some(), "{:?}", h.state().notice);
    click(&mut h, Role::Button, "Open the project");
    for _ in 0..2000 {
        if h.state().session.document() == &project {
            break;
        }
        // The untouched starter project may ask first.
        if let Some(discard) = h.query_by_role_and_label(Role::Button, "Discard") {
            discard.click();
        }
        h.step();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(h.state().session.document(), &project, "{:?}", h.state().notice);
    assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(file)));
}

#[test]
fn a_backup_is_not_made_until_its_protection_is_decided() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(at_desk(dir.path(), "desk", true));
    menu(&mut h, "Back up…");
    let blocked = |h: &Window| h.get_by_role_and_label(Role::Button, "Choose where to save…").accesskit_node().is_disabled();
    assert!(blocked(&h));
    // The keyboard is in the passphrase already. Nothing typed there reaches the canvas.
    let before = h.state().session.revision();
    h.event(egui::Event::Text("tiny".into()));
    settle(&mut h);
    assert!(blocked(&h));
    h.event(egui::Event::Text(" but longer".into()));
    settle(&mut h);
    assert!(matches!(&h.state().backups.shown, Some(Shown::Create(create)) if create.passphrase == "tiny but longer"));
    assert!(blocked(&h), "not entered twice");
    write(&mut h, "Passphrase again", "tiny and");
    h.get_by_label("The two passphrases aren't the same.");
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert!(shown(&h, "Back up") && !h.state().export_pending(), "Enter does no more than the button would");
    // Without one, it says what that means.
    click(&mut h, Role::CheckBox, "Protect it with a passphrase");
    h.get_by_label("Anyone who has the file can read everything in it.");
    assert!(!blocked(&h));
    click(&mut h, Role::CheckBox, "This project, with its media");
    click(&mut h, Role::CheckBox, "My libraries: techniques, saved files, Elements, shaders and skills");
    assert!(blocked(&h), "nothing to back up");
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(!shown(&h, "Back up"));
    assert_eq!(h.state().session.revision(), before);
}

#[test]
fn what_cannot_be_restored_or_backed_up_whole_is_said() {
    let _serial = EXPORT_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(at_desk(dir.path(), "desk", true));
    let other = dir.path().join("notes.ncbackup");
    std::fs::write(&other, b"my notes, not a backup").unwrap();
    h.state_mut().backups.answer = Some(other);
    menu(&mut h, "Restore a backup…");
    assert_eq!(h.state().notice.as_deref(), Some("notes.ncbackup can't be restored: this is not a NodeCraft backup."));
    assert!(!shown(&h, "Restore a backup"));
    // A library that can't be read doesn't stop the rest, and isn't passed over in silence.
    std::fs::write(dir.path().join("desk/shaders/shaders.json"), b"{").unwrap();
    back_up(&mut h, &dir.path().join("Sea.ncbackup"));
    let notice = h.state().notice.as_deref().unwrap().to_owned();
    assert_eq!(notice, "Backed up as Sea.ncbackup. Shaders couldn't be backed up: the shader library file is damaged.");
}

#[test]
fn a_restore_can_be_cancelled_and_leaves_nothing() {
    /// Keeps the job until the test runs it.
    #[derive(Default)]
    struct Held(std::sync::Mutex<Option<nodecraft_engine::save_runner::SaveJob>>);
    impl nodecraft_engine::save_runner::SaveRunner for Held {
        fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
            *self.0.lock().unwrap() = Some(job);
            Ok(())
        }
    }
    let _serial = EXPORT_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Sea.ncbackup");
    let mut h = window(at_desk(dir.path(), "desk", true));
    back_up(&mut h, &path);
    let runner = std::sync::Arc::new(Held::default());
    h.state_mut().exports.runner = Some(runner.clone());
    h.state_mut().backups.answer = Some(path);
    menu(&mut h, "Restore a backup…");
    write(&mut h, "Passphrase", WORDS);
    h.get_by_role_and_label(Role::Button, "Restore").click();
    h.run_steps(3);
    assert!(shown(&h, "Restoring the backup") && h.state().restoring_backup());

    // Quitting now asks about it by its name.
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    h.run_steps(3);
    assert!(shown(&h, "A backup is still being restored."));
    h.get_by_role_and_label(Role::Button, "Keep restoring").click();
    h.run_steps(3);

    h.get_by_role_and_label(Role::Button, "Cancel").click();
    h.run_steps(3);
    runner.0.lock().unwrap().take().unwrap().run();
    restored(&mut h);
    assert_eq!(h.state().notice.as_deref(), Some("Restoring was cancelled; nothing was changed."));
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|entry| entry.file_name()).collect();
    assert_eq!(left.len(), 2, "the backup and the settings folder: {left:?}");
}

#[test]
fn the_palette_offers_both() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(at_desk(dir.path(), "desk", false));
    let labels: Vec<_> = h.state().palette_entries().into_iter().map(|entry| entry.label.to_string()).collect();
    for label in ["Back up", "Restore a backup"] {
        assert!(labels.iter().any(|found| found == label), "{label}");
    }
    h.state_mut().open_back_up();
    settle(&mut h);
    assert!(shown(&h, "Back up"));
}

/// The open question is whole in small windows and, in the last, at 200 %. Leaves the window as it was.
fn fits(h: &mut Window, id: &str) {
    for size in [(1000.0, 700.0), (640.0, 400.0), (320.0, 200.0), (1000.0, 900.0)] {
        h.set_size(size.into());
        settle(h);
        crate::app::panel_check::check_question(h, egui::Id::new(id), &format!("{id} at {size:?}"));
    }
}

#[test]
fn backing_up_is_asked_whole_in_small_windows() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(at_desk(dir.path(), "desk", true));
    menu(&mut h, "Back up…");
    fits(&mut h, "nodecraft.backup.create");
}

#[test]
fn techniques_that_differ_are_named_as_not_restored() {
    let names: Vec<String> = (1..=7).map(|n| format!("Say (version {n})")).collect();
    let result = json!({"projects": [], "failed": [], "unknown": 0,
        "libraries": {"techniques": {"added": 0, "kept": 1, "renamed": 0, "missing": 0, "different": names}}});
    let done = Done::of(result.as_object().unwrap(), "/films".into());
    let [problem] = done.problems.as_slice() else { panic!("{:?}", done.problems) };
    assert!(problem.contains("weren't restored") && problem.contains("Say (version 5) and 2 more."), "{problem}");
    assert!(!done.lines.iter().any(|line| line.contains("Restoring the backup again")), "that wouldn't bring them: {:?}", done.lines);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_backing_up_and_restoring() {
    let root = tempfile::tempdir().unwrap();
    let count = std::cell::Cell::new(0);
    let app = || {
        count.set(count.get() + 1);
        let mut app = at_desk(&root.path().join(count.get().to_string()), "desk", true);
        app.recovery = None;
        app
    };
    use crate::app::appearance::look_tests::{Shell, at_every_size as pictures};
    pictures("backup-create", app, (Role::Button, "Choose where to save…"), |h: &mut Shell| {
        h.state_mut().open_back_up();
        h.run_steps(20);
        h.event(egui::Event::Text(WORDS.into()));
        h.run_steps(20);
    });
    let asked = |encrypted: bool, error: Option<&str>| Restore {
        path: "/Users/ana/Desktop/Sea backup.ncbackup".into(),
        encrypted,
        passphrase: if encrypted { WORDS.into() } else { String::new() },
        folder: "/Users/ana/Documents/Films".into(),
        libraries: Some(true),
        error: error.map(str::to_owned),
        new: false,
    };
    pictures("backup-restore", app, (Role::Button, "Restore"), |h: &mut Shell| {
        h.state_mut().backups.shown = Some(Shown::Restore(asked(true, Some("Wrong passphrase, or the backup is damaged or was changed."))));
        h.run_steps(20);
    });
    pictures("backup-restore-open", app, (Role::Button, "Restore"), |h: &mut Shell| {
        h.state_mut().backups.shown = Some(Shown::Restore(asked(false, None)));
        h.run_steps(20);
    });
    pictures("backup-restored", app, (Role::Button, "Open the project"), |h: &mut Shell| {
        let result = json!({"projects": ["Sea.ncraft"], "unknown": 0,
            "libraries": {"techniques": {"added": 2, "kept": 1, "renamed": 0, "missing": 0, "different": ["Poster (version 2)"]}, "assets": {"added": 14, "kept": 3, "renamed": 0, "missing": 1},
                "elements": {"added": 3, "kept": 0, "renamed": 1, "missing": 0}, "skills": {"added": 1, "kept": 0, "renamed": 0, "missing": 0}},
            "failed": [{"library": "shaders", "reason": "the shader library is busy; try again"}]});
        h.state_mut().backups.shown = Some(Shown::Done(Done::of(result.as_object().unwrap(), "/Users/ana/Documents/Films".into())));
        h.run_steps(20);
    });
}
