//! The Canvases panel (#1226), used with the pointer and with the keyboard.
use super::*;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

const C: CanvasId = CanvasId::from_bytes([101; 16]);
const D: CanvasId = CanvasId::from_bytes([102; 16]);

fn harness(app: NodeCraftApp) -> Harness<'static, NodeCraftApp> {
    sized(app, Vec2::new(1200.0, 850.0))
}

fn sized(app: NodeCraftApp, size: Vec2) -> Harness<'static, NodeCraftApp> {
    let mut h = Harness::builder().with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(6);
    h
}

/// "Canvas" with two cards, open, and "Moods", which is empty.
fn app() -> NodeCraftApp {
    let mut app = NodeCraftApp::headless().unwrap();
    for (id, title) in [(C, "Canvas"), (D, "Moods")] {
        app.session.dispatch("canvas.create", &json!({"canvas": id, "title": title})).unwrap();
    }
    let first = app.canvas;
    app.session.dispatch("canvas.remove", &json!({"canvas": first})).unwrap();
    for n in [1, 2] {
        let node = NodeId::from_bytes([n; 16]);
        app.session.dispatch("node.create", &json!({"canvas": C, "id": node, "kind": "source.text", "pos": {"x": 300.0 * f32::from(n), "y": 0.0}})).unwrap();
    }
    app.canvas = C;
    app
}

/// A project without a canvas.
pub(in crate::app) fn bare() -> NodeCraftApp {
    let project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([9; 16]), "Bare").unwrap();
    let mut app = NodeCraftApp::headless().unwrap();
    // As one that is joined comes in.
    app.session.adopt_joined(project).unwrap();
    app
}

fn press(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    crate::app::topbar_tests::reveal(h, name);
    h.run_steps(4);
    let at = h.get_by_role_and_label(Role::Button, name).rect().center();
    click(h, at, egui::PointerButton::Primary);
}

fn click(h: &mut Harness<'static, NodeCraftApp>, pos: Pos2, button: egui::PointerButton) {
    h.hover_at(pos);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(6);
}

fn type_and(h: &mut Harness<'static, NodeCraftApp>, text: &str, key: egui::Key) {
    h.event(egui::Event::Text(text.into()));
    h.run_steps(2);
    h.key_press(key);
    h.run_steps(4);
}

fn titles(h: &Harness<'static, NodeCraftApp>) -> Vec<String> {
    h.state().listed_canvases().into_iter().map(|row| row.title).collect()
}

fn name(h: &Harness<'static, NodeCraftApp>) -> String {
    h.state().canvas_name(h.state().canvas)
}

fn notice<'a>(h: &'a Harness<'static, NodeCraftApp>) -> &'a str {
    h.state().notice.as_deref().unwrap_or_default()
}

#[test]
fn a_canvas_is_made_named_and_opened_from_the_panel() {
    let mut h = harness(app());
    press(&mut h, "Canvases");
    let row = h.get_by_role_and_label(Role::Button, "Canvas");
    assert_eq!(row.accesskit_node().description().as_deref(), Some("2 cards"));
    assert_eq!(row.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True), "the open one is marked");
    assert_ne!(h.get_by_role_and_label(Role::Button, "Moods").accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));

    press(&mut h, "New canvas");
    assert_eq!(name(&h), "Canvas 2", "it is open");
    type_and(&mut h, "Posters", egui::Key::Enter);
    assert_eq!((name(&h).as_str(), h.state().sheet.open), ("Posters", true));
    assert_eq!(titles(&h), ["Canvas", "Moods", "Posters"]);

    // Making it and naming it are a step each.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(4);
    assert_eq!(name(&h), "Canvas 2");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(4);
    assert_eq!((name(&h).as_str(), titles(&h).len()), ("Canvas", 2), "back where the person was");
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z);
    h.run_steps(4);
    assert_eq!(name(&h), "Canvas 2", "and again by redo");

    press(&mut h, "Moods");
    assert_eq!((h.state().canvas, h.state().sheet.open), (D, false), "opening one is what the panel was for");
}

#[test]
fn a_canvas_is_renamed_in_place_by_keyboard() {
    let mut h = harness(app());
    press(&mut h, "Canvases");
    h.get_by_role_and_label(Role::Button, "Moods").focus();
    h.run_steps(2);
    h.key_press(egui::Key::F2);
    h.run_steps(4);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "New name of Moods").value().as_deref(), Some("Moods"));
    type_and(&mut h, "Night", egui::Key::Escape);
    assert_eq!(titles(&h), ["Canvas", "Moods"], "Escape keeps the name");
    assert!(h.get_by_role_and_label(Role::Button, "Moods").is_focused(), "and the keyboard where it was");

    h.key_press(egui::Key::F2);
    h.run_steps(4);
    type_and(&mut h, "Nights", egui::Key::Enter);
    assert_eq!(titles(&h), ["Canvas", "Nights"]);
    assert_eq!(h.state().canvas, C, "renaming opens nothing");
    assert!(h.state().session.document().canvases()[&C].nodes().len() == 2, "and no key got to the canvas");

    // Nothing typed: it keeps its name.
    h.key_press(egui::Key::F2);
    h.run_steps(4);
    h.key_press(egui::Key::Backspace);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert_eq!((titles(&h), h.state().notice.is_none()), (vec!["Canvas".to_owned(), "Nights".to_owned()], true));

    // One it can't have is said, and is still there to put right.
    h.key_press(egui::Key::F2);
    h.run_steps(4);
    type_and(&mut h, &"ö".repeat(200), egui::Key::Enter);
    assert!(notice(&h).contains("256 bytes"), "{:?}", h.state().notice);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "New name of Nights").value().map(|text| text.chars().count()), Some(200));
    // Leaving the field keeps what was typed.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("Days".into()));
    h.run_steps(2);
    press(&mut h, "Canvas");
    assert_eq!(titles(&h), ["Canvas", "Days"]);
}

#[test]
fn a_copy_and_a_removal_can_be_undone_from_their_notice() {
    let mut h = harness(app());
    press(&mut h, "Canvases");
    press(&mut h, "Options for Canvas");
    press(&mut h, "Duplicate");
    assert_eq!((name(&h).as_str(), titles(&h).len()), ("Canvas copy", 3));
    assert_eq!(notice(&h), "“Canvas” is copied as “Canvas copy”.");
    let copy = h.state().canvas;
    assert_eq!(h.state().session.document().canvases()[&copy].nodes().len(), 2);
    press(&mut h, "Undo");
    assert_eq!((h.state().canvas, titles(&h).len(), h.state().sheet.open), (C, 2, true));

    // By a right click, on the one that is open.
    let before = h.state().session.document().clone();
    let at = h.get_by_role_and_label(Role::Button, "Canvas").rect().center();
    click(&mut h, at, egui::PointerButton::Secondary);
    press(&mut h, "Remove");
    assert_eq!((h.state().canvas, titles(&h)), (D, vec!["Moods".to_owned()]));
    assert_eq!(notice(&h), "“Canvas” is removed.");
    press(&mut h, "Undo");
    assert_eq!((h.state().session.document(), h.state().canvas), (&before, C), "all of it, and open again");

    // Undo from the notice never takes back something else.
    h.state_mut().remove_canvas(D);
    let node = NodeId::from_bytes([1; 16]);
    h.state_mut().session.dispatch("node.title", &json!({"canvas": C, "id": node, "title": "Later"})).unwrap();
    let after = h.state().session.document().clone();
    h.state_mut().undo_canvas(D);
    assert_eq!(h.state().session.document(), &after);
    assert!(notice(&h).contains("Undo that first"), "{:?}", h.state().notice);
}

#[test]
fn what_cannot_be_done_says_why_in_the_menu() {
    let mut app = app();
    app.session.dispatch("canvas.remove", &json!({"canvas": D})).unwrap();
    let mut h = harness(app);
    press(&mut h, "Canvases");
    press(&mut h, "Options for Canvas");
    let remove = h.get_by_role_and_label(Role::Button, "Remove");
    assert!(remove.accesskit_node().is_disabled());
    let at = remove.rect().center();
    h.hover_at(at);
    h.run_steps(60);
    assert!(h.query_by_label_contains("A project keeps at least one canvas").is_some());
}

/// Commands from the palette act on the open canvas; naming it happens in the panel.
#[test]
fn the_palette_has_the_canvas_commands_and_still_finds_sheets() {
    let mut h = harness(app());
    let ctx = h.ctx.clone();
    let entries = h.state_mut().live_palette_entries(&ctx);
    for id in ["canvas.create", "canvas.rename", "canvas.duplicate", "canvas.remove", "sheet.create"] {
        let entry = entries.iter().find(|entry| entry.target == palette::Target::Command(id)).unwrap_or_else(|| panic!("{id}"));
        assert!(entry.unavailable.is_none(), "{id}: {:?}", entry.unavailable);
    }
    for query in ["sheets", "canvases"] {
        let mut found: Vec<_> = entries.iter().filter_map(|entry| Some((palette::score(query, entry)?, entry))).collect();
        found.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        assert_eq!(found[0].1.target, palette::Target::Command("view.sheets"), "{query}");
    }
    assert!(h.state_mut().dispatch_live_palette_command(&ctx, "canvas.rename"));
    h.run_steps(4);
    type_and(&mut h, "Forest", egui::Key::Enter);
    assert_eq!(name(&h), "Forest");
    assert!(h.state_mut().dispatch_live_palette_command(&ctx, "canvas.remove"));
    assert_eq!(h.state().canvas, D);
}

/// 64 canvases: only what is in view is drawn, the open one is in view, and typing goes anywhere.
#[test]
fn a_full_project_is_searched_by_typing() {
    let mut app = app();
    for n in 1..=62_u8 {
        app.session.dispatch("canvas.create", &json!({"canvas": CanvasId::from_bytes([n; 16]), "title": format!("Shot {n}")})).unwrap();
    }
    app.open_canvas(CanvasId::from_bytes([60; 16]));
    let mut h = harness(app);
    press(&mut h, "Canvases");
    h.run_steps(20);
    assert_eq!(titles(&h)[..5], ["Canvas", "Moods", "Shot 1", "Shot 2", "Shot 3"], "as people count");
    assert!(h.query_by_role_and_label(Role::Button, "Shot 60").is_some() && h.query_by_role_and_label(Role::Button, "Shot 1").is_none());
    assert!(h.get_by_role_and_label(Role::Button, "New canvas").accesskit_node().is_disabled(), "it is full");

    // The keyboard is in the line that finds one.
    h.event(egui::Event::Text("shot 41".into()));
    h.run_steps(4);
    assert!(h.query_by_role_and_label(Role::Button, "Shot 41").is_some() && h.query_by_role_and_label(Role::Button, "Shot 60").is_none());
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert_eq!((h.state().canvas, h.state().sheet.open), (CanvasId::from_bytes([41; 16]), false));
}

/// Going to another canvas and back shows it where it was left, also when it was removed meanwhile
/// and when the window changed its size. One not seen before shows its cards.
#[test]
fn a_canvas_opens_where_it_was_left() {
    let mut h = harness(app());
    let middle = |h: &Harness<'static, NodeCraftApp>| {
        let app = h.state();
        app.view.to_world(app.viewport.min, app.viewport.center())
    };
    h.state_mut().view = CanvasView { pan: Vec2::new(-310.0, 95.0), zoom: 0.5 };
    h.run_steps(2);
    let left = middle(&h);
    h.state_mut().open_canvas(D);
    h.run_steps(4);
    assert_ne!(middle(&h), left);
    h.set_size(Vec2::new(900.0, 700.0));
    h.run_steps(4);
    h.state_mut().open_canvas(C);
    h.run_steps(4);
    assert!(middle(&h).distance(left) < 1.0, "{:?} is not {left:?}", middle(&h));
    assert_eq!(h.state().view.zoom, 0.5);

    h.state_mut().session.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    h.run_steps(4);
    assert_eq!(h.state().canvas, D);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(4);
    assert_eq!(h.state().canvas, C);
    assert!(middle(&h).distance(left) < 1.0, "{:?} is not {left:?}", middle(&h));

    h.state_mut().after_file_open();
    h.run_steps(4);
    assert!(h.state().sheet.list.places.is_empty(), "another project's canvases are others");
}

/// Someone else can remove the canvas that is open, or the last one there is.
#[test]
fn a_removed_open_canvas_is_left_and_a_project_without_one_offers_a_new_one() {
    let mut h = harness(app());
    h.state_mut().session.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    h.run_steps(4);
    assert_eq!(h.state().canvas, D);
    assert_eq!(notice(&h), "The canvas you had open was removed.");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(4);
    assert_eq!(h.state().canvas, C);
    assert!(h.state().notices.is_empty(), "it is there again");

    // No command leaves a project without a canvas, but two people's removals can.
    let mut app = bare();
    for size in [Vec2::new(1200.0, 850.0), Vec2::new(640.0, 400.0)] {
        let mut h = sized(app, size);
        h.get_by_label("This project has no canvas");
        press(&mut h, "New canvas");
        assert_eq!(name(&h), "Canvas");
        assert!(h.query_by_label("This project has no canvas").is_none());
        app = h.into_state();
        app.session.dispatch("edit.undo", &json!({})).unwrap();
    }
}

/// A canvas someone else took away and put back is offered, never opened over what the person does
/// meanwhile: what they are typing on another canvas stays, and so does the canvas.
#[test]
fn a_canvas_someone_else_brings_back_interrupts_nothing() {
    let mut app = app();
    let note = NodeId::from_bytes([7; 16]);
    app.session.dispatch("node.create", &json!({"canvas": D, "id": note, "kind": "source.text", "pos": {"x": 0.0, "y": 0.0}})).unwrap();
    let mut h = harness(app);
    h.state_mut().session.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    h.run_steps(4);
    assert_eq!(h.state().canvas, D);

    let field = |h: &Harness<'static, NodeCraftApp>| {
        [Role::TextInput, Role::MultilineTextInput]
            .into_iter()
            .find_map(|role| h.query_by_role_and_label(role, "Text").map(|node| (node.rect().center(), node.value().unwrap_or_default())))
            .unwrap()
    };
    let at = field(&h).0;
    click(&mut h, at, egui::PointerButton::Primary);
    h.event(egui::Event::Text("a harbour at night".into()));
    h.run_steps(4);
    let typed = |h: &Harness<'static, NodeCraftApp>| h.state().editors.get(&note).is_some_and(EditorState::has_uncommitted);
    assert!(typed(&h), "not on the card yet");
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run_steps(6);
    assert!(h.state().session.document().canvases().contains_key(&C));
    assert_eq!((h.state().canvas, field(&h).1.as_str(), typed(&h)), (D, "a harbour at night", true));
    assert_eq!(notice(&h), "“Canvas” is back.");

    // Going there is a press away, and what was typed is on its card by then.
    press(&mut h, "Open");
    assert_eq!(h.state().canvas, C);
    let card = &h.state().session.document().canvases()[&D].nodes()[&note];
    assert!(card.params.values().any(|value| matches!(value, nodecraft_types::Value::Text(text) if text == "a harbour at night")), "{:?}", card.params);

    // Nor is one opened when nothing was under way: the person may be reading.
    h.state_mut().session.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    h.run_steps(4);
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.run_steps(4);
    assert_eq!((h.state().canvas, notice(&h)), (D, "“Canvas” is back."));
    // It went again before the button was pressed.
    h.state_mut().session.dispatch("edit.redo", &json!({})).unwrap();
    press(&mut h, "Open");
    assert_eq!((h.state().canvas, notice(&h)), (D, "That canvas is no longer in the project."));
}

/// The person's own undo doesn't take them away from an editor they have open either.
#[test]
fn an_undo_that_brings_a_canvas_back_leaves_an_open_editor_alone() {
    let mut app = app();
    let layers = NodeId::from_bytes([8; 16]);
    app.session.dispatch("node.create", &json!({"canvas": D, "id": layers, "kind": nodecraft_nodes::layers::ID, "pos": {"x": 0.0, "y": 0.0}})).unwrap();
    let mut h = harness(app);
    h.state_mut().session.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    h.run_steps(4);
    h.state_mut().open_layer_editor(layers);
    h.run_steps(4);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(4);
    assert!(h.state().session.document().canvases().contains_key(&C), "undone");
    assert!(h.state().canvas == D && h.state().layer_editor.is_some());
}

/// Every control of the panel is inside the window and named, at the smallest size and the largest
/// interface size.
#[test]
fn the_panel_fits_the_smallest_window() {
    for (size, scale) in [(Vec2::new(640.0, 400.0), 1.0), (Vec2::new(640.0, 400.0), 2.0), (Vec2::new(1200.0, 850.0), 2.0)] {
        let mut h = Harness::builder().with_size(size / scale).with_pixels_per_point(scale).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
        h.run_steps(4);
        h.state_mut().sheet.open = true;
        h.run_steps(8);
        let window = Rect::from_min_size(Pos2::ZERO, (size / scale).to_pos2().to_vec2());
        for name in ["New canvas", "New sheet"] {
            let rect = h.get_by_role_and_label(Role::Button, name).rect();
            assert!(window.contains_rect(rect), "{name} at {size:?} x{scale}: {rect:?}");
        }
        assert!(crate::floating::shown(&h.ctx).iter().all(|(_, rect)| window.contains_rect(*rect)), "{size:?} x{scale}");
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_canvases_panel() {
    use crate::app::appearance::look_tests::{save_both, shell};
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    let project = |many: bool| {
        let mut app = app();
        for (canvas, n, title, text, pos) in [
            (C, 1, "Brief", "A fox crosses a field at dusk, seen from far away.", (0.0, 0.0)),
            (C, 2, "Mood", "Calm and a little cold. The light is almost gone.", (375.0, 0.0)),
            (C, 3, "Colours", "Rust, slate blue and pale yellow.", (0.0, 220.0)),
            (C, 4, "Camera", "One slow move from left to right.", (375.0, 220.0)),
            (D, 5, "Quiet", "Fog over the water.", (0.0, 0.0)),
            (D, 6, "Loud", "Rain on a tin roof.", (375.0, 0.0)),
        ] {
            let (id, pos) = (NodeId::from_bytes([n; 16]), json!({"x": pos.0, "y": pos.1}));
            // The first two are there already.
            let command = if n <= 2 { "node.move" } else { "node.create" };
            let params =
                if n <= 2 { json!({"canvas": canvas, "id": id, "pos": pos}) } else { json!({"canvas": canvas, "id": id, "kind": "source.text", "pos": pos}) };
            app.session.dispatch(command, &params).unwrap();
            app.session.dispatch("node.title", &json!({"canvas": canvas, "id": id, "title": title})).unwrap();
            app.session.dispatch("node.param_set", &json!({"canvas": canvas, "id": id, "name": "text", "value": {"type": "text", "value": text}})).unwrap();
        }
        let sheet = CanvasId::from_bytes([0x5a; 16]);
        app.session.dispatch("sheet.create", &json!({"canvas": sheet, "title": "Foxes at dusk"})).unwrap();
        app.session.dispatch("sheet.rows_add", &json!({"canvas": sheet, "seed": NodeId::from_bytes([0x5b; 16]), "prompts": ["a fox", "a vixen"]})).unwrap();
        for n in 1..=if many { 20_u8 } else { 1 } {
            let title = if n == 1 { "Storyboard for the autumn campaign, second round".to_owned() } else { format!("Shot {n}") };
            app.session.dispatch("canvas.create", &json!({"canvas": CanvasId::from_bytes([n; 16]), "title": title})).unwrap();
        }
        app
    };
    for (size, percent, at) in [
        (Vec2::new(1280.0, 800.0), 100, ""),
        (Vec2::new(640.0, 400.0), 100, "-small"),
        (Vec2::new(1280.0, 800.0), 200, "-200"),
        (Vec2::new(640.0, 400.0), 200, "-small-200"),
    ] {
        let scene = |app: NodeCraftApp| {
            let mut h = shell(app, size, crate::theme::ThemeKind::Dark);
            h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
            h.run_steps(8);
            h.state_mut().sheet.open = true;
            h.run_steps(20);
            // The cards stand left of the panel, or out of sight where it takes up the whole window.
            h.state_mut().view.pan += if size.x >= 1280.0 && percent == 100 { Vec2::new(-175.0, 0.0) } else { Vec2::new(0.0, 4000.0) };
            h.run_steps(4);
            h
        };
        let mut h = scene(project(false));
        save_both(&mut h, &folder, &format!("canvases{at}"));
        // In the smallest window it is the open one's menu that is in view.
        let menu = ["Options for Moods", "Options for Canvas"].into_iter().find(|name| h.query_by_role_and_label(Role::Button, name).is_some()).unwrap();
        h.get_by_role_and_label(Role::Button, menu).click();
        h.run_steps(20);
        save_both(&mut h, &folder, &format!("canvases-menu{at}"));
        h.key_press(egui::Key::Escape);
        h.run_steps(8);
        h.state_mut().name_canvas(D);
        h.run_steps(8);
        save_both(&mut h, &folder, &format!("canvases-rename{at}"));
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        h.state_mut().remove_canvas(D);
        h.run_steps(8);
        save_both(&mut h, &folder, &format!("canvases-removed{at}"));
        for (command, params) in [("canvas.remove", json!({"canvas": C})), ("edit.undo", json!({}))] {
            h.state_mut().session.dispatch(command, &params).unwrap();
            h.run_steps(8);
        }
        save_both(&mut h, &folder, &format!("canvases-back{at}"));
        let mut h = scene(project(true));
        save_both(&mut h, &folder, &format!("canvases-many{at}"));
        let mut h = scene(bare());
        h.state_mut().sheet.open = false;
        h.run_steps(8);
        save_both(&mut h, &folder, &format!("canvases-none{at}"));
    }
}

/// A card's menu that was asked for belongs to that card, not to one with its id in the next project: every new
/// project's first card has the same.
#[test]
fn a_cards_menu_doesnt_open_after_another_canvas_or_project_was() {
    let mut app = app();
    app.session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
    let mut h = harness(app);
    let ctx = h.ctx.clone();
    let at = h.state().viewport.center();
    h.state_mut().open_card_menu(&ctx, NodeId::from_bytes([1; 16]), at);
    h.state_mut().open_canvas(D);
    h.run_steps(4);
    h.state_mut().open_canvas(C);
    h.run_steps(4);
    assert!(!egui::Popup::is_any_open(&h.ctx));

    // A card of the next project can have the same id.
    let first = NodeId::from_bytes([3; 16]);
    let next_project = |h: &mut Harness<'static, NodeCraftApp>| {
        assert!(h.state_mut().start_new_project(true));
        let create = json!({"canvas": h.state().canvas, "id": first, "kind": "source.text", "pos": {"x": 0, "y": 0}});
        h.state_mut().session.dispatch("node.create", &create).unwrap();
        h.run_steps(4);
    };
    next_project(&mut h);
    h.state_mut().open_card_menu(&ctx, first, at);
    next_project(&mut h);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    // Asked for again, it opens.
    h.state_mut().open_card_menu(&ctx, first, at);
    h.run_steps(4);
    assert!(egui::Popup::is_any_open(&h.ctx));
}

/// New here means roomy: from the panel, and in a new project.
#[test]
fn canvases_made_here_have_room_for_tall_cards() {
    let mut app = app();
    app.session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
    let mut h = harness(app);
    assert!(h.state_mut().create_canvas(false));
    assert_eq!(h.state().card_heights(), nodecraft_graph::CardLayout::Roomy);
    assert!(h.state_mut().start_new_project(true));
    assert_eq!(h.state().card_heights(), nodecraft_graph::CardLayout::Roomy);
}

/// Kept private from a row's menu, it is marked in the list, its copy is private too, and each is one step to undo.
#[test]
fn a_canvas_is_kept_private_from_its_menu_and_its_copy_stays_private() {
    let mut h = harness(app());
    let private = |h: &Harness<'static, NodeCraftApp>| -> Vec<String> {
        h.state().listed_canvases().into_iter().filter(|row| h.state().is_private(row.id)).map(|row| row.title).collect()
    };
    let says = |h: &Harness<'static, NodeCraftApp>| h.get_by_role_and_label(Role::Button, "Moods").accesskit_node().description().unwrap_or_default();
    press(&mut h, "Canvases");
    press(&mut h, "Options for Moods");
    let row = h.get_by_role_and_label(Role::CheckBox, "Keep private");
    assert_ne!(row.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
    let at = row.rect().center();
    click(&mut h, at, egui::PointerButton::Primary);
    assert_eq!((private(&h), says(&h).as_str()), (vec!["Moods".to_owned()], "Private · 0 cards"));
    assert_eq!(notice(&h), "“Moods” is private: it stays with you when you share this project.");
    assert_eq!(h.state().canvas, C, "and nothing is opened");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.run_steps(4);
    assert!(private(&h).is_empty(), "nothing is shared, so nothing is asked");
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z);
    h.run_steps(4);
    assert_eq!(private(&h), ["Moods"]);

    press(&mut h, "Options for Moods");
    press(&mut h, "Duplicate");
    assert_eq!(private(&h), ["Moods", "Moods copy"], "the copy of a private canvas is private");

    // By keyboard, back again.
    h.get_by_role_and_label(Role::Button, "Options for Moods").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    let row = h.get_by_role_and_label(Role::CheckBox, "Keep private");
    assert_eq!(row.accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
    row.focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(4);
    assert_eq!((private(&h), says(&h).as_str()), (vec!["Moods copy".to_owned()], "0 cards"));

    // The palette's is for the open canvas.
    h.state_mut().canvas = C;
    assert!(h.state_mut().dispatch_palette_command("canvas.set_private"));
    assert_eq!(private(&h), ["Canvas", "Moods copy"]);
}
