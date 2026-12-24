use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use std::{cell::Cell, collections::VecDeque, rc::Rc};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("nodecraft-file407-{}-{sequence}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn app(&self, journal: &str) -> NodeCraftApp {
        NodeCraftApp::with_services_and_storage(Default::default(), storage::StorageSetup { recovery: self.0.join(journal), locks: None, open: None }).unwrap()
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn harness(app: NodeCraftApp) -> Harness<'static, NodeCraftApp> {
    Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(120)
        .with_size(Vec2::new(1000.0, 700.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app)
}
// Native saves and opens now complete on a real worker. Simulated frames must yield wall-clock time;
// the fixed deadline fails rather than hiding a stuck publication or retrying an operation.
fn settle(h: &mut Harness<'static, NodeCraftApp>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        h.step();
        if h.state().session.file_status().operation.is_none()
            && h.output().viewport_output.get(&egui::ViewportId::ROOT).unwrap().repaint_delay != std::time::Duration::ZERO
        {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "file workflow did not settle within the fixture deadline");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn add(app: &mut NodeCraftApp, n: u8) {
    let node = nodecraft_graph::Node::new(NodeId::from_bytes([n; 16]), "source.text");
    app.session.dispatch("node.add", &json!({"canvas":app.canvas,"node":node})).unwrap();
}
/// One made as a person makes it, so that its words can be typed in.
fn add_text_card(app: &mut NodeCraftApp) {
    let id = NodeId::from_bytes([45; 16]);
    app.session.dispatch("node.create", &json!({"canvas": app.canvas, "id": id, "kind": "source.text", "pos": {"x": 0, "y": 0}})).unwrap();
}
fn stub(app: &mut NodeCraftApp, outcomes: Vec<Option<PathBuf>>) -> Rc<Cell<usize>> {
    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    let mut outcomes = VecDeque::from(outcomes);
    app.files.picker = Box::new(move |_| {
        count.set(count.get() + 1);
        Ok(Box::pin(std::future::ready(Ok(outcomes.pop_front().expect("unexpected picker")))))
    });
    calls
}
fn saved(dir: &Scratch, name: &str, id: u8) -> PathBuf {
    let path = dir.file(name);
    let mut app = dir.app(&format!("seed-{id}"));
    add(&mut app, id);
    app.session.dispatch("file.save_as", &json!({"location":path.to_str().unwrap()})).unwrap();
    app.close_storage();
    path
}
#[test]
fn untitled_save_as_and_existing_save_use_real_atomic_files_and_bounded_recents() {
    let dir = Scratch::new("save");
    let first = dir.file("forest.custom");
    let second = dir.file("forest-copy.ncraft");
    let mut app = dir.app("journal");
    add(&mut app, 41);
    let calls = stub(&mut app, vec![Some(first.clone()), Some(second.clone())]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    settle(&mut h);
    assert!(first.is_file());
    assert_eq!(calls.get(), 1);
    assert!(!h.state().session.file_status().dirty);
    add(h.state_mut(), 42);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    settle(&mut h);
    assert_eq!(calls.get(), 1);
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::S);
    settle(&mut h);
    assert_eq!(calls.get(), 2);
    assert!(second.is_file());
    assert_eq!(h.state().files.projects.recent(), vec![second.to_str().unwrap(), first.to_str().unwrap()]);
    let expected = h.state().session.document().clone();
    h.state_mut().session.dispatch("file.open", &json!({"location":second.to_str().unwrap(),"discard_dirty":true})).unwrap();
    assert_eq!(h.state().session.document(), &expected);
}
#[test]
fn clean_open_palette_and_cancel_use_only_ui_picker_boundary() {
    let dir = Scratch::new("open");
    let file = saved(&dir, "open.ncraft", 43);
    let mut app = dir.app("journal");
    let calls = stub(&mut app, vec![None, Some(file.clone())]);
    app.session.dispatch("file.save_as", &json!({"location":dir.file("initial.ncraft").to_str().unwrap()})).unwrap();
    let expected = app.session.document().clone();
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    settle(&mut h);
    assert_eq!(h.state().session.document(), &expected);
    assert!(h.state().notice.is_none());
    // The same UI dispatch used by a chosen palette entry obtains a location.
    let ctx = h.ctx.clone();
    h.state_mut().begin_file("file.open", &ctx);
    settle(&mut h);
    assert_eq!(calls.get(), 2);
    assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(file)));
    assert!(!h.state().session.file_status().dirty);
    let count = calls.get();
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    assert_eq!(calls.get(), count, "direct Session calls never see picker");
}
#[test]
fn dirty_cancel_discard_and_save_before_open_preserve_exact_work() {
    for choice in ["Cancel", "Discard", "Save"] {
        let dir = Scratch::new(choice);
        let target = saved(&dir, "target.ncraft", 44);
        let source = dir.file("source.ncraft");
        let mut app = dir.app("journal");
        add(&mut app, 45);
        let expected = app.session.document().clone();
        let calls = stub(&mut app, vec![Some(target.clone()), Some(source.clone())]);
        let mut h = harness(app);
        settle(&mut h);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
        settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Save changes before opening?");
        crate::app::panel_check::check_answers(&h, "Save", &["Cancel"], "Discard");
        h.get_by_label(choice).click();
        settle(&mut h);
        if choice == "Cancel" {
            assert_eq!(h.state().session.document(), &expected);
            assert!(!source.exists());
        } else {
            assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(target)));
            assert!(!h.state().session.document().canvases().values().any(|c| c.nodes().contains_key(&NodeId::from_bytes([45; 16]))));
        }
        if choice == "Save" {
            assert_eq!(nodecraft_format::decode(&std::fs::read(source).unwrap()).unwrap().project, expected);
            assert_eq!(calls.get(), 2);
        } else {
            assert_eq!(calls.get(), 1);
        }
    }
}
#[test]
fn cancelled_or_failed_save_never_continues_the_dirty_open() {
    for bad in [None, Some(PathBuf::from("relative-refused.ncraft"))] {
        let dir = Scratch::new(if bad.is_none() { "cancel-save" } else { "failed-save" });
        let target = saved(&dir, "target.ncraft", 46);
        let mut app = dir.app("journal");
        add(&mut app, 47);
        let expected = app.session.document().clone();
        stub(&mut app, vec![Some(target), bad.clone()]);
        let mut h = harness(app);
        settle(&mut h);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
        settle(&mut h);
        h.get_by_label("Save").click();
        settle(&mut h);
        assert_eq!(h.state().session.document(), &expected);
        assert!(h.state().session.file_status().dirty);
        assert_eq!(h.state().notice.is_some(), bad.is_some());
    }
}
#[test]
fn late_picker_after_edits_or_replacement_and_duplicate_requests_never_dispatch() {
    for replace in [false, true] {
        let dir = Scratch::new(if replace { "replaced" } else { "edited" });
        let target = saved(&dir, "target.ncraft", 48);
        let mut app = dir.app("journal");
        let ready = Rc::new(Cell::new(false));
        let gate = ready.clone();
        let calls = Rc::new(Cell::new(0));
        let count = calls.clone();
        app.files.picker = Box::new(move |_| {
            count.set(count.get() + 1);
            let gate = gate.clone();
            let path = target.clone();
            Ok(Box::pin(std::future::poll_fn(move |_| if gate.get() { Poll::Ready(Ok(Some(path.clone()))) } else { Poll::Pending })))
        });
        let mut h = harness(app);
        settle(&mut h);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
        h.step();
        let ctx = h.ctx.clone();
        h.state_mut().begin_file("file.save_as", &ctx);
        assert_eq!(calls.get(), 1);
        if replace {
            let next = dir.app("other-journal");
            h.state_mut().session = next.session;
        } else {
            add(h.state_mut(), 49);
        }
        let expected = h.state().session.document().clone();
        ready.set(true);
        h.step();
        assert_eq!(h.state().session.document(), &expected);
        assert!(h.state().notice.as_deref().unwrap().contains("changed"));
        assert!(h.state().files.pending.is_none());
    }
}
#[test]
fn paths_are_bounded_and_devices_missing_files_and_dangling_aliases_refuse() {
    let dir = Scratch::new("paths");
    assert!(admitted(&dir.0, false).is_err());
    assert!(admitted(&dir.file("missing"), false).is_err());
    assert!(admitted(&dir.file("new.ncraft"), true).is_ok());
    assert!(admitted(Path::new("relative"), true).is_err());
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        use std::os::unix::fs::symlink;
        let alias = dir.file("dangling");
        symlink(dir.file("missing"), &alias).unwrap();
        assert!(admitted(&alias, true).is_err());
        assert!(admitted(&PathBuf::from(OsString::from_vec(vec![b'/', 255])), true).is_err());
    }
}

#[test]
fn actual_palette_choice_opens_the_picker_and_public_command_calls_do_not() {
    let dir = Scratch::new("palette");
    let target = saved(&dir, "chosen.ncraft", 50);
    let mut app = dir.app("journal");
    app.session.dispatch("file.save_as", &json!({"location":dir.file("start.ncraft").to_str().unwrap()})).unwrap();
    let calls = stub(&mut app, vec![Some(target.clone())]);
    let mut h = harness(app);
    settle(&mut h);
    h.state_mut().view.zoom = 0.1;
    h.step();
    let at = egui::pos2(150.0, 600.0);
    h.hover_at(at);
    h.step();
    for _ in 0..2 {
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
    }
    assert!(h.state().palette.is_some(), "raw double-click opens actual palette");
    h.event(egui::Event::Text("file.open".into()));
    settle(&mut h);
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert_eq!(calls.get(), 1);
    assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(target)));
    assert!(h.state_mut().session.dispatch("file.open", &json!({})).is_err());
    assert_eq!(calls.get(), 1);
}
#[test]
fn minimap_held_and_release_owned_state_refuses_file_shortcuts() {
    let dir = Scratch::new("held-map");
    let mut app = dir.app("journal");
    let calls = stub(&mut app, vec![]);
    let mut h = harness(app);
    settle(&mut h);
    h.state_mut().navigation.visible = true;
    let at = crate::navigation::layout(h.state().viewport, true, h.state().theme.tokens()).map.center();
    h.event(egui::Event::PointerMoved(at));
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    assert!(h.state().navigation.pointer_owned);
    for release in [false, true] {
        if release {
            h.input_mut().events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.input_mut().events.push(egui::Event::Key {
            key: egui::Key::O,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        h.step();
        assert_eq!(calls.get(), 0, "held/release={release}");
    }
}
#[test]
fn dirty_confirmation_invalidates_before_discard_after_a_new_edit() {
    let dir = Scratch::new("dirty-stale");
    let target = saved(&dir, "target.ncraft", 51);
    let mut app = dir.app("journal");
    add(&mut app, 52);
    stub(&mut app, vec![Some(target)]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    settle(&mut h);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Save changes before opening?");
    add(h.state_mut(), 53);
    let expected = h.state().session.document().clone();
    h.step();
    assert_eq!(h.state().session.document(), &expected);
    assert!(h.state().files.pending.is_none());
    assert!(h.state().notice.as_deref().unwrap().contains("changed"));
}
#[test]
fn missing_recent_is_retained_until_explicit_menu_removal() {
    let dir = Scratch::new("recent-menu");
    let missing = dir.file("missing-public.ncraft");
    let mut app = dir.app("journal");
    app.files.projects.remember(missing.to_str().unwrap());
    let mut h = harness(app);
    settle(&mut h);
    crate::app::topbar_tests::open_entry(&mut h, "File");
    settle(&mut h);
    h.get_by_label("Open recent").click();
    settle(&mut h);
    h.get_by_label("missing-public.ncraft").click();
    settle(&mut h);
    assert!(h.state().notice.is_some());
    assert!(!h.state().files.menu_open, "choosing a recent project closes the menu");
    assert_eq!(h.state().files.projects.recent().len(), 1);
    crate::app::topbar_tests::open_entry(&mut h, "File");
    settle(&mut h);
    h.get_by_label("Open recent").click();
    settle(&mut h);
    assert!(!h.get_by_label("Clear recent projects").accesskit_node().is_disabled(), "a list to clear");
    h.get_by_label("Remove").click();
    settle(&mut h);
    assert!(h.state().files.projects.recent().is_empty());
    // #1111: with nothing listed, Clear has nothing to do and says so.
    assert!(h.query_by_label("No recent projects").is_some());
    let clear = h.get_by_label("Clear recent projects");
    assert!(clear.accesskit_node().is_disabled(), "an empty list can't be cleared");
    clear.hover();
    for _ in 0..90 {
        h.step();
    }
    assert!(h.query_by_label("There are no recent projects to clear").is_some(), "the disabled button says why");
}

#[test]
fn actual_native_save_error_keeps_dirty_work_and_does_not_open_target() {
    let dir = Scratch::new("native-save-error");
    let target = saved(&dir, "target.ncraft", 54);
    let parent = dir.file("gone-parent");
    std::fs::create_dir(&parent).unwrap();
    let source = parent.join("source.ncraft");
    let mut app = dir.app("journal");
    app.session.dispatch("file.save_as", &json!({"location":source.to_str().unwrap()})).unwrap();
    add(&mut app, 55);
    let expected = app.session.document().clone();
    stub(&mut app, vec![Some(target)]);
    std::fs::remove_file(&source).unwrap();
    std::fs::remove_dir(parent).unwrap();
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    settle(&mut h);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(h.state().session.document(), &expected);
    assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(source)));
    assert!(h.state().session.file_status().dirty);
    assert!(h.state().notice.is_some());
}
#[test]
fn read_only_settings_never_turn_successful_save_into_failed_or_claim_persistence() {
    use nodecraft_engine::settings::{Location, open};
    let dir = Scratch::new("readonly-settings");
    let config = dir.file("config");
    std::fs::create_dir(&config).unwrap();
    let text = "schema_version=99\n[appearance]\ntheme=\"light\"\n";
    std::fs::write(config.join("config.toml"), text).unwrap();
    let (store, _) = open(Location::Dir(config.clone()));
    assert!(store.is_read_only());
    let mut app = dir.app("journal");
    app.store = Some(store);
    let target = dir.file("public.ncraft");
    stub(&mut app, vec![Some(target.clone())]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    settle(&mut h);
    assert!(target.is_file());
    assert!(!h.state().session.file_status().dirty);
    assert!(h.state().notice.as_deref().unwrap().contains("could not be saved"));
    assert_eq!(std::fs::read_to_string(config.join("config.toml")).unwrap(), text);
}
#[test]
fn recovery_modal_owns_file_shortcuts_and_cannot_launch_a_picker() {
    let dir = Scratch::new("recovery-owner");
    {
        let mut app = dir.app("journal");
        add(&mut app, 56);
    }
    let (session, canvas, kept, _) = NodeCraftApp::storage_session(storage::StorageSetup { recovery: dir.file("journal"), locks: None, open: None }).unwrap();
    let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
    app.attach_recovery(dir.file("journal"), kept);
    let calls = stub(&mut app, vec![]);
    let mut h = harness(app);
    settle(&mut h);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Recover unsaved work?");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    settle(&mut h);
    assert_eq!(calls.get(), 0);
    assert!(h.state().files.pending.is_none());
}
#[test]
fn uncommitted_text_draft_is_not_silently_saved_or_replaced() {
    let dir = Scratch::new("draft-owner");
    let mut app = dir.app("journal");
    let card = json!({"canvas": app.canvas, "id": NodeId::from_bytes([3; 16]), "kind": "source.text", "pos": {"x": -160, "y": -110}});
    app.session.dispatch("node.create", &card).unwrap();
    let calls = stub(&mut app, vec![]);
    let mut h = harness(app);
    settle(&mut h);
    let expected = h.state().session.document().clone();
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Text").click();
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text(" public uncommitted draft".into()));
    settle(&mut h);
    assert!(h.state().editors.values().any(EditorState::has_uncommitted));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    settle(&mut h);
    assert_eq!(calls.get(), 0);
    assert_eq!(h.state().session.document(), &expected);
    assert!(h.state().notice.as_deref().unwrap().contains("field edits"));
}

#[test]
fn file_panel_owns_canvas_keys_and_derived_zoom() {
    let dir = Scratch::new("panel-input");
    let mut app = dir.app("journal");
    add(&mut app, 57);
    let mut h = harness(app);
    settle(&mut h);
    crate::app::topbar_tests::open_entry(&mut h, "File");
    settle(&mut h);
    assert!(h.state().files.menu_open);
    let expected = h.state().session.document().clone();
    let view = h.state().view;
    h.input_mut().events.extend([
        egui::Event::Zoom(1.2),
        egui::Event::Key { key: egui::Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND },
        egui::Event::Key { key: egui::Key::Delete, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE },
    ]);
    h.step();
    assert_eq!(h.state().session.document(), &expected);
    assert_eq!(h.state().view, view);
}

#[test]
fn picker_errors_and_panics_leave_the_document_unchanged_and_release_the_slot() {
    for kind in 0..3 {
        let dir = Scratch::new(&format!("picker-error-{kind}"));
        let mut app = dir.app("journal");
        let original = app.session.document().clone();
        app.files.picker = Box::new(move |_| match kind {
            0 => Err("Fixture native picker refused".into()),
            1 => Ok(Box::pin(std::future::ready(Err("Fixture native picker failed".into())))),
            _ => Ok(Box::pin(std::future::poll_fn(|_| panic!("fixture picker panic")))),
        });
        let mut h = harness(app);
        settle(&mut h);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
        settle(&mut h);
        assert_eq!(h.state().session.document(), &original);
        assert!(h.state().files.pending.is_none());
        assert!(h.state().notice.is_some());
        let target = dir.file("after-error.ncraft");
        stub(h.state_mut(), vec![Some(target.clone())]);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
        settle(&mut h);
        assert!(target.is_file());
    }
}
#[test]
fn picker_path_is_admitted_before_the_host_makes_an_owned_copy() {
    let huge = format!("/{}", "é".repeat(2048));
    assert!(selected_path(Path::new(&huge)).is_err());
    assert!(selected_path(Path::new("relative")).is_err());
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        assert!(selected_path(&PathBuf::from(OsString::from_vec(vec![b'/', 255]))).is_err());
    }
}
#[test]
#[ignore = "manual public-safe #407 evidence; injected OS picker, not native OS UI proof"]
fn render_file407_workflow_evidence() {
    let output = PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let dir = Scratch::new("public-evidence");
    let target = saved(&dir, "Public-forest.ncraft", 58);
    let mut app = dir.app("journal");
    add(&mut app, 59);
    stub(&mut app, vec![Some(target)]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    settle(&mut h);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Save changes before opening?");
    h.render().unwrap().save(output.join("dirty-confirmation.png")).unwrap();
    h.get_by_label("Discard").click();
    settle(&mut h);
    crate::app::topbar_tests::open_entry(&mut h, "File");
    settle(&mut h);
    h.get_by_label("Public-forest.ncraft");
    h.render().unwrap().save(output.join("recent-projects.png")).unwrap();
}

#[test]
fn file_chrome_is_separate_from_comments_at_narrow_and_regular_widths() {
    for width in [360.0, 1000.0] {
        let dir = Scratch::new(&format!("chrome-{width}"));
        let mut h = Harness::builder()
            .with_step_dt(1.0 / 60.0)
            .with_max_steps(120)
            .with_size(Vec2::new(width, 700.0))
            .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), dir.app("journal"));
        settle(&mut h);
        // File is the project bar (#1123), clear of Comments.
        let file = h.get_by_label("File").rect();
        assert!(h.state().shell_frame().project.contains_rect(file));
        if let Some(comments) = h.query_by_role_and_label(egui::accesskit::Role::Button, "Comments") {
            assert!(!file.intersects(comments.rect()));
        }
        crate::app::topbar_tests::open_entry(&mut h, "File");
        settle(&mut h);
        assert!(!file.intersects(h.get_by_label("Open… (Ctrl+O)").rect()));
        assert!(h.get_by_label("Open… (Ctrl+O)").rect().top() >= file.bottom(), "the menu opens below File");
        assert!(h.ctx.content_rect().contains_rect(h.get_by_label("Open… (Ctrl+O)").rect()));
    }
}

#[test]
fn correction407_supported_replacement_keeps_picker_slot_and_recents() {
    struct Dropped(Rc<Cell<usize>>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let dir = Scratch::new("replacement407");
    let target = saved(&dir, "stale.ncraft", 61);
    let mut app = dir.app("journal");
    app.files.projects.remember(target.to_str().unwrap());
    let ready = Rc::new(Cell::new(false));
    let gate = ready.clone();
    let dropped = Rc::new(Cell::new(0));
    let drops = dropped.clone();
    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    app.files.picker = Box::new(move |_| {
        count.set(count.get() + 1);
        let gate = gate.clone();
        let path = target.clone();
        let token = Dropped(drops.clone());
        Ok(Box::pin(std::future::poll_fn(move |_| {
            let _keep = &token;
            if gate.get() { Poll::Ready(Ok(Some(path.clone()))) } else { Poll::Pending }
        })))
    });
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    h.step();
    assert_eq!(calls.get(), 1);
    let (session, canvas, _, _) = NodeCraftApp::storage_session(storage::StorageSetup { recovery: dir.file("replacement"), locks: None, open: None }).unwrap();
    h.state_mut().replace_session(session, canvas).unwrap();
    assert_eq!(dropped.get(), 0, "native operation must retain its occupied future");
    assert_eq!(h.state().files.projects.recent().len(), 1);
    let ctx = h.ctx.clone();
    h.state_mut().begin_file("file.open", &ctx);
    assert_eq!(calls.get(), 1);
    let expected = h.state().session.document().clone();
    ready.set(true);
    settle(&mut h);
    assert_eq!(h.state().session.document(), &expected);
    assert!(h.state().notice.as_deref().unwrap().contains("changed"));
    assert_eq!(dropped.get(), 1);
    assert!(h.state().files.pending.is_none());
    h.state_mut().begin_file("file.open", &ctx);
    assert_eq!(calls.get(), 2);
}
#[test]
fn correction407_file_panel_blocks_authoritative_navigation() {
    let dir = Scratch::new("nav-query407");
    let mut h = harness(dir.app("journal"));
    settle(&mut h);
    let ctx = h.ctx.clone();
    assert!(h.state_mut().navigation_enabled(&ctx, "canvas.minimap_toggle", &json!({})).is_ok());
    crate::app::topbar_tests::open_entry(&mut h, "File");
    settle(&mut h);
    assert!(h.state_mut().navigation_enabled(&ctx, "canvas.minimap_toggle", &json!({})).is_err());
    assert!(h.state_mut().dispatch_navigation(&ctx, "canvas.minimap_toggle", &json!({})).is_err());
}
#[test]
fn correction407_file_panel_blocks_actual_navigation_pointer() {
    let dir = Scratch::new("nav-pointer407");
    let mut h = harness(dir.app("journal"));
    h.state_mut().navigation.visible = true;
    settle(&mut h);
    let view = h.state().view;
    let visible = h.state().navigation.visible;
    // #1123: a click outside the File menu closes it and never reaches the canvas.
    for label in ["Fit all", "100%", "Hide map"] {
        crate::app::topbar_tests::open_entry(&mut h, "File");
        settle(&mut h);
        assert!(h.state().files.menu_open);
        h.get_by_label(label).click();
        settle(&mut h);
        assert!(!h.state().files.menu_open, "{label}: the click closed the menu");
        assert_eq!(h.state().navigation.visible, visible);
        assert_eq!(h.state().view, view);
    }
    crate::app::topbar_tests::open_entry(&mut h, "File");
    settle(&mut h);
    let point = crate::navigation::layout(h.state().viewport, true, h.state().theme.tokens()).map.center();
    for pressed in [true, false] {
        h.hover_at(point);
        h.event(egui::Event::PointerButton { pos: point, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
        assert_eq!(h.state().view, view);
        assert!(!h.state().navigation.pointer_owned);
    }
    settle(&mut h);
    if h.state().files.menu_open {
        h.key_press(egui::Key::Escape);
        settle(&mut h);
    }
    assert!(!h.state().files.menu_open);
    let ctx = h.ctx.clone();
    assert!(h.state_mut().navigation_enabled(&ctx, "canvas.minimap_toggle", &json!({})).is_ok());
    h.get_by_label("Hide map").click();
    settle(&mut h);
    assert!(!h.state().navigation.visible);
}

#[test]
fn correction407_pending_completion_and_choice_close_keep_navigation_owned_through_frame() {
    for confirm in [false, true] {
        let dir = Scratch::new(if confirm { "confirm-frame407" } else { "completion-frame407" });
        let mut app = dir.app("journal");
        let gate = Rc::new(Cell::new(false));
        let ready = gate.clone();
        if confirm {
            add(&mut app, 62);
            let target = saved(&dir, "choice.ncraft", 63);
            stub(&mut app, vec![Some(target)]);
        } else {
            app.files.picker = Box::new(move |_| {
                let gate = ready.clone();
                Ok(Box::pin(std::future::poll_fn(move |_| if gate.get() { Poll::Ready(Ok(None)) } else { Poll::Pending })))
            });
        }
        let transitions = Rc::new(Cell::new(0));
        let seen = transitions.clone();
        let mut h = Harness::builder().with_size(Vec2::new(1000.0, 700.0)).with_step_dt(1.0 / 60.0).with_max_steps(120).build_ui_state(
            move |ui, app: &mut NodeCraftApp| {
                let owned_before = app.files.pending.is_some() || app.files.menu_open;
                app.show(ui);
                if owned_before && app.files.pending.is_none() && !app.files.menu_open {
                    assert!(app.file_dialog_frame(ui.ctx()), "a later pass of the same frame keeps canvas ownership");
                    assert!(app.navigation_enabled(ui.ctx(), "canvas.minimap_toggle", &json!({})).is_err());
                    assert!(app.dispatch_navigation(ui.ctx(), "canvas.minimap_toggle", &json!({})).is_err());
                    seen.set(seen.get() + 1);
                }
            },
            app,
        );
        settle(&mut h);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
        settle(&mut h);
        assert!(h.state().files.pending.is_some());
        let ctx = h.ctx.clone();
        assert!(h.state_mut().navigation_enabled(&ctx, "canvas.minimap_toggle", &json!({})).is_err());
        let visible = h.state().navigation.visible;
        let view = h.state().view;
        if confirm {
            h.get_by_label("Cancel").click();
            settle(&mut h);
        } else {
            gate.set(true);
            let pos = h.get_by_label("Show map").rect().center();
            h.input_mut().events.extend([
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
            ]);
            h.step();
        }
        assert!(transitions.get() > 0);
        assert_eq!(h.state().navigation.visible, visible);
        assert_eq!(h.state().view, view);
        settle(&mut h);
        assert!(h.state_mut().navigation_enabled(&ctx, "canvas.minimap_toggle", &json!({})).is_ok());
    }
}

#[test]
fn file_ownership_preserves_every_cards_canvas_origin_and_actual_hit_rect() {
    let dir = Scratch::new("geometry-gate407");
    let mut app = dir.app("journal");
    for (id, x, y) in [(64_u8, 100.0, 0.0), (65, 100.0, 200.0), (66, -250.0, 200.0)] {
        app.session.dispatch("node.create", &json!({"canvas":app.canvas,"id":NodeId::from_bytes([id;16]),"kind":"source.text","pos":{"x":x,"y":y}})).unwrap();
        app.session.dispatch("node.title", &json!({"canvas":app.canvas,"id":NodeId::from_bytes([id;16]),"title":format!("Card {id}")})).unwrap();
    }
    app.files.picker = Box::new(|_| Ok(Box::pin(std::future::pending())));
    let mut h = harness(app);
    settle(&mut h);
    let view = h.state().view;
    let check = |h: &Harness<'_, NodeCraftApp>| {
        assert_eq!(h.state().view, view);
        for id in [64_u8, 65, 66] {
            let expected = h.state().view.rect_to_screen(h.state().viewport.min, h.state().painted[&NodeId::from_bytes([id; 16])]);
            let actual = h.get_by_label(&format!("Node Card {id}")).rect();
            assert!(
                (actual.min - expected.min).length() < 0.01 && (actual.max - expected.max).length() < 0.01,
                "card {id}: actual {actual:?}, expected {expected:?}"
            );
        }
    };
    check(&h);
    crate::app::topbar_tests::open_entry(&mut h, "File");
    settle(&mut h);
    assert!(h.state().files.menu_open);
    check(&h);
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    check(&h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    settle(&mut h);
    assert!(h.state().files.pending.is_some());
    check(&h);
}

#[derive(Default)]
struct HeldSave(std::sync::Mutex<Option<nodecraft_engine::save_runner::SaveJob>>);
impl nodecraft_engine::save_runner::SaveRunner for HeldSave {
    fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
        let mut slot = self.0.lock().unwrap();
        assert!(slot.is_none());
        *slot = Some(job);
        Ok(())
    }
}
impl HeldSave {
    fn run(&self) {
        self.0.lock().unwrap().take().unwrap().run();
    }
}
#[test]
fn native_save_returns_before_disk_work_and_blocks_duplicate_file_actions() {
    let dir = Scratch::new("background-save");
    let mut app = dir.app("journal");
    let path = dir.file("source.ncraft");
    app.session.dispatch("file.save_as", &json!({"location":path.to_str().unwrap()})).unwrap();
    add(&mut app, 81);
    let expected = app.session.document().clone();
    let runner = Arc::new(HeldSave::default());
    app.session.set_save_runner(runner.clone());
    let calls = stub(&mut app, vec![]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    h.step();
    assert!(h.state().session.file_status().saving, "the event frame must not execute the held save");
    assert!(runner.0.lock().unwrap().is_some());
    assert!(h.state().files.owns_input());
    let ctx = h.ctx.clone();
    h.state_mut().begin_file("file.open", &ctx);
    assert_eq!(calls.get(), 0);
    assert_eq!(h.state().session.document(), &expected);
    runner.run();
    h.step();
    settle(&mut h);
    assert!(!h.state().files.owns_input());
    assert!(!h.state().session.file_status().dirty);
    assert_eq!(nodecraft_format::decode(&std::fs::read(path).unwrap()).unwrap().project, expected);
}

#[test]
fn selected_save_as_waits_for_publication_before_recents_and_open_or_failure() {
    for fail in [false, true] {
        let dir = Scratch::new(if fail { "async-fail" } else { "async-open" });
        let target = saved(&dir, "target.ncraft", 82);
        let parent = dir.file("save-parent");
        std::fs::create_dir(&parent).unwrap();
        let source = parent.join("source.ncraft");
        let mut app = dir.app("journal");
        add(&mut app, 83);
        let expected = app.session.document().clone();
        let runner = Arc::new(HeldSave::default());
        app.session.set_save_runner(runner.clone());
        let calls = stub(&mut app, vec![Some(source.clone())]);
        let mut h = harness(app);
        settle(&mut h);
        let stamp = Stamp::capture(h.state());
        h.state_mut().save_then_open(target.clone(), stamp);
        h.step();
        assert!(h.state().session.file_status().saving);
        assert_eq!(h.state().session.document(), &expected);
        assert!(h.state().files.projects.recent().is_empty());
        assert!(!source.exists());
        let ctx = h.ctx.clone();
        h.state_mut().begin_file("file.save_as", &ctx);
        assert_eq!(calls.get(), 1);
        if fail {
            std::fs::remove_dir(&parent).unwrap();
        }
        runner.run();
        h.step();
        if !fail {
            // The published save starts the open on the same held runner (#367).
            assert!(h.state().session.file_status().operation.is_some_and(|op| op.kind == nodecraft_engine::file_cmds::FileOperationKind::Open));
            assert_eq!(h.state().session.document(), &expected, "nothing is replaced until the open finishes");
            runner.run();
        }
        settle(&mut h);
        assert!(!h.state().files.owns_input());
        if fail {
            assert_eq!(h.state().session.document(), &expected);
            assert!(h.state().session.file_status().dirty);
            assert!(h.state().files.projects.recent().is_empty());
            assert!(h.state().notice.is_some());
        } else {
            assert_eq!(nodecraft_format::decode(&std::fs::read(&source).unwrap()).unwrap().project, expected);
            assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(target.clone())));
            assert_eq!(h.state().files.projects.recent(), vec![target.to_str().unwrap(), source.to_str().unwrap()]);
        }
    }
}
#[test]
fn completed_save_cannot_open_after_replacement_and_quit_never_runs_continuation() {
    for quit in [false, true] {
        let dir = Scratch::new(if quit { "async-quit" } else { "async-stale" });
        let target = saved(&dir, "target.ncraft", 84);
        let source = dir.file("source.ncraft");
        let mut app = dir.app("journal");
        app.session.dispatch("file.save_as", &json!({"location":source.to_str().unwrap()})).unwrap();
        add(&mut app, 85);
        let expected = app.session.document().clone();
        let runner = Arc::new(HeldSave::default());
        app.session.set_save_runner(runner.clone());
        let stamp = Stamp::capture(&app);
        app.save_then_open(target, stamp);
        assert!(app.session.file_status().saving);
        runner.run();
        if quit {
            app.close_storage();
            assert_eq!(app.session.document(), &expected);
            assert_eq!(app.session.file_status().location, Some(nodecraft_format::StorageLocation::Path(source)));
            assert!(match std::fs::metadata(dir.file("journal")) {
                Ok(metadata) => metadata.len() == 0,
                Err(error) => error.kind() == std::io::ErrorKind::NotFound,
            });
        } else {
            // A host replacement between frames must not receive the old save's Open.
            let replacement = dir.app("replacement");
            app.session = replacement.session;
            let replaced = app.session.document().clone();
            let mut h = harness(app);
            settle(&mut h);
            assert_eq!(h.state().session.document(), &replaced);
            assert!(!h.state().files.owns_input());
            assert!(h.state().files.projects.recent().is_empty());
        }
    }
}
#[test]
fn inline_save_runner_fallback_completes_without_leaving_a_pending_file_owner() {
    struct Inline;
    impl nodecraft_engine::save_runner::SaveRunner for Inline {
        fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
            Err(job)
        }
    }
    let dir = Scratch::new("inline-save");
    let mut app = dir.app("journal");
    let path = dir.file("inline.ncraft");
    app.session.dispatch("file.save_as", &json!({"location":path.to_str().unwrap()})).unwrap();
    add(&mut app, 86);
    app.session.set_save_runner(Arc::new(Inline));
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    settle(&mut h);
    assert!(!h.state().session.file_status().dirty);
    assert!(!h.state().files.owns_input());
}

fn model_owner_app(dir: &Scratch) -> (NodeCraftApp, NodeId) {
    let mut app = dir.app("model-owner-journal");
    let id = NodeId::from_bytes([157; 16]);
    let params = [("model".into(), Value::Text("openai-images.sunburst".into())), ("prompt".into(), Value::Text("Circle".into()))].into();
    let node = app.session.kinds().get("generation.image").unwrap().instantiate_instance(id, Default::default(), &params).unwrap();
    app.session.dispatch("node.add", &json!({"canvas":app.canvas,"node":node})).unwrap();
    (app, id)
}

#[test]
fn model_and_file_pickers_cannot_acquire_a_second_owner() {
    let dir = Scratch::new("model-file-owner472");
    let (mut app, id) = model_owner_app(&dir);
    let calls = Rc::new(Cell::new(0));
    let observed = calls.clone();
    app.files.picker = Box::new(move |_| {
        observed.set(observed.get() + 1);
        Ok(Box::pin(std::future::pending()))
    });
    let mut h = harness(app);
    settle(&mut h);
    crate::app::topbar_tests::open_entry(&mut h, "File");
    settle(&mut h);
    let revision = h.state().session.revision();
    let canvas = h.state().canvas;
    assert!(h.state_mut().open_model_picker(canvas, vec![id], revision).is_err(), "the actual File menu owns model opening");
    assert!(h.state().model_choice.is_none());
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    h.state_mut().open_model_picker(canvas, vec![id], revision).unwrap();
    settle(&mut h);
    // The model picker owns the frame: the top bar, File with it, isn't offered.
    assert!(h.query_by_label("File").is_none_or(|file| file.accesskit_node().is_disabled()));
    let ctx = h.ctx.clone();
    h.state_mut().begin_file("file.open", &ctx);
    assert_eq!(calls.get(), 0, "model ownership cannot create an OS-picker future");
    assert!(h.state().files.pending.is_none());
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    h.state_mut().begin_file("file.open", &ctx);
    assert_eq!(calls.get(), 1, "the finished model owner permits a later File operation");
    assert!(h.state().files.pending.is_some());
    assert!(h.state_mut().open_model_picker(canvas, vec![id], revision).is_err(), "a parked File future retains its slot");
    assert!(h.state().model_choice.is_none());
}

#[test]
fn file_completion_keeps_model_opening_refused_until_the_next_frame() {
    let dir = Scratch::new("model-file-completion472");
    let (mut app, id) = model_owner_app(&dir);
    app.files.picker = Box::new(|_| Ok(Box::pin(std::future::ready(Ok(None)))));
    let attempted = Rc::new(Cell::new(false));
    let observed = attempted.clone();
    let mut h = Harness::builder().with_size(Vec2::new(1000.0, 700.0)).with_max_steps(120).build_ui_state(
        move |ui, app: &mut NodeCraftApp| {
            let was_pending = app.files.pending.is_some();
            app.show(ui);
            if was_pending && app.files.pending.is_none() && !observed.replace(true) {
                assert!(app.open_model_picker(app.canvas, vec![id], app.session.revision()).is_err(), "completion still owns the current frame");
                assert!(app.model_choice.is_none());
            }
        },
        app,
    );
    settle(&mut h);
    let ctx = h.ctx.clone();
    h.state_mut().begin_file("file.open", &ctx);
    settle(&mut h);
    assert!(attempted.get());
    let canvas = h.state().canvas;
    let revision = h.state().session.revision();
    h.state_mut().open_model_picker(canvas, vec![id], revision).unwrap();
    assert!(h.state().model_choice.is_some());
}

fn bulk_file_app(dir: &Scratch) -> NodeCraftApp {
    let mut app = dir.app("bulk-file-journal");
    let mut ids = std::collections::BTreeSet::new();
    for (byte, text) in [(71_u8, "First retained text"), (72, "Second retained text")] {
        let id = NodeId::from_bytes([byte; 16]);
        let mut node = app.session.kinds().get("source.text").unwrap().descriptor().instantiate(id, &Default::default()).unwrap();
        node.params.insert("text".into(), Value::Text(text.into()));
        app.session.dispatch("node.add", &json!({"canvas":app.canvas,"node":node})).unwrap();
        ids.insert(id);
    }
    app.selection.replace(ids);
    app
}

#[test]
fn bulk_file_menu_and_parked_picker_disable_actual_bulk_reset_controls() {
    let dir = Scratch::new("bulk-file-owner473");
    let mut app = bulk_file_app(&dir);
    app.files.picker = Box::new(|_| Ok(Box::pin(std::future::pending())));
    let mut h = harness(app);
    settle(&mut h);
    let before = h.state().session.document().clone();
    crate::app::topbar_tests::open_entry(&mut h, "File");
    settle(&mut h);
    let reset = h.get_by_role_and_label(egui::accesskit::Role::Window, "Shared parameters").get_by_label("Reset all to default");
    assert!(reset.accesskit_node().is_disabled(), "the File menu owns bulk controls");
    reset.click();
    settle(&mut h);
    assert_eq!(h.state().session.document(), &before);
    assert!(!h.state().files.menu_open, "a click outside the File menu closes it, and does nothing else");
    let ctx = h.ctx.clone();
    h.state_mut().begin_file("file.open", &ctx);
    settle(&mut h);
    assert!(h.state().files.pending.is_some());
    let reset = h.get_by_role_and_label(egui::accesskit::Role::Window, "Shared parameters").get_by_label("Reset all to default");
    assert!(reset.accesskit_node().is_disabled(), "a parked File future owns bulk controls");
    reset.click();
    settle(&mut h);
    assert_eq!(h.state().session.document(), &before);
}

#[test]
fn dirty_bulk_draft_refuses_file_factory_and_remains_recoverable() {
    let dir = Scratch::new("bulk-file-draft473");
    let mut app = bulk_file_app(&dir);
    let calls = Rc::new(Cell::new(0));
    let observed = calls.clone();
    app.files.picker = Box::new(move |_| {
        observed.set(observed.get() + 1);
        Ok(Box::pin(std::future::pending()))
    });
    let mut h = harness(app);
    settle(&mut h);
    let before = h.state().session.document().clone();
    h.get_by_role_and_label(egui::accesskit::Role::Window, "Shared parameters").get_by_label("Edit for all…").click();
    settle(&mut h);
    h.event(egui::Event::Text("Recover this shared draft".into()));
    settle(&mut h);
    let ctx = h.ctx.clone();
    h.state_mut().begin_file("file.open", &ctx);
    assert_eq!(calls.get(), 0, "a bulk draft must not be replaced by file acquisition");
    assert!(h.state().files.pending.is_none());
    assert_eq!(h.state().session.document(), &before);
    assert_eq!(h.get_by_role_and_label(egui::accesskit::Role::MultilineTextInput, "Text").value().as_deref(), Some("Recover this shared draft"));
}

#[test]
fn file_completion_frame_cannot_publish_a_cached_bulk_reset_click() {
    let dir = Scratch::new("bulk-file-completion473");
    let mut app = bulk_file_app(&dir);
    app.files.picker = Box::new(|_| Ok(Box::pin(std::future::ready(Ok(None)))));
    let mut h = harness(app);
    settle(&mut h);
    let before = h.state().session.document().clone();
    let reset = h.get_by_role_and_label(egui::accesskit::Role::Window, "Shared parameters").get_by_label("Reset all to default").rect().center();
    let ctx = h.ctx.clone();
    h.state_mut().begin_file("file.open", &ctx);
    assert!(h.state().files.pending.is_some());
    h.input_mut().events.extend([
        egui::Event::PointerMoved(reset),
        egui::Event::PointerButton { pos: reset, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
        egui::Event::PointerButton { pos: reset, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
    ]);
    h.step();
    assert!(h.state().files.pending.is_none());
    assert_eq!(h.state().session.document(), &before, "completion owns the cached pointer click");
    assert!(h.get_by_role_and_label(egui::accesskit::Role::Window, "Shared parameters").get_by_label("Reset all to default").accesskit_node().is_disabled());
    settle(&mut h);
    h.get_by_role_and_label(egui::accesskit::Role::Window, "Shared parameters").get_by_label("Reset all to default").click();
    settle(&mut h);
    assert_ne!(h.state().session.document(), &before, "a later unowned explicit click remains usable");
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(h.state().session.document(), &before);
}

#[test]
fn storage968_actual_journal_conflict_retains_startup_reason_and_focus_action() {
    let dir = Scratch::new("storage968-lock");
    let owner = dir.app("journal");
    let setup = storage::StorageSetup { recovery: dir.file("journal"), locks: None, open: None };
    let (mut second, _, owns) = NodeCraftApp::from_storage_setup(Default::default(), Some(setup), "unused").unwrap();
    assert!(!owns);
    assert!(second.storage_owner_blocked());
    let startup = second.notice.clone().unwrap();
    assert!(startup.contains("recovery location is already in use"));
    assert!(startup.contains("Another NodeCraft window"));
    let focused = Rc::new(Cell::new(0));
    let count = focused.clone();
    second
        .session
        .register_host_service(nodecraft_engine::storage_window_cmds::SERVICE, move |_| {
            count.set(count.get() + 1);
            Ok(json!({"requested":true}))
        })
        .unwrap();
    let calls = stub(&mut second, vec![]);
    let mut h = harness(second);
    settle(&mut h);
    let ctx = h.ctx.clone();
    h.state_mut().notice = None;
    h.state_mut().begin_file("file.save", &ctx);
    assert_eq!(h.state().notice.as_deref(), Some(startup.as_str()));
    settle(&mut h);
    h.get_by_label("Focus the other window").click();
    settle(&mut h);
    assert_eq!(focused.get(), 1);
    assert_eq!(calls.get(), 0);
    assert!(owner.session.file_status().available);
    assert!(!h.state().session.file_status().available);
}

#[test]
fn storage968_unreadable_project_still_has_storage_and_picker() {
    let dir = Scratch::new("storage968-unreadable");
    let path = dir.file("broken.ncraft");
    std::fs::write(&path, b"not a NodeCraft project").unwrap();
    let setup = storage::StorageSetup { recovery: dir.file("journal"), locks: None, open: Some(path) };
    let (mut app, _, owns) = NodeCraftApp::from_storage_setup(Default::default(), Some(setup), "unused").unwrap();
    assert!(owns);
    assert!(app.session.file_status().available);
    assert!(!app.storage_owner_blocked());
    let calls = stub(&mut app, vec![None]);
    let mut h = harness(app);
    // The startup open runs in the background from the first frame (#367).
    settle(&mut h);
    let notice = h.state().notice.clone().unwrap();
    assert!(
        notice.starts_with("broken.ncraft couldn't be opened: ")
            && notice.ends_with(". The new project is open instead and can be saved.")
            && notice.matches(". ").count() == 1,
        "one cause, one piece of advice: {notice}"
    );
    assert!(h.state().session.file_status().available);
    h.state_mut().notice = None;
    let ctx = h.ctx.clone();
    h.state_mut().begin_file("file.open", &ctx);
    settle(&mut h);
    assert_eq!(calls.get(), 1);
}

#[test]
fn storage968_storage_failure_missing_configuration_and_closed_recovery_have_distinct_reasons() {
    let dir = Scratch::new("storage968-failures");
    let folder = dir.file("not-a-folder");
    std::fs::write(&folder, b"occupied").unwrap();
    let setup = storage::StorageSetup { recovery: folder.join("journal"), locks: None, open: None };
    let (mut failed, _, owns) = NodeCraftApp::from_storage_setup(Default::default(), Some(setup), "unused").unwrap();
    assert!(!owns);
    let startup = failed.notice.clone().unwrap();
    assert!(startup.contains("recovery folder can't be created"));
    assert!(!failed.storage_owner_blocked());
    let ctx = egui::Context::default();
    failed.begin_file("file.open", &ctx);
    assert_eq!(failed.notice.as_deref(), Some(startup.as_str()));
    let (mut missing, _, _) =
        NodeCraftApp::from_storage_setup(Default::default(), None, "No settings folder is available. Restart after fixing access.").unwrap();
    missing.begin_file("file.save_as", &ctx);
    assert_eq!(missing.notice.as_deref(), Some("No settings folder is available. Restart after fixing access."));
    let mut closed = dir.app("closed");
    closed.session.close_recovery(true).unwrap();
    assert!(!closed.session.file_status().available);
    let reason = closed.session.file_status().unavailable_reason.unwrap();
    assert!(reason.contains("Recovery was closed"));
    assert!(reason.contains("reopen NodeCraft"));
    closed.begin_file("file.open", &ctx);
    assert_eq!(closed.notice.as_deref(), Some(reason));
    assert_eq!(closed.session.dispatch("file.save", &json!({})).unwrap_err().message, reason);
    let mut h = harness(closed);
    settle(&mut h);
    // The File menu opened with the reason at its top (the notice says it too), and the entries
    // that need storage are disabled.
    assert!(h.state().files.menu_open);
    assert!(h.query_all_by_label(reason).count() >= 2, "the menu and the notice give the reason");
    for label in ["Open… (Ctrl+O)", "Save (Ctrl+S)", "Save as… (Ctrl+Shift+S)"] {
        assert!(h.get_by_label(label).accesskit_node().is_disabled(), "{label} is disabled without storage");
    }
}

#[test]
fn storage968_replacement_does_not_reuse_an_old_failure_reason() {
    let (mut app, _, _) = NodeCraftApp::from_storage_setup(Default::default(), None, "Old startup reason").unwrap();
    let replacement = nodecraft_engine::Session::new(app.session.document().clone()).unwrap();
    app.replace_session(replacement, app.canvas).unwrap();
    app.begin_file("file.open", &egui::Context::default());
    assert!(!app.notice.as_deref().unwrap().contains("Old startup reason"));
    assert!(app.notice.as_deref().unwrap().contains("not configured"));
}

#[test]
#[ignore = "manual public-safe storage968 before/after evidence"]
fn render_storage968_evidence() {
    let output = PathBuf::from(std::env::var_os("NODECRAFT_STORAGE968_EVIDENCE").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let dir = Scratch::new("storage968-evidence");
    let mut app = dir.app("journal");
    app.session.close_recovery(true).unwrap();
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    settle(&mut h);
    h.run();
    assert!(h.state().files.menu_open, "An unavailable save opens the File menu with its storage guidance");
    h.get_by_label("Open… (Ctrl+O)");
    h.render().unwrap().save(output.join("closed-recovery.png")).unwrap();
}

/// Steps frame time past the progress window's delay while a held operation stays pending.
fn past_progress_delay(h: &mut Harness<'static, NodeCraftApp>) {
    for _ in 0..((progress::SHOW_AFTER * 60.0) as usize + 4) {
        h.step();
    }
}
fn progress_shown(h: &Harness<'static, NodeCraftApp>, title: &str) -> bool {
    h.query_by_role_and_label(egui::accesskit::Role::Dialog, title).is_some()
}

#[test]
fn a_held_open_shows_progress_and_installs_the_project_only_when_it_finishes() {
    let dir = Scratch::new("open367");
    let target = saved(&dir, "target.ncraft", 90);
    let mut app = dir.app("journal");
    app.session.dispatch("file.save_as", &json!({"location":dir.file("initial.ncraft").to_str().unwrap()})).unwrap();
    let before = app.session.document().clone();
    let runner = Arc::new(HeldSave::default());
    app.session.set_save_runner(runner.clone());
    stub(&mut app, vec![Some(target.clone())]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    h.step();
    h.step();
    assert!(runner.0.lock().unwrap().is_some(), "the open runs on the runner, not in the frame");
    assert!(!progress_shown(&h, "Opening project…"), "a short operation doesn't flash the window");
    past_progress_delay(&mut h);
    assert!(progress_shown(&h, "Opening project…"));
    h.get_by_label("Reading and checking the project file…");
    assert_eq!(h.state().session.document(), &before, "nothing is replaced while it reads");
    assert!(h.state().files.projects.recent().iter().all(|path| path != target.to_str().unwrap()));
    runner.run();
    settle(&mut h);
    assert!(!progress_shown(&h, "Opening project…"));
    assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(target.clone())));
    assert!(h.state().session.document().canvases().values().any(|c| c.nodes().contains_key(&NodeId::from_bytes([90; 16]))));
    assert!(h.state().session.document().canvases().contains_key(&h.state().canvas), "the opened project's canvas is shown");
    assert_eq!(h.state().files.projects.recent().first().map(String::as_str), target.to_str());
    assert!(!h.state().files.owns_input());
}

#[test]
fn cancelling_a_held_open_keeps_the_current_project_and_its_file() {
    let dir = Scratch::new("open367-cancel");
    let target = saved(&dir, "target.ncraft", 91);
    let initial = dir.file("initial.ncraft");
    let mut app = dir.app("journal");
    add(&mut app, 92);
    app.session.dispatch("file.save_as", &json!({"location":initial.to_str().unwrap()})).unwrap();
    let before = app.session.document().clone();
    let runner = Arc::new(HeldSave::default());
    app.session.set_save_runner(runner.clone());
    stub(&mut app, vec![Some(target.clone())]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    past_progress_delay(&mut h);
    h.get_by_label("Cancel").click();
    h.step();
    h.step();
    let operation = h.state().session.file_status().operation.unwrap();
    assert!(operation.cancel_requested);
    h.get_by_label("Cancelling… the current step finishes first.");
    runner.run();
    settle(&mut h);
    assert_eq!(h.state().session.document(), &before);
    assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(initial)));
    assert!(!h.state().session.file_status().dirty);
    assert_eq!(h.state().notice.as_deref(), Some("Opening target.ncraft was cancelled; the current project is unchanged."));
    assert!(h.state().files.projects.recent().iter().all(|path| path != target.to_str().unwrap()));
    // The current project still journals and saves.
    add(h.state_mut(), 93);
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
}

#[test]
fn cancelling_a_held_save_leaves_the_previous_file_byte_for_byte() {
    let dir = Scratch::new("save367-cancel");
    let path = dir.file("project.ncraft");
    let mut app = dir.app("journal");
    app.session.dispatch("file.save_as", &json!({"location":path.to_str().unwrap()})).unwrap();
    let on_disk = std::fs::read(&path).unwrap();
    add(&mut app, 94);
    let edited = app.session.document().clone();
    let runner = Arc::new(HeldSave::default());
    app.session.set_save_runner(runner.clone());
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    past_progress_delay(&mut h);
    assert!(progress_shown(&h, "Saving project…"));
    h.get_by_label("Preparing the project's files…");
    h.get_by_label("Cancel").click();
    h.step();
    runner.run();
    settle(&mut h);
    assert!(!progress_shown(&h, "Saving project…"));
    assert_eq!(std::fs::read(&path).unwrap(), on_disk, "the file is unchanged");
    assert_eq!(h.state().session.document(), &edited, "and the edits are still open");
    assert!(h.state().session.file_status().dirty);
    assert!(h.state().notice.as_deref().unwrap().contains("the save was cancelled; the file is unchanged"), "{:?}", h.state().notice);
    // Saving again afterwards writes the edits.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    h.step();
    runner.run();
    settle(&mut h);
    assert!(!h.state().session.file_status().dirty);
    assert_eq!(nodecraft_format::decode(&std::fs::read(&path).unwrap()).unwrap().project, edited);
}

#[test]
fn a_background_open_started_elsewhere_shows_progress_and_its_project() {
    let dir = Scratch::new("open367-external");
    let target = saved(&dir, "target.ncraft", 95);
    let mut app = dir.app("journal");
    let runner = Arc::new(HeldSave::default());
    app.session.set_save_runner(runner.clone());
    let mut h = harness(app);
    settle(&mut h);
    // As the control channel or MCP would: the same command, no dialog involved.
    let opening = h.state_mut().session.dispatch("file.open", &json!({"location":target.to_str().unwrap(),"discard_dirty":true,"background":true})).unwrap();
    assert_eq!(opening["opening"], true);
    past_progress_delay(&mut h);
    assert!(progress_shown(&h, "Opening project…"));
    runner.run();
    settle(&mut h);
    assert!(h.state().session.document().canvases().contains_key(&h.state().canvas));
    assert!(h.state().session.document().canvases().values().any(|c| c.nodes().contains_key(&NodeId::from_bytes([95; 16]))));
}

#[test]
#[ignore = "writes review screenshots to NODECRAFT_REVIEW_EVIDENCE"]
fn render_file367_progress_evidence() {
    let output = PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let dir = Scratch::new("public-evidence367");
    let target = saved(&dir, "Public-forest.ncraft", 96);
    let mut app = dir.app("journal");
    app.session.dispatch("file.save_as", &json!({"location":dir.file("Public-start.ncraft").to_str().unwrap()})).unwrap();
    let runner = Arc::new(HeldSave::default());
    app.session.set_save_runner(runner.clone());
    stub(&mut app, vec![Some(target)]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    past_progress_delay(&mut h);
    h.render().unwrap().save(output.join("opening-progress.png")).unwrap();
    runner.run();
    settle(&mut h);
    add(h.state_mut(), 97);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    past_progress_delay(&mut h);
    h.render().unwrap().save(output.join("saving-progress.png")).unwrap();
    h.get_by_label("Cancel").click();
    h.step();
    h.step();
    h.render().unwrap().save(output.join("saving-cancelling.png")).unwrap();
    runner.run();
    settle(&mut h);
    h.render().unwrap().save(output.join("save-cancelled-notice.png")).unwrap();
}

/// The File menu opens on the screen with no crossing controls at the two window sizes the
/// panels are checked at (#959, #1123).
#[test]
fn file_menu_keeps_its_layout_at_both_sizes() {
    for size in [Vec2::new(1000.0, 700.0), Vec2::new(1600.0, 900.0)] {
        let dir = Scratch::new("layout959");
        let mut app = dir.app("layout");
        app.files.menu_open = true;
        let mut h =
            Harness::builder().with_step_dt(1.0 / 60.0).with_max_steps(120).with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        settle(&mut h);
        h.run();
        crate::app::panel_check::check_menu(&h, crate::app::shell::project_menu::file_popup_id(), &format!("File menu at {size:?}"));
    }
}

/// #1123: the File menu's entries run the same flows as the shortcuts: Open… asks the picker,
/// Save as… asks it to save, and choosing an entry closes the menu.
#[test]
fn file1123_menu_entries_run_the_file_flows() {
    let dir = Scratch::new("menu1123");
    let mut app = dir.app("journal");
    let calls = stub(&mut app, vec![None, None]);
    let mut h = harness(app);
    settle(&mut h);
    for (n, label) in [(1, "Open… (Ctrl+O)"), (2, "Save as… (Ctrl+Shift+S)")] {
        crate::app::topbar_tests::open_entry(&mut h, "File");
        settle(&mut h);
        assert!(h.state().files.menu_open);
        assert!(!h.get_by_label(label).accesskit_node().is_disabled());
        h.get_by_label(label).click();
        settle(&mut h);
        assert_eq!(calls.get(), n, "{label} asked the picker");
        assert!(!h.state().files.menu_open, "{label} closed the menu");
    }
}

/// #1121: the palette's Recent keeps Open project only once its picker opened.
#[test]
fn a_refused_open_from_the_palette_is_not_remembered_as_recent() {
    let dir = Scratch::new("palette-recent-open");
    let mut app = dir.app("journal");
    app.files.picker = Box::new(|_| Err("Fixture native picker refused".into()));
    let mut h = harness(app);
    settle(&mut h);
    let choose_open = |h: &mut Harness<'static, NodeCraftApp>| {
        h.state_mut().palette = Some(Palette::new(Pos2::ZERO, Pos2::new(200.0, 200.0)));
        h.run();
        h.event(egui::Event::Text("Open project".into()));
        h.run();
        h.key_press(egui::Key::Enter);
        settle(h);
        assert!(h.state().palette.is_none());
    };
    choose_open(&mut h);
    assert!(h.state().notice.is_some(), "the refusal is explained");
    assert!(crate::palette::recent(&h.ctx).is_empty(), "a refused Open isn't recent");
    stub(h.state_mut(), vec![None]);
    choose_open(&mut h);
    assert_eq!(crate::palette::recent(&h.ctx), [crate::palette::Target::Command("file.open")]);
}

/// A project picked among files for the canvas waits for a save as the File menu does, and says so; it
/// asks about unsaved work before it is opened.
#[test]
fn a_picked_project_neither_overtakes_a_save_nor_drops_unsaved_work() {
    let dir = Scratch::new("picked-while-saving");
    let target = saved(&dir, "target.ncraft", 71);
    let mut app = dir.app("journal");
    app.session.dispatch("file.save_as", &json!({"location": dir.file("source.ncraft").to_str().unwrap()})).unwrap();
    add(&mut app, 72);
    let runner = Arc::new(HeldSave::default());
    app.session.set_save_runner(runner.clone());
    let mut h = harness(app);
    settle(&mut h);
    let ctx = h.ctx.clone();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    h.step();
    assert!(h.state().session.file_status().saving);
    let project = h.state().session.document().id();
    assert!(h.state_mut().open_picked(&target, &ctx));
    assert_eq!(h.state().notice.as_deref(), Some("Another project is being saved or opened. Choose the file again once that is done."));
    runner.run();
    settle(&mut h);
    assert_eq!(h.state().session.document().id(), project);

    add(h.state_mut(), 73);
    h.run();
    assert!(h.state_mut().open_picked(&target, &ctx));
    h.run();
    assert!(matches!(&h.state().files.pending, Some(Pending { phase: Phase::Confirm(Next::File(path)), .. }) if *path == target));
    assert_eq!(h.state().session.document().id(), project);
}

/// A shader that isn't applied isn't in the project: opening another one must not leave it behind
/// unsaid, and a save says that it isn't in the file.
#[test]
fn unapplied_shader_changes_hold_back_opening_and_are_mentioned_after_saving() {
    let dir = Scratch::new("shader-draft");
    let target = saved(&dir, "target.ncraft", 61);
    let source = dir.file("source.ncraft");
    let mut app = dir.app("journal");
    let shader = NodeId::from_bytes([62; 16]);
    app.session.dispatch("node.create", &json!({"canvas": app.canvas, "id": shader, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 0, "y": 0}})).unwrap();
    let calls = stub(&mut app, vec![Some(source.clone()), Some(target.clone())]);
    let mut h = harness(app);
    settle(&mut h);
    h.state_mut().open_shader_editor(shader);
    h.state_mut().shader_editor.as_mut().unwrap().draft.source.push_str("oops");
    h.state_mut().put_shader_aside();
    let ctx = h.ctx.clone();

    assert!(h.state_mut().begin_file("file.save_as", &ctx), "a shader that doesn't compile yet mustn't hold back a save");
    settle(&mut h);
    assert!(source.is_file());
    assert!(h.state().notice.as_deref().is_some_and(|n| n.contains("aren't applied yet")), "{:?}", h.state().notice);

    assert!(!h.state_mut().begin_file("file.open", &ctx));
    assert_eq!(calls.get(), 1, "no picker opened");
    assert!(h.state().notice.as_deref().is_some_and(|n| n.contains("Apply or revert")), "{:?}", h.state().notice);
    // It says so beside the card it is about, once it knows its own height.
    h.run_steps(8);
    h.query_all_by_label("Show shader").next().unwrap().click();
    settle(&mut h);
    assert!(h.state().shader_editor.as_ref().is_some_and(|editor| editor.node == shader && editor.draft.source.contains("oops")));
    crate::app::tests::click_shown(&mut h, egui::accesskit::Role::Button, "Revert");
    settle(&mut h);
    assert!(h.state_mut().begin_file("file.open", &ctx));
    settle(&mut h);
    assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(target)));
}

/// Another surface can open a project while the shader editor is up. What was typed belongs to the
/// project it was typed in, even when the other one has a card with the same id.
#[test]
fn a_shader_draft_stays_with_its_project_when_another_is_opened_under_the_editor() {
    let dir = Scratch::new("shader-project");
    let shader = NodeId::from_bytes([63; 16]);
    // Two projects whose canvas and card have the same ids.
    let paths = [98, 99].map(|id| {
        let canvas = CanvasId::from_bytes([1; 16]);
        let node = nodecraft_nodes::Registry::builtins().unwrap().get(nodecraft_nodes::shader::ID).unwrap().instantiate_instance(
            shader,
            Default::default(),
            &Default::default(),
        );
        let mut project = Project::new(ProjectId::from_bytes([id; 16]), "Shader drafts").unwrap();
        Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
        Change::AddNode { canvas, node: node.unwrap() }.apply(&mut project).unwrap();
        let path = dir.file(&format!("project-{id}.ncraft"));
        let snapshot = nodecraft_format::Snapshot { project, assets: Default::default(), epoch: 0 };
        std::fs::write(&path, nodecraft_format::encode(&snapshot).unwrap()).unwrap();
        path
    });
    let open = |h: &mut Harness<'static, NodeCraftApp>, path: &PathBuf| {
        h.state_mut().session.dispatch("file.open", &json!({"location": path.to_str().unwrap(), "discard_dirty": true})).unwrap();
        settle(h);
    };
    let mut h = harness(dir.app("journal"));
    settle(&mut h);
    open(&mut h, &paths[0]);
    let first = h.state().session.document().id();
    h.state_mut().open_shader_editor(shader);
    h.state_mut().shader_editor.as_mut().unwrap().draft.source.push_str("oops");
    settle(&mut h);

    open(&mut h, &paths[1]);
    assert_ne!(h.state().session.document().id(), first);
    assert!(h.state().shader_editor.is_none(), "it was the other project's card");
    assert_eq!(h.state().unapplied_shader(), None);
    h.state_mut().open_shader_editor(shader);
    assert!(!h.state().shader_editor.as_ref().unwrap().draft.source.contains("oops"));
    settle(&mut h);

    open(&mut h, &paths[0]);
    h.state_mut().open_shader_editor(shader);
    assert!(h.state().shader_editor.as_ref().unwrap().draft.source.contains("oops"), "it is back with its project");
}

/// A saved project with an edit of its own, whose file something else has since replaced.
fn changed_on_disk(dir: &Scratch, outcomes: Vec<Option<PathBuf>>) -> (Harness<'static, NodeCraftApp>, PathBuf, Vec<u8>) {
    let theirs = std::fs::read(saved(dir, "theirs.ncraft", 60)).unwrap();
    let file = dir.file("a.ncraft");
    let mut app = dir.app("journal");
    stub(&mut app, outcomes);
    app.session.dispatch("file.save_as", &json!({"location":file.to_str().unwrap()})).unwrap();
    add(&mut app, 61);
    std::fs::write(&file, &theirs).unwrap();
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    settle(&mut h);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "a.ncraft changed on disk");
    assert_eq!(std::fs::read(&file).unwrap(), theirs, "nothing is written before the answer");
    (h, file, theirs)
}
fn holds(app: &NodeCraftApp, n: u8) -> bool {
    app.session.document().canvases().values().any(|c| c.nodes().contains_key(&NodeId::from_bytes([n; 16])))
}
/// documents-1: ⌘S over a file something else changed asks, and each answer does what it says.
#[test]
fn saving_over_a_file_changed_on_disk_asks_what_to_do() {
    for choice in ["Save a copy…", "Save anyway", "Reload", "Cancel"] {
        let dir = Scratch::new("changed");
        let copy = dir.file("copy.ncraft");
        let (mut h, file, theirs) = changed_on_disk(&dir, vec![Some(copy.clone())]);
        assert!(h.query_by_label_contains("It was last written on").is_some(), "with the file's date");
        crate::app::panel_check::check_answers(&h, "Save a copy…", &["Cancel", "Save anyway"], "Reload");
        h.get_by_label(choice).click();
        settle(&mut h);
        settle(&mut h);
        assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "a.ncraft changed on disk").is_none());
        let location = h.state().session.file_status().location;
        let dirty = h.state().session.file_status().dirty;
        let expected = match choice {
            "Save a copy…" => {
                assert!(copy.is_file());
                (true, false, copy)
            }
            "Save anyway" => {
                assert_ne!(std::fs::read(&file).unwrap(), theirs);
                (true, false, file.clone())
            }
            "Reload" => {
                assert!(holds(h.state(), 60), "the other version is open: {:?}", h.state().notice);
                (false, false, file.clone())
            }
            _ => (true, true, file.clone()),
        };
        assert_eq!((holds(h.state(), 61), dirty, location), (expected.0, expected.1, Some(nodecraft_format::StorageLocation::Path(expected.2))), "{choice}");
        if choice != "Save anyway" {
            assert_eq!(std::fs::read(&file).unwrap(), theirs, "{choice} leaves the other version alone");
        }
    }
}
/// Both ways to save out of the question say, as any save does, that a shader's changes aren't in
/// the file.
#[test]
fn saving_out_of_a_changed_file_question_mentions_unapplied_shader_changes() {
    for choice in ["Save a copy…", "Save anyway"] {
        let dir = Scratch::new("changed-shader");
        let (mut h, _, _) = changed_on_disk(&dir, vec![Some(dir.file("copy.ncraft"))]);
        let shader = NodeId::from_bytes([62; 16]);
        let app = h.state_mut();
        app.session
            .dispatch("node.create", &json!({"canvas": app.canvas, "id": shader, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 0, "y": 0}}))
            .unwrap();
        app.open_shader_editor(shader);
        app.shader_editor.as_mut().unwrap().draft.source.push_str("oops");
        app.put_shader_aside();
        settle(&mut h);
        h.get_by_label(choice).click();
        settle(&mut h);
        settle(&mut h);
        assert!(!h.state().session.file_status().dirty, "{choice} saved: {:?}", h.state().notice);
        assert!(h.state().notice.as_deref().is_some_and(|n| n.contains("aren't applied yet")), "{choice}: {:?}", h.state().notice);
        assert_eq!(h.state().unapplied_shader().map(|(_, node)| node), Some(shader), "{choice} keeps what was typed");
    }
}
/// Reload discards the project's unsaved changes, which it says, and not what is typed in a panel as well.
#[test]
fn reloading_a_changed_file_waits_for_what_is_being_filled_in() {
    let dir = Scratch::new("changed-draft");
    let (mut h, _, _) = changed_on_disk(&dir, vec![]);
    crate::app::publish_technique::tests::fill_in(h.state_mut(), "Tides");
    h.get_by_label("Reload").click();
    settle(&mut h);
    assert!(holds(h.state(), 61) && h.state().publishing.is_some(), "nothing is lost");
    assert_eq!(h.state().notice.as_deref(), Some("A Technique you are filling in isn't published yet. Publish or cancel it first."));
}
/// Enter takes the answer that loses nothing; Escape saves nothing and keeps the edits.
#[test]
fn enter_saves_a_copy_and_escape_leaves_a_changed_file_question() {
    for key in [egui::Key::Enter, egui::Key::Escape] {
        let dir = Scratch::new("changed-keys");
        let copy = dir.file("copy.ncraft");
        let (mut h, file, theirs) = changed_on_disk(&dir, vec![Some(copy.clone())]);
        h.key_press(key);
        settle(&mut h);
        settle(&mut h);
        assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "a.ncraft changed on disk").is_none());
        assert_eq!(copy.is_file(), key == egui::Key::Enter);
        assert_eq!(h.state().session.file_status().dirty, key == egui::Key::Escape);
        assert!(holds(h.state(), 61));
        assert_eq!(std::fs::read(&file).unwrap(), theirs);
    }
}
/// An edit that arrives while the question is open (a colleague's, in a shared project) doesn't
/// take it away: the answer is about the project as it is then.
#[test]
fn edits_that_arrive_while_a_changed_file_is_asked_about_keep_the_question() {
    let dir = Scratch::new("changed-shared");
    let (mut h, file, theirs) = changed_on_disk(&dir, Vec::new());
    assert!(h.query_by_label_contains("those made since this question opened").is_none());
    for n in [70, 71] {
        let node = nodecraft_graph::Node::new(NodeId::from_bytes([n; 16]), "source.text");
        let canvas = h.state().canvas;
        h.state_mut().session.apply_remote(nodecraft_graph::Changeset::new(vec![nodecraft_graph::Change::AddNode { canvas, node }])).unwrap();
        settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Dialog, "a.ncraft changed on disk");
        assert!(h.query_by_label_contains("those made since this question opened included").is_some(), "Reload would lose them");
        assert_eq!(std::fs::read(&file).unwrap(), theirs);
    }
    h.get_by_label("Save anyway").click();
    settle(&mut h);
    settle(&mut h);
    let written = nodecraft_format::decode(&std::fs::read(&file).unwrap()).unwrap().project;
    let nodes = written.canvases().values().flat_map(|canvas| canvas.nodes().keys()).copied().collect::<Vec<_>>();
    assert!([61, 70, 71].iter().all(|n| nodes.contains(&NodeId::from_bytes([*n; 16]))), "{:?}", h.state().notice);
    assert!(!h.state().session.file_status().dirty);
}
/// Save a copy while colleagues keep editing: the copy holds what they added while its place was
/// being picked. Another project opened meanwhile isn't saved there.
#[test]
fn a_copy_is_saved_though_edits_arrive_while_its_place_is_picked() {
    for replaced in [false, true] {
        let dir = Scratch::new("changed-picking");
        let target = saved(&dir, "target.ncraft", 62);
        let copy = dir.file("copy.ncraft");
        let (mut h, file, theirs) = changed_on_disk(&dir, Vec::new());
        let ready = Rc::new(Cell::new(false));
        let (gate, path) = (ready.clone(), copy.clone());
        h.state_mut().files.picker = Box::new(move |_| {
            let (gate, path) = (gate.clone(), path.clone());
            Ok(Box::pin(std::future::poll_fn(move |_| if gate.get() { Poll::Ready(Ok(Some(path.clone()))) } else { Poll::Pending })))
        });
        h.get_by_label("Save a copy…").click();
        settle(&mut h);
        assert!(h.state().files.pending.as_ref().is_some_and(|pending| matches!(pending.phase, Phase::Picking { .. })));
        if replaced {
            h.state_mut().session.dispatch("file.open", &json!({"location": target.to_str().unwrap(), "discard_dirty": true})).unwrap();
        } else {
            for n in [70, 71] {
                let node = nodecraft_graph::Node::new(NodeId::from_bytes([n; 16]), "source.text");
                let canvas = h.state().canvas;
                h.state_mut().session.apply_remote(nodecraft_graph::Changeset::new(vec![nodecraft_graph::Change::AddNode { canvas, node }])).unwrap();
                h.step();
            }
        }
        ready.set(true);
        settle(&mut h);
        settle(&mut h);
        assert_eq!(copy.is_file(), !replaced, "{:?}", h.state().notice);
        assert_eq!(std::fs::read(&file).unwrap(), theirs);
        if replaced {
            assert!(h.state().notice.as_deref().unwrap().contains("nothing was saved"), "{:?}", h.state().notice);
        } else {
            let written = nodecraft_format::decode(&std::fs::read(&copy).unwrap()).unwrap().project;
            let nodes = written.canvases().values().flat_map(|canvas| canvas.nodes().keys()).copied().collect::<Vec<_>>();
            assert!([61, 70, 71].iter().all(|n| nodes.contains(&NodeId::from_bytes([*n; 16]))));
            assert!(!h.state().session.file_status().dirty);
            assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(copy)));
        }
    }
}
/// Another project opened from elsewhere meanwhile isn't the one that was asked about.
#[test]
fn a_changed_file_question_goes_with_its_project() {
    let dir = Scratch::new("changed-replaced");
    let target = saved(&dir, "target.ncraft", 62);
    let bytes = std::fs::read(&target).unwrap();
    let (mut h, file, theirs) = changed_on_disk(&dir, Vec::new());
    h.state_mut().session.dispatch("file.open", &json!({"location": target.to_str().unwrap(), "discard_dirty": true})).unwrap();
    settle(&mut h);
    settle(&mut h);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "a.ncraft changed on disk").is_none());
    assert!(h.state().notice.as_deref().unwrap().contains("nothing was saved"), "{:?}", h.state().notice);
    assert_eq!((std::fs::read(&file).unwrap(), std::fs::read(&target).unwrap()), (theirs, bytes));
}
/// "Save changes before opening?" → Save meets the same question, and the open still follows.
#[test]
fn saving_before_an_open_asks_about_a_changed_file_and_then_opens() {
    let dir = Scratch::new("changed-open");
    let target = saved(&dir, "target.ncraft", 62);
    let copy = dir.file("copy.ncraft");
    let (mut h, file, theirs) = changed_on_disk(&dir, vec![Some(target.clone()), Some(copy.clone())]);
    h.get_by_label("Cancel").click();
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
    settle(&mut h);
    h.get_by_label("Save").click();
    settle(&mut h);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "a.ncraft changed on disk");
    h.get_by_label("Save a copy…").click();
    settle(&mut h);
    settle(&mut h);
    settle(&mut h);
    assert!(copy.is_file());
    assert_eq!(std::fs::read(&file).unwrap(), theirs);
    assert_eq!(h.state().session.file_status().location, Some(nodecraft_format::StorageLocation::Path(target)));
    assert!(holds(h.state(), 62));
}
#[test]
#[ignore = "writes review screenshots to NODECRAFT_REVIEW_EVIDENCE"]
fn render_changed_on_disk_evidence() {
    let output = PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let dir = Scratch::new("changed-evidence");
    let (h, _, _) = changed_on_disk(&dir, Vec::new());
    let mut shot = Harness::builder().wgpu().with_size(Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), h.into_state());
    crate::theme::apply(&shot.ctx, crate::theme::ThemeKind::Dark);
    for _ in 0..4 {
        shot.step();
    }
    shot.render().unwrap().save(output.join("save-changed-on-disk.png")).unwrap();
}

/// Whether the project is one a first start shows, with nothing to undo.
fn is_new(app: &NodeCraftApp) -> bool {
    let starter = nodecraft_engine::starter::project(app.session.document().id()).unwrap().0;
    app.session.document() == &starter
        && app.session.file_status().location.is_none()
        && !app.session.can_undo()
        && app.canvas == *starter.canvases().keys().next().unwrap()
}

/// New project (#1226) from its key, the menu and the palette: a saved project goes without a
/// question, and the new one shows as at a first start.
#[test]
fn a_new_project_takes_a_saved_ones_place_from_every_way_in() {
    for way in ["key", "menu", "palette", "sheet"] {
        let dir = Scratch::new(&format!("new-{way}"));
        let file = dir.file("first.ncraft");
        let mut app = dir.app("journal");
        add(&mut app, 41);
        let calls = stub(&mut app, vec![]);
        app.session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap()})).unwrap();
        if way == "sheet" {
            let sheet = CanvasId::from_bytes([0x53; 16]);
            app.session.dispatch("sheet.create", &json!({"canvas": sheet, "title": "Mugs"})).unwrap();
            app.session.dispatch("file.save", &json!({})).unwrap();
            app.open_canvas(sheet);
        }
        let id = app.session.document().id();
        app.selection.only(NodeId::from_bytes([41; 16]));
        let mut h = harness(app);
        settle(&mut h);
        match way {
            "menu" => {
                crate::app::topbar_tests::open_entry(&mut h, "File");
                settle(&mut h);
                let (new, open) = (h.get_by_label("New project (Ctrl+N)").rect(), h.get_by_label("Open… (Ctrl+O)").rect());
                assert!(new.bottom() <= open.top(), "first in the menu");
                h.get_by_label("New project (Ctrl+N)").click();
            }
            "palette" => {
                h.state_mut().palette = Some(Palette::new(Pos2::ZERO, Pos2::new(200.0, 200.0)));
                h.run();
                h.event(egui::Event::Text("new project".into()));
                h.run();
                h.key_press(egui::Key::Enter);
            }
            _ => h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N),
        }
        settle(&mut h);
        let app = h.state();
        assert!(is_new(app), "{way}: {:?}", app.notice);
        assert_ne!(app.session.document().id(), id, "{way}");
        assert!(app.selection.is_empty() && app.notice.is_none() && app.files.pending.is_none(), "{way}: {:?}", app.notice);
        assert_eq!(calls.get(), 0);
        assert_eq!(app.files.projects.recent(), vec![file.to_str().unwrap()], "the one before is easy to go back to");
        if way == "palette" {
            assert_eq!(crate::palette::recent(&h.ctx), [crate::palette::Target::Command("file.new")]);
        }
    }
}

/// The settings are the window's, not the project's: with another project in it the panel stays open and
/// says the same, what was changed a moment before is used and saved, and nothing is asked about it.
#[test]
fn another_project_leaves_the_settings_and_their_panel_as_they_are() {
    use nodecraft_engine::settings::{Location, open as open_settings};
    for key in [egui::Key::N, egui::Key::O] {
        let dir = Scratch::new("settings");
        let file = saved(&dir, "other.ncraft", 46);
        let mut app = dir.app("journal");
        app.store = Some(open_settings(Location::Dir(dir.file("config"))).0);
        let calls = stub(&mut app, if key == egui::Key::O { vec![Some(file.clone())] } else { vec![] });
        if key == egui::Key::O {
            app.session.dispatch("file.save_as", &json!({"location": dir.file("first.ncraft").to_str().unwrap()})).unwrap();
        }
        let mut h = harness(app);
        settle(&mut h);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Comma);
        settle(&mut h);
        let app = h.state_mut();
        let before = app.session.document().clone();
        app.session.dispatch("settings.set", &json!({"name": "canvas.zoom_speed", "value": 2.0})).unwrap();
        app.session.dispatch("settings.set", &json!({"name": "appearance.theme", "value": "light"})).unwrap();
        assert!(app.session.document() == &before && !app.session.can_undo(), "a setting is no change to the project");
        h.key_press_modifiers(egui::Modifiers::COMMAND, key);
        settle(&mut h);
        let app = h.state();
        assert_ne!(app.session.document(), &before, "{key:?}: {:?}", app.notice);
        assert!(app.settings.open && app.files.pending.is_none(), "{key:?}");
        assert_eq!((app.canvas_prefs.zoom_speed(), app.theme), (2.0, crate::theme::ThemeKind::Light), "{key:?}");
        for name in ["Reset theme", "Reset zoom speed"] {
            h.get_by_label(name);
        }
        // The panel goes on working, with the new project's session.
        h.get_by_label("Raise zoom speed").click();
        settle(&mut h);
        assert_eq!(h.state().canvas_prefs.zoom_speed(), 2.25);
        h.state_mut().store.as_mut().unwrap().flush().unwrap();
        let kept = open_settings(Location::Dir(dir.file("config"))).0;
        let kept = kept.get();
        assert_eq!((kept.canvas.zoom_speed(), kept.appearance.theme), (2.25, nodecraft_engine::settings::Theme::Light), "{key:?}");
        let recent = if calls.get() == 1 { vec![file.clone(), dir.file("first.ncraft")] } else { vec![] };
        let recent: Vec<_> = recent.iter().map(|path| path.to_str().unwrap()).collect();
        assert_eq!(kept.projects.recent, recent, "{key:?}");
    }
}

/// While something is asked its answer comes first: the key of Settings opens nothing below it.
#[test]
fn the_key_of_settings_waits_while_a_question_is_open() {
    let dir = Scratch::new("settings-question");
    let mut app = dir.app("journal");
    add(&mut app, 47);
    stub(&mut app, vec![]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Comma);
    settle(&mut h);
    assert!(!h.state().settings.open && h.state().files.pending.is_some());
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Comma);
    settle(&mut h);
    assert!(h.state().settings.open && h.state().files.pending.is_none());
}

#[test]
fn unsaved_changes_are_asked_about_before_a_new_project() {
    for choice in ["Cancel", "Escape", "Discard", "Save"] {
        let dir = Scratch::new(&format!("new-dirty-{choice}"));
        let source = dir.file("source.ncraft");
        let mut app = dir.app("journal");
        add(&mut app, 45);
        let expected = app.session.document().clone();
        stub(&mut app, if choice == "Save" { vec![Some(source.clone())] } else { vec![] });
        let mut h = harness(app);
        settle(&mut h);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
        settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Save changes before starting a new project?");
        crate::app::panel_check::check_answers(&h, "Save", &["Cancel"], "Discard");
        if choice == "Escape" {
            h.key_press(egui::Key::Escape);
        } else {
            h.get_by_label(choice).click();
        }
        settle(&mut h);
        assert!(h.state().files.pending.is_none(), "{choice}");
        if matches!(choice, "Cancel" | "Escape") {
            assert_eq!(h.state().session.document(), &expected);
        } else {
            assert!(is_new(h.state()), "{choice}: {:?}", h.state().notice);
        }
        assert_eq!(source.exists(), choice == "Save");
        if choice == "Save" {
            assert_eq!(nodecraft_format::decode(&std::fs::read(source).unwrap()).unwrap().project, expected);
        }
    }
}

/// A result or a colleague's edit that comes in while the question is up stays in the question.
#[test]
fn the_question_before_a_new_project_goes_on_about_the_project_as_it_is_now() {
    let dir = Scratch::new("new-edited");
    let source = dir.file("source.ncraft");
    let mut app = dir.app("journal");
    add(&mut app, 45);
    stub(&mut app, vec![Some(source.clone())]);
    let mut h = harness(app);
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    settle(&mut h);
    add(h.state_mut(), 46);
    settle(&mut h);
    h.get_by_label_contains("those made since this question opened included");
    let expected = h.state().session.document().clone();
    h.get_by_label("Save").click();
    settle(&mut h);
    assert!(is_new(h.state()), "{:?}", h.state().notice);
    assert_eq!(nodecraft_format::decode(&std::fs::read(source).unwrap()).unwrap().project, expected);
}

/// What would hold back an open holds back a new project too, and a cancelled save starts none.
#[test]
fn a_new_project_waits_for_field_edits_and_for_a_save_that_worked() {
    let dir = Scratch::new("new-held-back");
    let mut app = dir.app("journal");
    add_text_card(&mut app);
    stub(&mut app, vec![None]);
    let expected = app.session.document().clone();
    let mut h = harness(app);
    settle(&mut h);
    h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Text").click();
    settle(&mut h);
    h.event(egui::Event::Text("not yet on the card ".into()));
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    settle(&mut h);
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.contains("before starting a new project")), "{:?}", h.state().notice);
    assert!(h.state().files.pending.is_none());
    h.state_mut().editors.clear();
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    settle(&mut h);
    h.get_by_label("Save").click();
    settle(&mut h);
    assert_eq!(h.state().session.document(), &expected, "no place was picked, so nothing went");
}

/// A new window nobody touched is nothing to ask about, and stays an ordinary start.
#[test]
fn a_new_project_over_an_untouched_one_asks_nothing() {
    let dir = Scratch::new("new-sample");
    let mut h = harness(dir.app("journal"));
    settle(&mut h);
    let id = h.state().session.document().id();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    settle(&mut h);
    assert!(is_new(h.state()) && h.state().session.document().id() != id);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_new_project() {
    use crate::app::appearance::look_tests::{save_both, shell};
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(PathBuf::from) else { return };
    for (size, percent, at) in [(Vec2::new(1280.0, 800.0), 100, ""), (Vec2::new(640.0, 400.0), 100, "-small"), (Vec2::new(640.0, 400.0), 200, "-small-200")] {
        let dir = Scratch::new(&format!("new-pictures{at}"));
        let mut app = dir.app("journal");
        for (n, x, text) in [(45, -160.0, "A quiet forest at dawn, soft light through the trees."), (46, 220.0, "A river below it, still and dark.")] {
            let (canvas, id) = (app.canvas, NodeId::from_bytes([n; 16]));
            let create = json!({"canvas": canvas, "id": id, "kind": "source.text", "pos": {"x": x, "y": -110.0}});
            app.session.dispatch("node.create", &create).unwrap();
            let words = json!({"canvas": canvas, "id": id, "name": "text", "value": {"type": "text", "value": text}});
            app.session.dispatch("node.param_set", &words).unwrap();
        }
        let mut h = shell(app, size, crate::theme::ThemeKind::Dark);
        h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
        h.run_steps(8);
        // The cards stand beside the menu, or out of sight where that takes up the whole window.
        h.state_mut().view.pan += if at.is_empty() { Vec2::new(60.0, 0.0) } else { Vec2::new(0.0, 4000.0) };
        h.run_steps(4);
        crate::app::topbar_tests::open_entry(&mut h, "File");
        h.run_steps(8);
        save_both(&mut h, &folder, &format!("new-project-menu{at}"));
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
        h.run_steps(8);
        save_both(&mut h, &folder, &format!("new-project-question{at}"));
        // As it says it with jobs under way in a project that is shared.
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        let mut before = h.state().before_new(true);
        (before.left, before.shared) = (nodecraft_engine::run_host::LeftFor { jobs: 2, held: 1 }, Some(true));
        let mut most = Harness::builder().with_size(size / (percent as f32 / 100.0)).with_pixels_per_point(2.0).wgpu().build_ui_state(
            move |ui, app: &mut NodeCraftApp| {
                crate::theme::apply(ui.ctx(), app.theme);
                app.ask_before_new(ui.ctx(), &before, true, true);
            },
            h.into_state(),
        );
        most.run_steps(8);
        most.render().unwrap().save(folder.join(format!("new-project-question-all{at}.png"))).unwrap();
    }
}

/// One turn of a window that isn't drawn (minimised or covered): only the app's logic runs.
fn out_of_sight(h: &mut Harness<'static, NodeCraftApp>) {
    let ctx = h.ctx.clone();
    let input = egui::RawInput { focused: false, ..Default::default() };
    let _ = ctx.run_logic(&input, |ctx| eframe::App::logic(h.state_mut(), ctx, &mut eframe::Frame::_new_kittest()));
}
/// Every notice of the stack that says something about a save or an open, by its kind.
fn told(h: &Harness<'static, NodeCraftApp>) -> Vec<(NoticeKind, String)> {
    h.state().notices.visible().map(|notice| (notice.kind, notice.text.clone())).collect()
}

/// A change that lands right behind a finished save, before the window has heard of it (a request
/// from the control channel does), doesn't hide how the save went, nor make a warning of it.
#[test]
fn a_change_right_behind_a_save_leaves_its_outcome_as_it_was() {
    for (then_open, fail) in [(false, false), (false, true), (true, false), (true, true)] {
        let dir = Scratch::new("changed-behind");
        let target = saved(&dir, "target.ncraft", 100);
        let parent = dir.file("parent");
        std::fs::create_dir(&parent).unwrap();
        let file = parent.join("source.ncraft");
        let mut app = dir.app("journal");
        add(&mut app, 101);
        let runner = Arc::new(HeldSave::default());
        app.session.set_save_runner(runner.clone());
        stub(&mut app, vec![Some(file.clone())]);
        let mut h = harness(app);
        settle(&mut h);
        let ctx = h.ctx.clone();
        if then_open {
            let stamp = Stamp::capture(h.state());
            h.state_mut().save_then_open(target.clone(), stamp);
        } else {
            h.state_mut().begin_file("file.save_as", &ctx);
        }
        h.step();
        assert!(h.state().session.file_status().saving);
        if fail {
            std::fs::remove_dir(&parent).unwrap();
        }
        runner.run();
        h.state_mut().session.settle_finished();
        add(h.state_mut(), 102);
        settle(&mut h);

        let told = told(&h);
        let recent = h.state().files.projects.recent();
        assert!(!h.state().files.owns_input() && holds(h.state(), 101) && holds(h.state(), 102), "nothing is lost");
        if fail {
            assert!(matches!(told.as_slice(), [(NoticeKind::Error, text)] if !text.contains("changed")), "why it failed, once: {told:?}");
            assert!(recent.is_empty(), "{recent:?}");
        } else {
            let expected = then_open.then(|| (NoticeKind::Warning, "The project was saved, then changed again. Open the project again.".to_owned()));
            assert_eq!(told, expected.into_iter().collect::<Vec<_>>());
            assert_eq!(recent, vec![file.to_str().unwrap()], "it is saved there all the same");
            assert!(h.state().session.file_status().dirty);
        }
    }
}

/// What is typed meanwhile doesn't end the wait for a save: how it went is still told, and once.
#[test]
fn a_draft_while_saving_leaves_the_save_to_say_how_it_went() {
    for fail in [false, true] {
        let dir = Scratch::new("draft-while-saving");
        let parent = dir.file("parent");
        std::fs::create_dir(&parent).unwrap();
        let file = parent.join("source.ncraft");
        let mut app = dir.app("journal");
        add_text_card(&mut app);
        let runner = Arc::new(HeldSave::default());
        app.session.set_save_runner(runner.clone());
        let mut h = harness(app);
        settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Text").click();
        settle(&mut h);
        h.event(egui::Event::Text(" typed meanwhile".into()));
        settle(&mut h);
        assert!(h.state().editors.values().any(EditorState::has_uncommitted));
        let stamp = Stamp::capture(h.state());
        h.state_mut().start_file_save(Some(file.clone()), None, stamp, false);
        h.run_steps(3);
        assert!(h.state().files.owns_input() && told(&h).is_empty(), "still saving: {:?}", told(&h));
        if fail {
            std::fs::remove_dir(&parent).unwrap();
        }
        runner.run();
        settle(&mut h);
        assert!(!h.state().files.owns_input());
        assert_eq!(told(&h).iter().map(|(kind, _)| *kind).collect::<Vec<_>>(), if fail { vec![NoticeKind::Error] } else { vec![] }, "{:?}", told(&h));
        assert_eq!(h.state().files.projects.recent().len(), usize::from(!fail));
    }
}

/// Opening a project ends without a drawn frame, too, whoever asked for it.
#[test]
fn an_open_that_ends_out_of_sight_shows_its_project_at_once() {
    for by_command in [false, true] {
        let dir = Scratch::new("open-out-of-sight");
        let target = saved(&dir, "target.ncraft", 103);
        let mut app = dir.app("journal");
        app.session.dispatch("file.save_as", &json!({"location":dir.file("initial.ncraft").to_str().unwrap()})).unwrap();
        let runner = Arc::new(HeldSave::default());
        app.session.set_save_runner(runner.clone());
        stub(&mut app, vec![Some(target.clone())]);
        let mut h = harness(app);
        settle(&mut h);
        if by_command {
            let params = json!({"location":target.to_str().unwrap(),"background":true});
            assert_eq!(h.state_mut().session.dispatch("file.open", &params).unwrap()["opening"], true);
        } else {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
            h.run_steps(2);
        }
        out_of_sight(&mut h);
        assert!(!holds(h.state(), 103) && h.state().session.file_status().operation.is_some());
        runner.run();
        let frames = h.ctx.cumulative_pass_nr();
        out_of_sight(&mut h);
        let app = h.state();
        assert!(holds(app, 103) && app.session.document().canvases().contains_key(&app.canvas));
        assert!(!app.files.owns_input() && app.session.file_status().operation.is_none());
        assert_eq!(app.files.projects.recent().first().map(String::as_str), target.to_str());
        assert_eq!(h.ctx.cumulative_pass_nr(), frames, "nothing was drawn");
        settle(&mut h);
        assert_eq!(told(&h), []);
    }
}

/// A file saved to by command is in the recent list, though a change came right behind the save.
#[test]
fn a_file_saved_to_by_command_is_remembered_though_the_project_changed_since() {
    let dir = Scratch::new("remembered");
    let file = dir.file("agent.ncraft");
    let mut app = dir.app("journal");
    let runner = Arc::new(HeldSave::default());
    app.session.set_save_runner(runner.clone());
    let mut h = harness(app);
    settle(&mut h);
    h.state_mut().session.dispatch("file.save_as", &json!({"location":file.to_str().unwrap(),"background":true})).unwrap();
    runner.run();
    h.state_mut().session.settle_finished();
    add(h.state_mut(), 104);
    settle(&mut h);
    assert_eq!(h.state().files.projects.recent(), vec![file.to_str().unwrap()]);
}
