use super::*;
use crate::app::storage::StorageSetup;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_types::{AssetRef, MediaMeta, Value};

fn window(app: NodeCraftApp) -> Harness<'static, NodeCraftApp> {
    let mut h = Harness::builder().with_size(egui::Vec2::new(1400.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h
}
fn press(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click();
    h.run();
}
fn card(n: usize) -> NodeId {
    NodeId::from_bytes([u8::try_from(n + 100).unwrap(); 16])
}
/// Puts `files` pictures on cards of 40.
fn fill(app: &mut NodeCraftApp, files: usize) {
    for (n, from) in (0..files).step_by(40).enumerate() {
        let list = (from..files.min(from + 40)).map(|value| {
            let hash = app.session.import_asset(&value.to_le_bytes()).unwrap();
            Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() })
        });
        let mut node = nodecraft_graph::Node::new(card(n), "source.text");
        node.params.insert("pictures".into(), Value::List(list.collect()));
        app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": node})).unwrap();
    }
}
/// Deletes those cards; undo still keeps the pictures.
fn delete(app: &mut NodeCraftApp, files: usize) {
    for n in 0..files.div_ceil(40) {
        app.session.dispatch("node.remove", &json!({"canvas": app.canvas, "id": card(n)})).unwrap();
    }
}

#[test]
fn a_nearly_full_project_says_so_and_removing_unused_media_makes_room() {
    let mut app = NodeCraftApp::with_services(Default::default()).unwrap();
    fill(&mut app, 850);
    delete(&mut app, 850);
    let mut h = window(app);
    assert!(h.state().window_title().ends_with(" (storage 83% full) — NodeCraft"), "{}", h.state().window_title());
    press(&mut h, "File (storage 83% full)");
    press(&mut h, "Project storage…");
    assert!(!h.state().files.menu_open(), "the menu closes");
    h.get_by_label("850 of 1024 files");
    h.get_by_label("850 media files (6.6 KiB) unused: only undo still keeps this media.");
    let steps = h.state().session.can_undo();

    press(&mut h, "Remove unused media…");
    h.get_by_label_contains("Remove 850 media files (6.6 KiB) for good?");
    press(&mut h, "Keep");
    assert!(steps && h.state().session.can_undo(), "nothing is removed without a yes");
    h.get_by_label("850 of 1024 files");
    press(&mut h, "Remove unused media…");
    press(&mut h, "Remove for good");

    h.get_by_label("Removed 850 media files (6.6 KiB).");
    h.get_by_label("0 of 1024 files");
    h.get_by_label("There is no media in this project.");
    assert!(!h.state().session.can_undo());
    assert!(!h.state().window_title().contains("full"));
    assert!(h.query_by_role_and_label(Role::Button, "File").is_some());
}

/// A run's results are in the project before a card shows them, so they aren't undo's alone.
#[test]
fn unused_media_stays_while_a_run_is_in_progress() {
    let running = std::rc::Rc::new(std::cell::Cell::new(false));
    let mut services = nodecraft_engine::commands::Services::default();
    let busy = running.clone();
    services.register_run_host_busy(move || busy.get()).unwrap();
    let mut app = NodeCraftApp::with_services(services).unwrap();
    fill(&mut app, 3);
    delete(&mut app, 3);
    app.project_storage.open();
    let mut h = window(app);
    press(&mut h, "Remove unused media…");
    h.get_by_label("Remove for good");
    running.set(true);
    h.run();
    assert!(h.query_by_label("Remove for good").is_none(), "a run that starts takes the question back");
    h.get_by_label("3 media files (24 bytes) not on any canvas. Runs in progress may still need some of it.");
    press(&mut h, "Remove unused media…");
    assert!(h.query_by_label("Remove for good").is_none());
    running.set(false);
    h.run();
    press(&mut h, "Remove unused media…");
    press(&mut h, "Remove for good");
    h.get_by_label("Removed 3 media files (24 bytes).");
}

#[test]
fn choosing_it_in_the_palette_opens_the_panel() {
    let mut h = window(NodeCraftApp::with_services(Default::default()).unwrap());
    h.state_mut().palette = Some(crate::palette::Palette::new(egui::Pos2::ZERO, egui::Pos2::new(300.0, 300.0)));
    h.run();
    h.event(egui::Event::Text("project storage".into()));
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(h.state().palette.is_none() && h.state().project_storage.open, "{:?}", h.state().notice);
    h.get_by_label("Media in this project");
    assert!(h.query_by_label("Recovery copy").is_none(), "this session has none");
}

fn on_disk(dir: &std::path::Path) -> NodeCraftApp {
    NodeCraftApp::with_services_and_storage(Default::default(), StorageSetup { recovery: dir.join("recovery"), locks: None, open: None }).unwrap()
}

#[test]
fn the_recovery_copy_is_shown_and_saving_makes_room_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = on_disk(dir.path());
    fill(&mut app, 3);
    let mut h = window(app);
    h.state_mut().project_storage.open();
    h.run();
    h.get_by_label("3 of 1024 files");
    h.get_by_label("3 of 1024 media files");
    h.get_by_label("24 bytes of 64 GiB of media");
    h.get_by_label("Every file is in use.");
    assert!(h.query_by_role_and_label(Role::Button, "Remove unused media…").is_none(), "there is nothing to remove");
    h.state_mut().session.dispatch("file.save_as", &json!({"location": dir.path().join("saved.ncraft")})).unwrap();
    h.run();
    assert_eq!(h.state().session.storage_use().unwrap().recovery.unwrap().edits.percent(), 0);
}

#[test]
fn amounts_use_the_units_the_limits_do() {
    for (bytes, text) in [(0, "0 bytes"), (1, "1 byte"), (1536, "1.5 KiB"), (48 << 20, "48 MiB"), (64 << 30, "64 GiB"), (u64::MAX, "16777216 TiB")] {
        assert_eq!(amount(bytes), text);
    }
}

#[test]
#[ignore = "manual public-safe capture; PROJECT_STORAGE_RENDER_DIR"]
fn project_storage_visual() {
    let out = std::path::PathBuf::from(std::env::var_os("PROJECT_STORAGE_RENDER_DIR").unwrap());
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "dark"), (crate::theme::ThemeKind::Light, "light")] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = on_disk(dir.path());
        fill(&mut app, 850);
        delete(&mut app, 850);
        app.theme = theme;
        let mut h = Harness::builder().wgpu().with_size(egui::Vec2::new(1400.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        crate::theme::apply(&h.ctx, theme);
        h.run();
        press(&mut h, "File (storage 83% full)");
        h.render().unwrap().save(out.join(format!("project-storage-menu-{name}.png"))).unwrap();
        press(&mut h, "Project storage…");
        h.render().unwrap().save(out.join(format!("project-storage-panel-{name}.png"))).unwrap();
        press(&mut h, "Remove unused media…");
        h.render().unwrap().save(out.join(format!("project-storage-confirm-{name}.png"))).unwrap();
        let mut services = nodecraft_engine::commands::Services::default();
        services.register_run_host_busy(|| true).unwrap();
        let mut app = NodeCraftApp::with_services(services).unwrap();
        fill(&mut app, 40);
        delete(&mut app, 40);
        app.theme = theme;
        app.project_storage.open();
        let mut h = Harness::builder().wgpu().with_size(egui::Vec2::new(1400.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        crate::theme::apply(&h.ctx, theme);
        h.run();
        h.render().unwrap().save(out.join(format!("project-storage-running-{name}.png"))).unwrap();
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_storage() {
    let full = || {
        let mut app = NodeCraftApp::with_services(Default::default()).unwrap();
        fill(&mut app, 850);
        delete(&mut app, 850);
        app.project_storage.open();
        app
    };
    crate::app::appearance::look_tests::at_every_size("storage", full, (Role::Button, "Remove for good"), |h| {
        h.run_steps(8);
        press(h, "Remove unused media…");
        h.run_steps(20);
    });
}

/// While there is room the row stands with what is needed rarely; once it matters, in the menu itself.
#[test]
fn the_menus_row_moves_up_when_the_project_is_nearly_full() {
    let mut h = window(NodeCraftApp::headless().unwrap());
    press(&mut h, "File");
    assert!(h.query_by_label("Project storage…").is_none());
    press(&mut h, crate::app::shell::project_menu::COPIES);
    press(&mut h, "Project storage…");
    assert!(h.state().dockable_open(crate::app::shell::dock::Dockable::Storage) && !h.state().files.menu_open());
}
