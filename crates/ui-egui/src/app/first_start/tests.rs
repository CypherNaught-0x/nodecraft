//! #1231: an empty canvas asks what to make. The answer becomes a card and nothing else happens;
//! files and templates are one press away, by keyboard and for a screen reader too.
use super::*;
use crate::app::appearance::look_tests::{save_both, shell};
use crate::app::appearance::tests::assert_still;
use crate::theme::ThemeKind;
use egui::accesskit::Role as Kind;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use std::time::{Duration, Instant};

type Shell = Harness<'static, NodeCraftApp>;

/// A window right after the first start.
fn started() -> NodeCraftApp {
    empty(NodeCraftApp::headless().unwrap())
}

fn empty(mut app: NodeCraftApp) -> NodeCraftApp {
    app.guidance = true;
    let cards: Vec<NodeId> = app.session.document().canvases()[&app.canvas].nodes().keys().copied().collect();
    for id in cards {
        app.session.dispatch("node.remove", &json!({"canvas": app.canvas, "id": id})).unwrap();
    }
    app
}

fn window(size: Vec2) -> Shell {
    shown(size, started())
}

/// A window whose projects can be kept in `folder`.
fn window_with_files(folder: &std::path::Path) -> Shell {
    let storage = super::super::storage::StorageSetup { recovery: folder.join("journal"), locks: None, open: None };
    shown(Vec2::new(1000.0, 700.0), empty(NodeCraftApp::with_services_and_storage(Default::default(), storage).unwrap()))
}

fn shown(size: Vec2, app: NodeCraftApp) -> Shell {
    let mut h = Harness::builder().with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(8);
    h
}

fn cards(h: &Shell) -> Vec<nodecraft_graph::Node> {
    h.state().session.document().canvases()[&h.state().canvas].nodes().values().cloned().collect()
}

fn prompt(node: &nodecraft_graph::Node) -> Option<&str> {
    match node.params.get("prompt") {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    }
}

fn field<'h>(h: &'h Shell) -> egui_kittest::Node<'h> {
    h.get_by_role_and_label(Kind::TextInput, QUESTION)
}

fn write(h: &mut Shell, text: &str) {
    field(h).click();
    h.run_steps(3);
    h.event(egui::Event::Text(text.into()));
    h.run_steps(3);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_new_window_starts_empty_and_asks() {
    let dir = tempfile::tempdir().unwrap();
    let store = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(dir.path().to_path_buf())).0;
    let mut app = NodeCraftApp::with_settings_and_storage(&egui::Context::default(), store, None).unwrap();
    app.guidance = true;
    app.notice = None;
    let mut h = Harness::builder().with_size(Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(8);
    assert!(cards(&h).is_empty() && h.state().session.untouched());
    for words in [QUESTION, NOTHING_RUNS] {
        assert!(h.query_by_label(words).is_some(), "{words}");
    }
}

#[test]
fn what_is_typed_becomes_a_card_with_that_prompt_as_one_step_and_nothing_runs() {
    for enter in [true, false] {
        for (make, kind) in [("Image", "generation.image"), ("Video", "generation.video"), ("Audio", "generation.audio")] {
            let mut h = window(Vec2::new(1000.0, 700.0));
            h.get_by_label(make).click();
            h.run_steps(3);
            write(&mut h, "  A lighthouse in heavy fog ");
            let before = h.state().session.revision();
            if enter {
                h.key_press(egui::Key::Enter);
            } else {
                h.get_by_role_and_label(Kind::Button, PUT).click();
            }
            h.run_steps(8);
            let cards = cards(&h);
            let [card] = cards.as_slice() else { panic!("{} cards", cards.len()) };
            assert_eq!((card.kind.as_str(), prompt(card)), (kind, Some("A lighthouse in heavy fog")), "enter {enter}");
            let app = h.state();
            assert!(app.selection.contains(card.id) && app.selection.nodes().len() == 1);
            assert_eq!(app.session.revision(), before + 1);
            assert!(app.run_confirm.is_none() && app.notice.is_none(), "nothing is asked for: {:?}", app.notice);
            assert!(h.query_by_label(QUESTION).is_none());
            let shown = app.view.rect_to_screen(app.viewport.min, app.painted[&card.id]);
            assert!(app.viewport.contains_rect(shown), "{shown:?}");
            // One undo takes the whole of it back, and the question returns without the old words.
            h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
            h.run_steps(8);
            assert!(h.query_by_label(QUESTION).is_some());
            assert_eq!(h.state().first_start.prompt, "");
        }
    }
}

/// In a small window, too, what comes next is in sight: the words, the price and the button that runs it.
#[test]
fn the_new_card_shows_the_button_that_runs_it_in_every_window() {
    for size in [(1440.0, 900.0), (1000.0, 700.0), (640.0, 400.0), (500.0, 350.0), (320.0, 200.0)] {
        let mut h = window(size.into());
        write(&mut h, "A lighthouse in heavy fog");
        h.key_press(egui::Key::Enter);
        h.run_steps(30);
        let app = h.state();
        let area = app.usable_canvas(app.theme.tokens()).expand(1.0);
        let run = h.get_by_role_and_label(Kind::Button, "Generate").rect();
        assert!(area.contains_rect(run), "{size:?}: {run:?} in {area:?}");
        assert!(app.view.zoom >= card::BODY_MIN_ZOOM, "{size:?}: {} can be read", app.view.zoom);
        let shown = app.view.rect_to_screen(app.viewport.min, app.painted.values().next().copied().unwrap());
        assert!(size.1 < 400.0 || area.contains_rect(shown), "{size:?}: {shown:?} in {area:?}");
    }
}

#[test]
fn enter_needs_words_but_the_button_puts_an_empty_card_down() {
    let mut h = window(Vec2::new(1000.0, 700.0));
    write(&mut h, "   ");
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(cards(&h).is_empty());
    h.get_by_role_and_label(Kind::Button, PUT).click();
    h.run_steps(4);
    assert_eq!(cards(&h).iter().map(prompt).collect::<Vec<_>>(), [Some("")]);
}

/// Keys that are shortcuts on the canvas are letters here.
#[test]
fn typing_is_typing_and_the_keyboard_reaches_all_of_it_in_order() {
    let mut h = window(Vec2::new(1000.0, 700.0));
    write(&mut h, "t");
    h.key_press(egui::Key::T);
    h.key_press(egui::Key::Delete);
    h.run_steps(3);
    assert!(cards(&h).is_empty() && h.state().palette.is_none());
    let mut reached = Vec::new();
    for _ in 0..3 {
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        let node = h.get_by(|node| node.is_focused());
        reached.push((node.accesskit_node().role(), node.accesskit_node().label().unwrap_or_default()));
    }
    assert_eq!(reached, [PUT, "Open files", "Use a template"].map(|name| (Kind::Button, name.to_owned())));
    h.key_press(egui::Key::Space);
    h.run_steps(8);
    assert!(h.state().library.open, "a template is chosen in the Techniques panel");
    // The panel shows them, whichever of its tabs was seen last.
    let library = "The library is empty. Add a version to use it in other projects.";
    h.get_by_label("Assets").click();
    h.run_steps(4);
    assert!(h.query_by_label(library).is_none());
    h.get_by_label("Use a template").click();
    h.run_steps(4);
    h.get_by_label(library);
}

/// Asked for templates, the panel shows some, not only what isn't there yet.
#[test]
fn use_a_template_shows_templates_in_every_window() {
    for size in [(1440.0, 900.0), (1000.0, 700.0), (640.0, 400.0)] {
        let mut h = window(size.into());
        h.get_by_label("Use a template").click();
        h.run_steps(12);
        let window = Rect::from_min_size(Pos2::ZERO, size.into());
        let seen = h.get_all_by_label("Add template").filter(|button| window.contains_rect(button.rect())).count();
        assert!(seen >= 2, "{size:?}: {seen} templates in sight");
    }
}

fn read(h: &mut Shell) {
    let end = Instant::now() + Duration::from_secs(10);
    h.run_steps(2);
    while h.state().drop_pending() {
        h.step();
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    h.run_steps(4);
}

#[test]
fn opened_files_go_where_dropped_ones_would_side_by_side_and_a_cancelled_picker_changes_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let files = ["one", "two"].map(|name| {
        let path = folder.path().join(format!("{name}.txt"));
        std::fs::write(&path, name).unwrap();
        path
    });
    let mut h = window(Vec2::new(1440.0, 900.0));
    h.get_by_label("Open files").click();
    h.run_steps(4);
    assert!(cards(&h).is_empty() && h.state().notice.is_none());
    h.state_mut().first_start.answer = files.to_vec();
    h.get_by_label("Open files").click();
    read(&mut h);
    assert_eq!(cards(&h).len(), 2, "{:?}", h.state().notice);
    let app = h.state();
    let shown: Vec<Rect> = app.painted.values().map(|rect| app.view.rect_to_screen(app.viewport.min, *rect)).collect();
    let all = shown.iter().copied().reduce(Rect::union).unwrap();
    assert!(app.viewport.contains_rect(all) && (all.center().x - app.viewport.center().x).abs() < 1.0, "{all:?}");
    assert!(!shown[0].intersects(shown[1]));
}

/// What can't be opened says why; the window keeps its project.
#[test]
fn a_chosen_project_is_opened_rather_than_put_on_the_canvas() {
    let folder = tempfile::tempdir().unwrap();
    let mut h = window_with_files(folder.path());
    h.state_mut().first_start.answer = vec![std::env::temp_dir().join("nodecraft-there-is-no-such-file.NCRAFT")];
    h.get_by_label("Open files").click();
    h.run_steps(4);
    assert_eq!(h.state().notice.as_deref(), Some("The selected project cannot be found or inspected; choose another file."));
    assert!(!h.state().drop_pending() && cards(&h).is_empty());
}

/// A project picked here passes the same checks as one from the File menu: nothing half done is lost.
#[test]
fn a_chosen_project_waits_for_what_is_not_applied_yet() {
    let folder = tempfile::tempdir().unwrap();
    let other = folder.path().join("other.ncraft");
    let mut h = window_with_files(folder.path());
    let (canvas, card) = (h.state().canvas, NodeId::from_bytes([0x42; 16]));
    let create = json!({"canvas": canvas, "id": card, "kind": nodecraft_nodes::shader::ID, "pos": {"x": 0.0, "y": 0.0}});
    h.state_mut().session.dispatch("node.create", &create).unwrap();
    h.state_mut().open_shader_editor(card);
    h.state_mut().shader_editor.as_mut().unwrap().draft.source.push_str("oops");
    h.state_mut().put_shader_aside();
    let ctx = h.ctx.clone();
    assert!(h.state_mut().open_picked(&other, &ctx));
    let said = h.state().notice.as_deref().unwrap_or_default().to_owned();
    assert!(said.starts_with("A custom shader has changes that aren't applied."), "{said}");
    // The shader and what was typed for it are gone: the file gets as far as being looked for.
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run_steps(2);
    assert!(h.state_mut().open_picked(&other, &ctx));
    assert_eq!(h.state().notice.as_deref(), Some("The selected project cannot be found or inspected; choose another file."));
}

#[test]
fn it_makes_way_for_cards_and_for_who_cannot_add_any() {
    let mut h = window(Vec2::new(1000.0, 700.0));
    let canvas = h.state().canvas;
    let params = json!({"canvas": canvas, "id": NodeId::from_bytes([0x19; 16]), "kind": "source.image", "pos": {"x": 0.0, "y": 0.0}});
    h.state_mut().session.dispatch("node.create", &params).unwrap();
    h.run_steps(4);
    assert!(h.query_by_label(QUESTION).is_none() && h.query_by_label("Open files").is_none());
    let mut h = window(Vec2::new(1000.0, 700.0));
    h.state_mut().guidance = false;
    h.run_steps(4);
    assert!(h.query_by_label(QUESTION).is_none(), "nor in a window without guidance");
}

/// Dropped or chosen, files are refused before one of them is read, and what was asked for is said.
#[test]
fn a_viewer_is_not_asked_and_their_files_are_refused_unread() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("note.txt");
    std::fs::write(&path, "words").unwrap();
    let mut h = window_with_files(folder.path());
    // The picker was open when the link stopped letting them edit.
    h.state_mut().first_start.answer = vec![path.clone()];
    h.state_mut().choose_files();
    h.state_mut().session.set_access(nodecraft_engine::access::Access::new(nodecraft_sync::Role::View, None).unwrap());
    h.run_steps(4);
    for name in [QUESTION, PUT, "Open files", "Use a template"] {
        assert!(h.query_by_label(name).is_none(), "{name}");
    }
    let refused = |h: &mut Shell| {
        assert!(!h.state().drop_pending() && cards(h).is_empty());
        let said = h.state_mut().notice.take().unwrap_or_default();
        assert!(said.contains("view"), "{said}");
    };
    refused(&mut h);
    h.input_mut().dropped_files.push(Arc::new(Unread(path.clone())));
    h.run_steps(2);
    refused(&mut h);

    // An editor of a shared project is asked like anyone else.
    h.state_mut().session.set_access(nodecraft_engine::access::Access::new(nodecraft_sync::Role::Edit, None).unwrap());
    h.run_steps(4);
    h.state_mut().first_start.answer = vec![path];
    h.get_by_label("Open files").click();
    read(&mut h);
    assert_eq!(cards(&h).len(), 1, "{:?}", h.state().notice);
}

#[derive(Debug)]
struct Unread(std::path::PathBuf);
impl egui::DroppedFile for Unread {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        panic!("nothing may be read")
    }
}

#[test]
fn files_have_nowhere_to_go_without_a_canvas() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("note.txt");
    std::fs::write(&path, "words").unwrap();
    // No command leaves a project without a canvas, but two people's removals can.
    let mut h = shown(Vec2::new(1000.0, 700.0), super::super::canvases::tests::bare());
    h.input_mut().dropped_files.push(Arc::new(Unread(path)));
    h.run_steps(2);
    assert_eq!(h.state().notice.as_deref(), Some("This project has no canvas to put them on. Add one first."));
    assert!(!h.state().drop_pending());
}

/// The picker stays open while the window goes on: its files are for the project it was opened in.
#[test]
fn chosen_files_never_go_into_another_project() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("note.txt");
    std::fs::write(&path, "words").unwrap();
    let mut h = window_with_files(folder.path());
    h.state_mut().first_start.answer = vec![path];
    h.state_mut().choose_files();
    assert!(h.state_mut().start_new_project(true));
    let canvas = h.state().canvas;
    read(&mut h);
    assert!(h.state().canvas == canvas && cards(&h).is_empty());
    let said = h.state().notice.clone().unwrap_or_default();
    assert!(said.starts_with("Another project was opened while the file picker was open"), "{said}");
}

/// Nor do they wait unseen for the next plain canvas when a sheet was opened meanwhile.
#[test]
fn files_chosen_while_a_sheet_was_opened_go_onto_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("note.txt");
    std::fs::write(&path, "words").unwrap();
    let mut h = window_with_files(folder.path());
    h.state_mut().first_start.answer = vec![path];
    h.state_mut().choose_files();
    let sheet = CanvasId::from_bytes([0x53; 16]);
    h.state_mut().session.dispatch("sheet.create", &json!({"canvas": sheet, "title": "Foxes"})).unwrap();
    h.state_mut().open_canvas(sheet);
    read(&mut h);
    assert!(h.state().on_sheet() && h.state().first_start.choosing.is_none());
    assert_eq!(cards(&h).len(), 1, "{:?}", h.state().notice);
}

/// The last ones are 640 x 400 at 200 % and smaller still.
#[test]
fn all_of_it_fits_clear_of_the_bars_at_every_size() {
    for size in [(1440.0, 900.0), (1000.0, 700.0), (720.0, 450.0), (640.0, 400.0), (500.0, 350.0), (400.0, 300.0), (320.0, 200.0)] {
        let h = window(size.into());
        let app = h.state();
        let free = app.clear_of_the_frame(app.viewport, app.theme.tokens()).expand(0.5);
        let mut above = free.top();
        for (kind, name) in [
            (Kind::Label, QUESTION),
            (Kind::TextInput, QUESTION),
            (Kind::Button, PUT),
            (Kind::Button, "Open files"),
            (Kind::Button, "Use a template"),
            (Kind::Label, NOTHING_RUNS),
        ] {
            let rect = h.get_by_role_and_label(kind, name).rect();
            assert!(free.contains_rect(rect), "{size:?}: {name} at {rect:?} in {free:?}");
            assert!(rect.top() >= above - 0.5 || name == PUT || name == "Use a template", "{size:?}: {name}");
            above = rect.top();
        }
        let [field, put, files, template] =
            [field(&h).rect(), h.get_by_role_and_label(Kind::Button, PUT).rect(), h.get_by_label("Open files").rect(), h.get_by_label("Use a template").rect()];
        assert!(field.width() >= 120.0 && !field.expand(-0.5).intersects(put) && !files.intersects(template), "{size:?}");
        assert!((files.left() - field.left()).abs() < 0.6 && put.right() < template.right() + 0.6, "{size:?}: {field:?} {put:?} {files:?} {template:?}");
    }
}

#[test]
fn it_asks_for_no_frame_while_nobody_types() {
    for motion in ["full", "less"] {
        let mut h = window(Vec2::new(1000.0, 700.0));
        h.state_mut().session.dispatch("view.motion.set", &json!({"motion": motion})).unwrap();
        assert_still(&mut h, "an empty canvas");
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_first_start() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    // At 100 % and at 200 %.
    for (name, size) in [("1440", (1440.0, 900.0)), ("1000", (1000.0, 700.0)), ("640", (640.0, 400.0))] {
        for (scale, at) in [(1.0, ""), (2.0, "-200")] {
            let mut h = shell(started(), Vec2::from(size) / scale, ThemeKind::Dark);
            save_both(&mut h, &folder, &format!("first-{name}{at}"));
            if scale > 1.0 {
                continue;
            }
            write(&mut h, "A lighthouse in heavy fog, seen from the water");
            save_both(&mut h, &folder, &format!("first-{name}-typing"));
            h.key_press(egui::Key::Enter);
            h.run_steps(30);
            save_both(&mut h, &folder, &format!("first-{name}-put"));
        }
    }
    let mut h = shell(started(), Vec2::new(1440.0, 900.0), ThemeKind::Dark);
    h.get_by_label("Use a template").click();
    h.run_steps(30);
    save_both(&mut h, &folder, "first-1440-template");
    for (name, size) in [("1000", (1000.0, 700.0)), ("640", (640.0, 400.0))] {
        let mut h = shell(started(), size.into(), ThemeKind::Dark);
        h.get_by_label("Use a template").click();
        h.run_steps(30);
        save_both(&mut h, &folder, &format!("first-{name}-template"));
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_first_start_beside_panels() {
    use crate::app::shell::{dock::Dockable, dock_tests::open_panel};
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    for (name, size) in [("1000", (1000.0, 700.0)), ("640", (640.0, 400.0))] {
        let mut app = started();
        app.sharing = Some(crate::app::sharing::tests::crowd(&["Mara", "Jon"]));
        let mut h = shell(app, size.into(), ThemeKind::Dark);
        for (panel, called) in [(Dockable::Share, "share"), (Dockable::Settings, "settings"), (Dockable::Sheets, "canvases")] {
            assert!(open_panel(h.state_mut(), panel));
            h.run_steps(20);
            save_both(&mut h, &folder, &format!("first-{name}-{called}"));
        }
        h.get_by_role_and_label(Kind::Button, "New canvas").click();
        h.run_steps(20);
        save_both(&mut h, &folder, &format!("first-{name}-new-canvas"));
        h.state_mut().sheet.open = false;
        let app = h.state_mut();
        app.notice = app.notices.error("The provider is busy. Nothing was charged.");
        app.notice = app.notices.error("The results folder is full. Nothing was written, and the results are still in the project.");
        h.run_steps(20);
        save_both(&mut h, &folder, &format!("first-{name}-notices"));
        h.state_mut().session.set_access(nodecraft_engine::access::Access::new(nodecraft_sync::Role::View, None).unwrap());
        h.run_steps(20);
        save_both(&mut h, &folder, &format!("first-{name}-viewer"));
    }
}
