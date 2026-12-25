use super::*;
use crate::app::storage::StorageSetup;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};

type Window = Harness<'static, NodeCraftApp>;

fn window(app: NodeCraftApp) -> Window {
    let mut h = Harness::builder().with_size(egui::Vec2::new(1400.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h
}
fn press(h: &mut Window, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click();
    h.run();
}
fn on_disk(dir: &std::path::Path) -> NodeCraftApp {
    NodeCraftApp::with_services_and_storage(Default::default(), StorageSetup { recovery: dir.join("recovery"), locks: None, open: None }).unwrap()
}
fn note(app: &mut NodeCraftApp, n: u8, text: &str) {
    let values = [("text".to_owned(), nodecraft_types::Value::Text(text.into()))].into();
    let node = nodecraft_engine::generation_catalog::default_registry()
        .unwrap()
        .0
        .get("source.text")
        .unwrap()
        .descriptor()
        .instantiate(NodeId::from_bytes([n; 16]), &values)
        .unwrap();
    app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": node})).unwrap();
}
fn cards(h: &Window) -> usize {
    h.state().session.document().canvases()[&h.state().canvas].nodes().len()
}
fn named(h: &Window) -> Vec<String> {
    nodecraft_engine::version_cmds::newest_first(h.state().session.document()).into_iter().map(|version| version.name.clone()).collect()
}
/// Types a name and keeps the project under it, as a person does.
fn keep(h: &mut Window, name: &str) {
    h.get_by_role_and_label(Role::TextInput, "Name").click();
    h.run();
    h.event(egui::Event::Text(name.into()));
    h.run();
    press(h, "Save version");
}

#[test]
fn a_version_is_kept_from_the_file_menu_and_restored() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(on_disk(dir.path()));
    let before = cards(&h);
    press(&mut h, "File");
    press(&mut h, "Versions…");
    assert!(!h.state().files.menu_open());
    h.get_by_label("No versions yet.");
    assert!(h.state().why_not_keep().is_some(), "a version needs a name");
    keep(&mut h, "First cut");
    assert_eq!(named(&h), ["First cut"]);
    h.get_by_label("Nothing has changed since.");
    note(h.state_mut(), 9, "a later idea");
    h.run();
    h.get_by_label("Since then:");
    h.get_by_label_contains("1 card added");

    press(&mut h, "Restore");
    assert_eq!(cards(&h), before);
    assert_eq!(named(&h), ["Before restoring “First cut”", "First cut"]);
    assert!(h.state().notice.as_deref().is_some_and(|said| said.contains("back as “First cut” kept it")), "{:?}", h.state().notice);
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run();
    assert_eq!((cards(&h), named(&h)), (before + 1, vec!["First cut".to_owned()]));
}

/// While the project is shared live, a canvas that a restore brings back is private, and it is said.
#[test]
fn restoring_while_shared_says_what_came_back_is_private() {
    let mut h = window(NodeCraftApp::with_services(Default::default()).unwrap());
    let notes = CanvasId::from_bytes([0x71; 16]);
    h.state_mut().session.dispatch("canvas.create", &json!({"canvas": notes, "title": "Notes"})).unwrap();
    h.state_mut().versions.open();
    h.run();
    keep(&mut h, "First cut");
    h.state_mut().session.dispatch("canvas.remove", &json!({"canvas": notes})).unwrap();
    h.state_mut().session.swap_resource(Some(nodecraft_engine::canvas_cmds::SharedLive));
    h.run();
    press(&mut h, "Restore");
    assert!(h.state().session.document().canvases()[&notes].is_private());
    assert!(h.state().notice.as_deref().is_some_and(|said| said.contains("The canvas that came back is private.")), "{:?}", h.state().notice);
}

#[test]
fn a_version_is_renamed_and_deleted_only_after_a_yes() {
    let mut h = window(NodeCraftApp::with_services(Default::default()).unwrap());
    h.state_mut().versions.open();
    h.run();
    keep(&mut h, "First cut");
    press(&mut h, "Rename…");
    h.get_by_role_and_label(Role::TextInput, "Note").click();
    h.run();
    h.event(egui::Event::Text("Sent on Monday".into()));
    h.run();
    press(&mut h, "Rename");
    h.get_by_label("Sent on Monday");
    press(&mut h, "Delete…");
    press(&mut h, "Keep");
    assert_eq!(named(&h), ["First cut"]);
    press(&mut h, "Delete…");
    press(&mut h, "Delete version");
    assert!(named(&h).is_empty());
    h.get_by_label("No versions yet.");
}

#[test]
fn opening_a_copy_asks_about_unsaved_changes_and_leaves_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(on_disk(dir.path()));
    let before = cards(&h);
    h.state_mut().versions.open();
    h.run();
    keep(&mut h, "First cut");
    let file = dir.path().join("work.ncraft");
    h.state_mut().session.dispatch("file.save_as", &json!({"location": file})).unwrap();
    note(h.state_mut(), 9, "a later idea");
    h.run();
    press(&mut h, "Open as copy");
    h.get_by_label_contains("Discard opens “First cut” as a copy");
    press(&mut h, "Cancel");
    assert_eq!(cards(&h), before + 1);
    press(&mut h, "Open as copy");
    h.get_by_role_and_label(Role::Button, "Save").click();
    for _ in 0..400 {
        if h.state().session.file_status().location.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.run_steps(1);
    }
    h.run();
    let status = h.state().session.file_status();
    assert!(status.location.is_none() && status.dirty, "{status:?} {:?}", h.state().notice);
    assert_eq!((cards(&h), named(&h).len()), (before, 0));
    // The file has what was saved on the way.
    let saved = nodecraft_format::decode(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved.project.versions().len(), 1);
    assert_eq!(saved.project.canvases().values().map(|canvas| canvas.nodes().len()).sum::<usize>(), before + 1);
}

/// Saves of the same minute look alike without the seconds.
#[test]
fn earlier_saves_of_the_same_minute_show_the_seconds() {
    let save = |saved_ms| Save { id: String::new(), saved_ms, cards: 1, canvases: 1, bytes: 1 };
    // On a full minute.
    let minute = 1_782_000_000_000;
    let shown = dates(&[save(minute + 200_000), save(minute + 7_000), save(minute + 3_000)]);
    assert_eq!(Some(&shown[0]), date(minute + 200_000).as_ref());
    assert!(shown[1].contains(":07") && shown[2].contains(":03") && shown[1].len() > shown[0].len(), "{shown:?}");
}

/// What a save wrote over can be opened again, and leaves the file alone.
#[test]
fn an_earlier_save_is_listed_and_opened_as_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(on_disk(dir.path()));
    let before = cards(&h);
    let file = dir.path().join("work.ncraft");
    h.state_mut().session.dispatch("file.save_as", &json!({"location": file})).unwrap();
    h.state_mut().versions.open();
    h.run();
    assert!(h.query_by_label_contains("Earlier saves").is_none(), "nothing was saved over yet");
    note(h.state_mut(), 9, "a later idea");
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    h.run();
    let written = std::fs::read(&file).unwrap();
    h.get_by_label_contains("What this project's file held");
    let open = |h: &Window| h.query_all_by(|node| node.role() == Role::Button && node.label().is_some_and(|label| label.starts_with("Open as copy, "))).count();
    assert_eq!(open(&h), 1);
    h.get_by(|node| node.role() == Role::Button && node.label().is_some_and(|label| label.starts_with("Open as copy, "))).click();
    for _ in 0..400 {
        if h.state().session.file_status().location.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.run_steps(1);
    }
    h.run();
    assert_eq!(cards(&h), before, "{:?}", h.state().notice);
    assert!(h.state().session.file_status().location.is_none());
    h.get_by_label_contains("The save of ");
    assert_eq!(std::fs::read(&file).unwrap(), written);
    assert_eq!(open(&h), 0, "the copy has no file, so no earlier saves");

    // Opened again, they can be deleted.
    h.state_mut().session.dispatch("file.open", &json!({"location": file, "discard_dirty": true})).unwrap();
    h.run();
    press(&mut h, "Delete earlier saves…");
    press(&mut h, "Delete for good");
    assert_eq!(open(&h), 0);
}

/// The save on the way to the oldest earlier save adds one, and must not drop that one for it.
#[test]
fn saving_first_does_not_lose_the_earlier_save_that_was_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(on_disk(dir.path()));
    let before = cards(&h);
    let file = dir.path().join("work.ncraft");
    h.state_mut().session.dispatch("file.save_as", &json!({"location": file})).unwrap();
    for n in 1..=12u8 {
        // A file's time says which save it was.
        std::thread::sleep(std::time::Duration::from_millis(5));
        note(h.state_mut(), n + 20, "one more");
        h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    }
    note(h.state_mut(), 40, "not saved yet");
    h.state_mut().versions.open();
    h.run();
    let kept = h.state_mut().session.dispatch("file.versions", &json!({})).unwrap()["versions"].as_array().unwrap().clone();
    let oldest = kept.last().unwrap().clone();
    assert_eq!((kept.len(), &oldest["cards"]), (10, &json!(before + 2)), "as many as are kept");
    // The rows are newest first.
    let last = |h: &Window, scroll: bool| {
        let rows = h.get_all_by(|node| node.role() == Role::Button && node.label().is_some_and(|label| label.starts_with("Open as copy, ")));
        let row = rows.last().unwrap();
        if scroll { row.scroll_to_me() } else { row.click() }
    };
    last(&h, true);
    h.run();
    last(&h, false);
    h.run();
    h.get_by_label_contains("Discard opens the save of ");
    h.get_by_role_and_label(Role::Button, "Save").click();
    settle(&mut h);
    assert!(h.state().session.file_status().location.is_none(), "{:?}", h.state().notice);
    assert_eq!(cards(&h), before + 2, "{:?}", h.state().notice);
    let saved = nodecraft_format::decode(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved.project.canvases().values().map(|canvas| canvas.nodes().len()).sum::<usize>(), before + 13);
}

/// Until the opened copy, or whatever else was asked for, is there.
fn settle(h: &mut Window) {
    for _ in 0..2000 {
        h.run_steps(1);
        if !h.state().files.owns_input() && h.state().session.file_status().operation.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    h.run();
}

/// An opened copy may be the only place its state is in: nothing takes it for the starter project.
#[test]
fn an_opened_copy_is_unsaved_work_when_something_else_opens_and_when_the_app_quits() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(on_disk(dir.path()));
    let before = cards(&h);
    h.state_mut().versions.open();
    h.run();
    note(h.state_mut(), 9, "only in the version");
    keep(&mut h, "First cut");
    let kept = h.state().session.document().versions().values().next().unwrap().id;
    note(h.state_mut(), 10, "a later idea");
    h.run();
    press(&mut h, "Open as copy");
    h.get_by_label_contains("Discard opens “First cut” as a copy");
    h.get_by_role_and_label(Role::Button, "Discard").click();
    settle(&mut h);
    assert_eq!((cards(&h), named(&h).len()), (before + 1, 0), "{:?}", h.state().notice);
    assert!(!h.state().session.untouched());

    // Something else to open asks about it first.
    let ctx = h.ctx.clone();
    h.state_mut().open_kept(Kept { command: "version.open", params: json!({"id": kept}), name: "“Second cut”".into() }, &ctx);
    h.run();
    h.get_by_label_contains("Discard opens “Second cut” as a copy");
    press(&mut h, "Cancel");
    assert_eq!(cards(&h), before + 1);

    // Quitting leaves it in the journal, and the next launch offers it.
    let expected = h.state().session.document().clone();
    h.state_mut().close_storage();
    drop(h);
    let offer = crate::app::recovery::RecoveryOffer::read(dir.path().join("recovery"));
    assert_eq!(offer.found.as_ref().unwrap().snapshot.project, expected);
    drop(offer);
    let setup = StorageSetup { recovery: dir.path().join("recovery"), locks: None, open: None };
    let (_, _, offered, _) = NodeCraftApp::storage_session(setup).unwrap();
    assert!(offered.is_some(), "a journal that holds nothing unsaved would not be kept");
}

#[test]
fn choosing_it_in_the_palette_opens_the_panel() {
    let mut h = window(NodeCraftApp::with_services(Default::default()).unwrap());
    h.state_mut().palette = Some(crate::palette::Palette::new(egui::Pos2::ZERO, egui::Pos2::new(300.0, 300.0)));
    h.run();
    h.event(egui::Event::Text("versions".into()));
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(h.state().palette.is_none() && h.state().versions.open, "{:?}", h.state().notice);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_earlier_saves() {
    let dir = tempfile::tempdir().unwrap();
    let folder = std::cell::Cell::new(0);
    let full = || {
        folder.set(folder.get() + 1);
        let dir = dir.path().join(folder.get().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = on_disk(&dir);
        app.session.dispatch("file.save_as", &json!({"location": dir.join("sea.ncraft")})).unwrap();
        for n in 0..3u8 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            note(&mut app, n + 20, "A calm sea at dusk");
            app.session.dispatch("file.save", &json!({})).unwrap();
        }
        app.versions.open();
        app
    };
    crate::app::appearance::look_tests::at_every_size("earlier-saves", full, (Role::Button, "Open as copy, "), |h| h.run_steps(20));
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_versions() {
    let full = || {
        let mut app = NodeCraftApp::with_services(Default::default()).unwrap();
        for (n, name) in ["First cut", "With the blue sky", "Sent to the client"].into_iter().enumerate() {
            let id = VersionId::from_bytes([u8::try_from(n + 1).unwrap(); 16]);
            app.session.dispatch("version.save", &json!({"id": id, "name": name, "at_ms": 1_782_000_000_000u64 + n as u64 * 90_000_000})).unwrap();
            note(&mut app, u8::try_from(n + 20).unwrap(), "A calm sea at dusk");
        }
        app.versions.open();
        app
    };
    crate::app::appearance::look_tests::at_every_size("versions", full, (Role::Button, "Restore"), |h| {
        h.run_steps(8);
        h.state_mut().versions.choose(Some(VersionId::from_bytes([2; 16])));
        h.run_steps(20);
    });
}

/// A project as it looks after a few days of work: versions with their notes, what changed since one,
/// and the earlier saves of its file.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_project_with_versions_and_earlier_saves() {
    const DAY: u64 = 86_400_000;
    let dir = tempfile::tempdir().unwrap();
    let folder = std::cell::Cell::new(0);
    let full = || {
        folder.set(folder.get() + 1);
        let dir = dir.path().join(folder.get().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = on_disk(&dir);
        app.session.dispatch("file.save_as", &json!({"location": dir.join("Harbour film.ncraft")})).unwrap();
        // A save's time names it, to the second.
        let second = || std::thread::sleep(std::time::Duration::from_millis(1100));
        second();
        let kept = [
            ("First cut", "Opens on the boats", 6, "The harbour before sunrise, mist on the water"),
            ("With the storm", "", 3, "Rain on the quay, lamps in the windows"),
            ("Sent to the client", "They liked the ending", 1, "The boats leave one by one"),
        ];
        for (n, (name, note_text, days, card)) in (1u8..).zip(kept) {
            app.session
                .dispatch("version.save", &json!({"id": VersionId::from_bytes([n; 16]), "name": name, "note": note_text, "at_ms": now_ms() - days * DAY}))
                .unwrap();
            note(&mut app, n + 20, card);
            app.session.dispatch("file.save", &json!({})).unwrap();
            second();
        }
        let canvas = app.canvas;
        for (n, x, y) in [(21u8, -530.0, -110.0), (22, -530.0, 90.0), (23, -160.0, 90.0)] {
            app.session.dispatch("node.move", &json!({"canvas": canvas, "id": NodeId::from_bytes([n; 16]), "pos": {"x": x, "y": y}})).unwrap();
        }
        app.versions.open();
        app
    };
    use crate::app::appearance::look_tests::at_every_size as pictures;
    pictures("versions-and-earlier-saves", full, (Role::Button, "Open as copy, "), |h| h.run_steps(20));
    pictures("versions-comparison", full, (Role::Button, "Restore"), |h| {
        h.run_steps(8);
        h.state_mut().versions.choose(Some(VersionId::from_bytes([2; 16])));
        h.run_steps(20);
    });
}
