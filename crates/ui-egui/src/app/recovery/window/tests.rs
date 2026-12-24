use super::*;
use crate::app::storage::{self, StorageSetup};
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_types::NodeId;
use std::time::{Duration, SystemTime};

type Window = Harness<'static, NodeCraftApp>;

fn journal(dir: &Path) -> PathBuf {
    dir.join("session.journal")
}
fn slot(dir: &Path, n: u32) -> PathBuf {
    dir.join(format!("session.journal.unrecovered-{n}"))
}
fn launching(dir: &Path) -> NodeCraftApp {
    let setup = StorageSetup { recovery: journal(dir), locks: None, open: None };
    let (session, canvas, kept, _) = NodeCraftApp::storage_session(setup).unwrap();
    let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
    app.attach_recovery(journal(dir), kept);
    app
}
fn window(app: NodeCraftApp) -> Window {
    let mut h = Harness::builder().with_size(egui::Vec2::new(1000.0, 900.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h
}
fn note(app: &mut NodeCraftApp, n: u8) {
    let at = json!({"x": 300.0 * f64::from(n), "y": 40.0});
    app.session.dispatch("node.create", &json!({"canvas": app.canvas, "id": NodeId::from_bytes([n + 80; 16]), "kind": "source.text", "pos": at})).unwrap();
}
/// What a session that added `cards` to a project leaves in slot `n`: to `work-<n>.ncraft`, or to
/// no file.
fn left_behind(dir: &Path, n: u32, cards: u8, saved: bool) {
    let mut app = launching(dir);
    answered(&mut app);
    let mut h = window(app);
    if saved {
        h.state_mut().session.dispatch("file.save_as", &json!({"location": dir.join(format!("work-{n}.ncraft"))})).unwrap();
        h.run();
    }
    for card in 1..=cards {
        note(h.state_mut(), card);
    }
    h.run();
    drop(h);
    std::fs::rename(journal(dir), slot(dir, n)).unwrap();
    origin::carry(&journal(dir), &slot(dir, n));
    // The next session starts with nothing left behind.
    for record in origin::records(&journal(dir)) {
        let _ = std::fs::remove_file(record);
    }
    set_time(&slot(dir, n), u64::from(n));
}
/// `days` after some day.
fn set_time(path: &Path, days: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_782_000_000 + days * 86_400)).unwrap();
}
/// Steps until the thread that reads the copies is done with all of them.
fn read(h: &mut Window) {
    wait(h, |app| app.recovery_window.held.len() == app.recovery_window.copies.len());
}
/// Steps until a thread is done. The window's clock stands meanwhile: how long the thread takes on a busy
/// computer isn't time that passes for the window, where a notice would leave sooner or later for it,
/// and in one of forty cases in the last frame a later `run` allows.
fn wait(h: &mut Window, until: impl Fn(&NodeCraftApp) -> bool) {
    for _ in 0..2000 {
        h.step();
        h.input_mut().time = Some(h.ctx.input(|i| i.time));
        if until(h.state()) {
            h.input_mut().time = None;
            h.run();
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("it did not settle: {:?}", h.state().notice);
}
fn from_the_menu(h: &mut Window) {
    crate::app::topbar_tests::open_entry(h, "Recovery copies…");
    h.step();
    read(h);
}
fn button<'h>(h: &'h Window, starts: &'h str) -> egui_kittest::Node<'h> {
    h.get_by(move |node| node.role() == Role::Button && node.label().is_some_and(|label| label.starts_with(starts)))
}
fn shown(h: &Window) -> bool {
    h.query_by_role_and_label(Role::Dialog, "Recovery copies").is_some()
}
fn asked(h: &Window) -> bool {
    h.query_by_role_and_label(Role::Dialog, "Recover unsaved work?").is_some()
}
fn cards(h: &Window) -> usize {
    h.state().session.document().canvases()[&h.state().canvas].nodes().len()
}
/// As if this session had asked its question already.
fn answered(app: &mut NodeCraftApp) {
    app.recovery = None;
    app.hold_while_asking();
}

/// What the tests here wait for takes its time on a busy computer, and the notices wait with them.
#[test]
fn waiting_for_a_thread_takes_none_of_the_windows_time() {
    let mut h = window(NodeCraftApp::headless().unwrap());
    let app = h.state_mut();
    app.notice = app.notices.success("Something was done a moment ago.");
    let looked = std::cell::Cell::new(0);
    wait(&mut h, |_| looked.replace(looked.get() + 1) == 100);
    assert!(!h.state().notices.is_empty(), "a hundred frames, but no seconds");
    // It leaves in its time.
    h.run_steps((crate::app::notices::TIMEOUT_SECS / 0.25) as usize + 2);
    assert!(h.state().notices.is_empty());
}

#[test]
fn every_copy_is_listed_with_what_it_holds_and_opens_as_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    left_behind(dir, 1, 1, false);
    left_behind(dir, 2, 3, true);
    // Saved again after that work was left behind.
    let file = dir.join("work-2.ncraft");
    let mut bytes = std::fs::read(&file).unwrap();
    std::fs::write(&file, {
        bytes.push(0);
        &bytes
    })
    .unwrap();
    set_time(&file, 9);
    let mut app = launching(dir);
    answered(&mut app);
    let mut h = window(app);
    let before = cards(&h);
    from_the_menu(&mut h);
    for size in [(1000.0, 700.0), (640.0, 400.0), (1000.0, 900.0)] {
        h.set_size(size.into());
        h.run_steps(8);
        crate::app::panel_check::check_question(&h, egui::Id::new("nodecraft.recovery.copies"), &format!("Recovery copies at {size:?}"));
    }
    assert!(shown(&h));
    h.get_by_label("work-2.ncraft");
    h.get_by_label_contains("3 unsaved changes");
    h.get_by_label_contains("work-2.ncraft is newer: saved ");
    h.get_by_label_contains("· 1 unsaved change");
    h.get_by_label("Never saved to a file.");
    assert_eq!(
        h.query_all_by(|node| node.role() == Role::Image && node.label().is_some_and(|label| label.contains("1 card on ") || label.contains(" cards on ")))
            .count(),
        2
    );

    // Nothing behind it reacts.
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(!shown(&h));
    from_the_menu(&mut h);
    button(&h, "Show in folder, work-2.ncraft").click();
    h.run();
    assert!(shown(&h) && h.state().recovery_window.error.is_none());
    button(&h, "Open as copy, work-2.ncraft").click();
    wait(&mut h, |app| app.session.file_status().operation.is_none() && !app.files.owns_input());
    assert_eq!(cards(&h), before + 3, "{:?}", h.state().notice);
    let status = h.state().session.file_status();
    assert!(status.location.is_none() && status.dirty && !shown(&h), "{status:?}");
    assert!(h.state().notice.as_deref().is_some_and(|said| said.starts_with("The recovery copy of work-2.ncraft is open as an unsaved copy")));
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    assert!(slot(dir, 1).exists() && slot(dir, 2).exists(), "opening leaves them");
}

#[test]
fn a_copy_is_deleted_only_after_a_yes() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    left_behind(dir, 1, 1, true);
    left_behind(dir, 2, 2, true);
    std::fs::write(slot(dir, 3), b"no journal at all").unwrap();
    let mut app = launching(dir);
    answered(&mut app);
    let mut h = window(app);
    from_the_menu(&mut h);
    h.get_by_label_contains("This version of NodeCraft can't read it");
    let broken = "Open as copy, session.journal.unrecovered-3";
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&button(&h, broken)).is_disabled());
    button(&h, "Delete, work-1.ncraft").click();
    h.run();
    h.get_by_role_and_label(Role::Button, "Keep").click();
    h.run();
    assert!(slot(dir, 1).exists());
    button(&h, "Delete, work-1.ncraft").click();
    h.run();
    h.get_by_role_and_label(Role::Button, "Delete for good").click();
    h.run();
    assert!(!slot(dir, 1).exists() && !origin::records(&slot(dir, 1)).iter().any(|record| record.exists()));
    assert!(h.query_by_label("work-1.ncraft").is_none() && h.query_by_label("work-2.ncraft").is_some());
    assert!(dir.join("work-1.ncraft").exists(), "the project itself stays");
}

/// The startup question leads to the other copies, waits for them, and is asked again.
#[test]
fn the_startup_question_leads_to_the_other_copies_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    left_behind(dir, 1, 1, true);
    left_behind(dir, 2, 2, true);
    let mut h = window(launching(dir));
    let before = cards(&h);
    assert!(asked(&h));
    h.get_by_role_and_label(Role::Button, "See 1 other copy…").click();
    h.step();
    read(&mut h);
    assert!(shown(&h) && !asked(&h));
    assert!(h.state_mut().session.dispatch("edit.undo", &json!({})).is_err(), "the question still holds the project");
    h.get_by_role_and_label(Role::Button, "Close").click();
    h.run();
    assert!(asked(&h) && !shown(&h));

    h.get_by_role_and_label(Role::Button, "See 1 other copy…").click();
    h.step();
    read(&mut h);
    button(&h, "Open as copy, work-1.ncraft").click();
    wait(&mut h, |app| app.session.file_status().operation.is_none() && !app.files.owns_input() && !app.recovery_deciding());
    assert_eq!(cards(&h), before + 1, "{:?}", h.state().notice);
    assert!(!asked(&h) && !shown(&h));
    assert!(h.state().notice.as_deref().is_some_and(|said| said.contains("stays under File > Copies and backups")), "{:?}", h.state().notice);
    assert!(slot(dir, 1).exists() && slot(dir, 2).exists());
}

/// The question holds the copy it is about, and the list opens that one like any other.
#[test]
fn the_copy_the_question_is_about_opens_from_the_list_too() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    left_behind(dir, 1, 1, true);
    left_behind(dir, 2, 2, true);
    for gone in [true, false] {
        let mut h = window(launching(dir));
        let before = cards(&h);
        h.get_by_role_and_label(Role::Button, "See 1 other copy…").click();
        h.step();
        read(&mut h);
        let aside = dir.join("aside");
        if gone {
            // It can't be opened now, and is still there later.
            std::fs::rename(slot(dir, 2), &aside).unwrap();
        }
        button(&h, "Open as copy, work-2.ncraft").click();
        wait(&mut h, |app| app.session.file_status().operation.is_none() && !app.files.owns_input() && !app.recovery_deciding());
        let said = h.state().notice.clone().unwrap_or_default();
        assert!(!asked(&h) && !shown(&h), "{said}");
        if gone {
            assert!(said.contains("couldn't be opened") && said.contains("File > Copies and backups"), "{said}");
            assert_eq!(cards(&h), before);
            std::fs::rename(&aside, slot(dir, 2)).unwrap();
        } else {
            assert_eq!(cards(&h), before + 2, "{said}");
            assert!(slot(dir, 2).exists());
        }
        // A new launch starts from a clean end of this one.
        h.state_mut().session.close_recovery(true).unwrap();
    }
}

#[test]
fn a_copy_that_does_not_open_leaves_the_question_standing() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    left_behind(dir, 1, 1, true);
    left_behind(dir, 2, 2, true);
    let mut h = window(launching(dir));
    let before = cards(&h);
    h.state_mut().recovery_window.journal = Some(journal(dir));
    let ctx = h.ctx.clone();
    h.state_mut().open_recovery_window(&ctx);
    read(&mut h);
    // Gone between the list and the click.
    std::fs::remove_file(slot(dir, 1)).unwrap();
    button(&h, "Open as copy, work-1.ncraft").click();
    wait(&mut h, |app| app.recovery.is_some());
    assert!(asked(&h) && cards(&h) == before, "{:?}", h.state().notice);
    assert!(h.state().notice.as_deref().is_some_and(|said| said.contains("couldn't be opened")), "{:?}", h.state().notice);

    // Deleting the one asked about answers the question.
    let ctx = h.ctx.clone();
    h.state_mut().open_recovery_window(&ctx);
    read(&mut h);
    button(&h, "Delete, work-2.ncraft").click();
    h.run();
    h.get_by_role_and_label(Role::Button, "Delete for good").click();
    h.run();
    h.get_by_label("There are no recovery copies.");
    h.get_by_role_and_label(Role::Button, "Close").click();
    h.run();
    assert!(!asked(&h) && !slot(dir, 2).exists());
    note(h.state_mut(), 1);
}

/// Recovered work is saved on the way to opening the copy it came from: saving it must not take that
/// copy away first.
#[test]
fn saving_recovered_work_first_leaves_the_copy_it_came_from_to_open() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    left_behind(dir, 1, 2, true);
    let mut h = window(launching(dir));
    h.state_mut().recovery_window.journal = Some(journal(dir));
    let before = cards(&h);
    assert!(asked(&h));
    h.get_by_role_and_label(Role::Button, "Recover").click();
    wait(&mut h, |app| app.session.file_status().operation.is_none() && !app.files.owns_input() && !app.recovery_deciding());
    assert_eq!(cards(&h), before + 2, "{:?}", h.state().notice);
    note(h.state_mut(), 7);
    from_the_menu(&mut h);
    button(&h, "Open as copy, work-1.ncraft").click();
    h.run();
    h.get_by_label_contains("Discard opens the recovery copy of ");
    h.get_by_role_and_label(Role::Button, "Save").click();
    wait(&mut h, |app| app.session.file_status().operation.is_none() && !app.files.owns_input() && !app.recovery_deciding());
    assert_eq!(cards(&h), before + 2, "the copy, without the later card: {:?}", h.state().notice);
    assert!(h.state().session.file_status().location.is_none() && slot(dir, 1).exists());
}

/// With every slot taken the session has no storage, and this window is where to make room.
#[test]
fn copies_can_be_deleted_when_project_files_are_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    left_behind(dir, 1, 1, true);
    let mut app = NodeCraftApp::headless().unwrap();
    assert!(!app.session.file_status().available);
    app.recovery_window.journal = Some(journal(dir));
    let mut h = window(app);
    from_the_menu(&mut h);
    assert!(egui_kittest::kittest::NodeT::accesskit_node(&button(&h, "Open as copy, ")).is_disabled());
    button(&h, "Delete, ").click();
    h.run();
    h.get_by_role_and_label(Role::Button, "Delete for good").click();
    h.run();
    assert!(storage::kept_journals(&journal(dir)).is_empty());
}

#[test]
fn a_preview_survives_positions_no_card_should_have() {
    let mut app = NodeCraftApp::headless().unwrap();
    let t = *app.theme.tokens();
    note(&mut app, 1);
    let whole = Preview::of(app.session.document(), None, &t);
    assert!(whole.cards.iter().all(|card| card.min.x >= 0.0 && card.max.x <= 1.001 && card.max.y <= 1.001));
    let empty = Project::new(nodecraft_types::ProjectId::from_bytes([1; 16]), "Nothing").unwrap();
    assert!(Preview::of(&empty, None, &t).cards.is_empty());
}

/// The little picture shows the cards as tall as the canvas does, in either layout.
#[test]
fn a_preview_has_the_cards_as_tall_as_their_canvas() {
    let mut app = NodeCraftApp::headless().unwrap();
    let t = *app.theme.tokens();
    let canvas = app.canvas;
    let model = json!({"canvas": canvas, "id": NodeId::from_bytes([90; 16]), "kind": "image.flip", "pos": {"x": 0.0, "y": 0.0}});
    app.session.dispatch("node.create", &model).unwrap();
    note(&mut app, 2);
    let mut aspects = Vec::new();
    for layout in ["roomy", "compact"] {
        app.session.dispatch("canvas.set_card_layout", &json!({"canvas": canvas, "layout": layout})).unwrap();
        app.navigation.geometry.refresh(&mut app.session, canvas, app.theme);
        let all = app.navigation.geometry.rects.values().copied().reduce(|all, rect| all.union(rect)).unwrap();
        let preview = Preview::of(app.session.document(), Some(app.session.kinds()), &t);
        assert_eq!(preview.cards.len(), 3);
        assert!((preview.aspect - all.height() / all.width()).abs() < 1e-3, "{layout}: {} is not {all:?}", preview.aspect);
        aspects.push(preview.aspect);
    }
    assert!(aspects[0] != aspects[1], "the two layouts differ here: {aspects:?}");
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_recovery_window() {
    let root = tempfile::tempdir().unwrap();
    let count = std::cell::Cell::new(0);
    let folder = || {
        count.set(count.get() + 1);
        let dir = root.path().join(count.get().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        dir
    };
    let full = |ask: bool| {
        let dir = folder();
        left_behind(&dir, 1, 1, false);
        left_behind(&dir, 2, 3, true);
        left_behind(&dir, 3, 6, true);
        set_time(&dir.join("work-2.ncraft"), 9);
        let whole = std::fs::read(slot(&dir, 3)).unwrap();
        std::fs::write(slot(&dir, 3), &whole[..whole.len() - 9]).unwrap();
        origin::carry(&slot(&dir, 3), &slot(&dir, 3));
        set_time(&slot(&dir, 3), 3);
        let mut app = launching(&dir);
        if !ask {
            answered(&mut app);
        }
        app
    };
    crate::app::appearance::look_tests::at_every_size(
        "recovery-window",
        || full(false),
        (Role::Button, "Close"),
        |h| {
            let ctx = h.ctx.clone();
            h.state_mut().open_recovery_window(&ctx);
            read(h);
            h.run_steps(20);
        },
    );
    crate::app::appearance::look_tests::at_every_size("recovery-question", || full(true), (Role::Button, "Recover"), |h| h.run_steps(80));
}
