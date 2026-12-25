//! The frame of the window: where its pieces are at every size, that everything the old bar opened
//! is still found by its old name and through the palette, and that no click falls through a bar.
use super::super::topbar_tests::{open_entry, reveal};
use super::*;
use crate::theme::ThemeKind;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::shell_view_cmds::View;

/// The desktop's usual window, a small one and the smallest, in points at 100 %.
const WINDOWS: [Vec2; 3] = [Vec2::new(1440.0, 900.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0)];
/// The interface sizes a person can set.
const SCALES: [f32; 8] = [0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

fn harness(size: Vec2, kind: ThemeKind) -> Harness<'static, NodeCraftApp> {
    let mut app = NodeCraftApp::headless().unwrap();
    app.theme = kind;
    with(app, size, kind)
}

fn with(app: NodeCraftApp, size: Vec2, kind: ThemeKind) -> Harness<'static, NodeCraftApp> {
    let mut h = Harness::builder().with_size(size).build_ui_state(
        move |ui, app: &mut NodeCraftApp| {
            crate::theme::apply(ui.ctx(), kind);
            app.show(ui);
        },
        app,
    );
    h.run_steps(4);
    h
}

fn assert_apart(frame: &Frame, viewport: Rect, what: &str) {
    let pieces: Vec<_> = frame.pieces().collect();
    for (at, (name, rect)) in pieces.iter().enumerate() {
        assert!(rect.is_finite() && viewport.contains_rect(*rect), "{what}: {name} {rect:?} leaves the window");
        for (other, theirs) in pieces.iter().skip(at + 1) {
            assert!(!rect.intersect(*theirs).is_positive(), "{what}: {name} {rect:?} lies on {other} {theirs:?}");
        }
        assert!(frame.room == Room::Tiny && *name == "rail" || !rect.intersect(frame.content).is_positive(), "{what}: {name} lies on the content");
    }
}

#[test]
fn the_pieces_stand_where_the_design_puts_them() {
    let t = ThemeKind::Dark.tokens();
    let wants =
        Wants { project: Want { full: 180.0, least: 120.0 }, actions: [200.0, 180.0, 140.0, 120.0, 80.0, 70.0, 60.0, 40.0], agent: true, ..Default::default() };
    let lay = |width: f32, height: f32, wants: &Wants| Frame::lay(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, height)), wants, t);
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
    for width in [1440.0, 1000.0] {
        let wide = lay(width, 700.0, &wants);
        assert_eq!((wide.project, wide.rail), (at(12.0, 12.0, 180.0, 44.0), Some(at(12.0, 68.0, 48.0, 297.0))));
        assert_eq!(wide.actions, at(width - 212.0, 12.0, 200.0, 44.0));
        assert_eq!(wide.content.min, Pos2::new(72.0, 68.0));
    }
    let small = lay(640.0, 400.0, &wants);
    assert_eq!((small.project, small.rail), (at(8.0, 8.0, 180.0, 36.0), Some(at(8.0, 52.0, 40.0, 253.0))));
    // Neither the agent's button nor the line above it in a host without one.
    assert_eq!(lay(1440.0, 900.0, &Wants { agent: false, ..wants }).rail, Some(at(12.0, 68.0, 48.0, 248.0)));
    let tiny = lay(320.0, 200.0, &wants);
    assert_eq!((tiny.room, tiny.rail), (Room::Tiny, Some(at(8.0, 152.0, 40.0, 40.0))));
    assert_eq!(lay(320.0, 200.0, &Wants { sheet: true, ..wants }).rail, None);
}

/// The chip of a tag filter becomes its sign before the run bar leaves out a number, and gives the
/// price its room.
#[test]
fn a_tag_filter_makes_way_for_what_runs_and_what_it_costs() {
    use crate::app::shell::run_bar::Fold;
    let t = ThemeKind::Dark.tokens();
    let wants = |chip| Wants {
        project: Want { full: 60.0, least: 60.0 },
        chip,
        actions: [400.0, 350.0, 300.0, 250.0, 200.0, 180.0, 160.0, 40.0],
        ..Default::default()
    };
    let lay = |width: f32, chip| Frame::lay(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 200.0)), &wants(chip), t);
    let chip = Some(Want { full: 90.0, least: 80.0 });
    let folds = |width: f32, chip| (lay(width, chip).fold, lay(width, chip).chip.map(|chip| chip.width()));
    assert_eq!(folds(320.0, None), (Fold::Few, None));
    assert_eq!(folds(400.0, chip), (Fold::Few, Some(90.0)));
    assert_eq!(folds(372.0, chip), (Fold::Few, Some(80.0)));
    assert_eq!(folds(330.0, chip), (Fold::Few, Some(36.0)));
    assert_eq!(folds(320.0, chip), (Fold::Signs, Some(36.0)));
    assert_eq!(folds(290.0, chip), (Fold::Cost, Some(36.0)));
}

#[test]
fn no_piece_lies_on_another_at_any_size() {
    let t = ThemeKind::Dark.tokens();
    let want = |full: f32, least: f32| Want { full, least };
    for project in [want(64.0, 64.0), want(180.0, 120.0), want(900.0, 210.0)] {
        for chip in [None, Some(want(130.0, 84.0))] {
            for actions in [[180.0, 150.0, 120.0, 100.0, 80.0, 70.0, 60.0, 40.0], [420.0, 360.0, 300.0, 180.0, 120.0, 100.0, 90.0, 40.0]] {
                for format in [None, Some(150.0)] {
                    for agent in [false, true] {
                        let wants = Wants { project, chip, actions, format, agent, ..Default::default() };
                        for width in (480..=1500).step_by(20) {
                            for height in [320.0, 400.0, 479.0, 480.0, 700.0, 900.0] {
                                let viewport = Rect::from_min_size(Pos2::new(7.0, 3.0), Vec2::new(width as f32, height));
                                assert_apart(&Frame::lay(viewport, &wants, t), viewport, &format!("{width} x {height}, {wants:?}"));
                            }
                        }
                    }
                }
            }
        }
    }
    // Hostile measures and windows never panic.
    for bad in [f32::NAN, f32::INFINITY, -5.0, 0.0] {
        let wants = Wants { project: want(bad, bad), chip: Some(want(bad, bad)), actions: [bad; 8], format: Some(bad), agent: true, ..Default::default() };
        for size in [Vec2::ZERO, Vec2::splat(1.0), Vec2::new(60.0, 900.0), Vec2::splat(700.0)] {
            let _ = Frame::lay(Rect::from_min_size(Pos2::ZERO, size), &wants, t);
        }
    }
}

/// With a filter on and several cards selected, which is all the frame can hold.
fn fill(h: &mut Harness<'static, NodeCraftApp>) {
    let ctx = h.ctx.clone();
    let app = h.state_mut();
    app.set_agent_open(false);
    app.dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags": [], "untagged": true})).unwrap();
    let canvas = app.canvas;
    let params = json!({"canvas": canvas, "id": NodeId::from_bytes([77; 16]), "kind": "source.text", "pos": {"x": 420.0, "y": 60.0}});
    app.session.dispatch("node.create", &params).unwrap();
    let nodes: Vec<NodeId> = app.session.document().canvases().get(&canvas).unwrap().nodes().keys().copied().collect();
    for node in nodes {
        app.selection.add(node);
    }
}

#[test]
fn the_drawn_pieces_are_apart_and_whole_at_every_window_and_interface_size() {
    for window in WINDOWS {
        for scale in SCALES {
            let size = window / scale;
            let mut h = harness(size, ThemeKind::Dark);
            for full in [false, true] {
                if full {
                    fill(&mut h);
                    h.run_steps(6);
                }
                let what = format!("{window:?} at {scale}, full {full}");
                let app = h.state();
                let frame = app.shell_frame();
                assert_apart(&frame, app.viewport, &what);
                let wide = size.x >= 720.0 && size.y >= 480.0;
                assert_eq!(frame.room == Room::Wide, wide, "{what}");
                // What stands in a bar stays in it, and is found there by its name.
                let inside = |name: &str, piece: Rect| {
                    let rect = h.get_by_role_and_label(Role::Button, name).rect();
                    assert!(piece.expand(0.6).contains_rect(rect), "{what}: {name} {rect:?} leaves {piece:?}");
                };
                inside("File", frame.project);
                // A panel that fills the smallest window takes the button's corner too.
                if frame.room != Room::Tiny || !app.navigation.covered {
                    inside("+ Add card", frame.rail.unwrap());
                }
                if frame.room != Room::Tiny {
                    for name in ["Search (Ctrl+F)", "Techniques", "Elements", "Canvases", "Comments"] {
                        inside(name, frame.rail.unwrap());
                    }
                }
                if full {
                    let matches = app.tag_filter.results.len();
                    inside(&format!("Tag filter ({matches} matches)"), frame.chip.unwrap());
                    inside("Clear the tag filter", frame.chip.unwrap());
                    if let Some(format) = frame.format {
                        inside("Format selection", format);
                    }
                    assert_eq!(frame.format.is_none(), frame.room == Room::Tiny, "{what}");
                }
                for name in ["Queue", "Share", "Run changed (Ctrl+Enter)"] {
                    if h.query_by_role_and_label(Role::Button, name).is_some() {
                        inside(name, frame.actions);
                    }
                }
                // Panels and fitted cards keep clear of all of them.
                let area = app.floating_bounds().area;
                let usable = app.usable_canvas(app.theme.tokens());
                for (name, rect) in frame.pieces().filter(|(name, _)| frame.room != Room::Tiny || *name != "rail") {
                    assert!(!rect.intersect(area).is_positive() && !rect.intersect(usable).is_positive(), "{what}: {name}");
                }
            }
        }
    }
}

/// Every entry of the bars of before, by the name it had there, and whether what it opens is open.
type Opened = fn(&NodeCraftApp) -> bool;
const ENTRIES: [(&str, View, Opened); 13] = [
    ("Canvases", View::Sheets, |app| app.sheet.open),
    ("Techniques", View::Techniques, |app| app.library.open),
    ("Elements", View::Elements, |app| app.element_library.open),
    ("Queue", View::Queue, |app| app.queue_open),
    ("Budgets", View::Budgets, |app| app.budgets.open),
    ("Spending", View::Spending, |app| app.spending.open()),
    ("Versions…", View::Versions, |app| app.versions.open),
    ("API keys", View::ApiKeys, |app| app.keys.open),
    ("ComfyUI", View::Comfy, |app| app.comfy_server.open),
    ("Plugins", View::Plugins, |app| app.plugin_panel.open),
    ("Automation", View::Automation, |app| app.automation.open),
    ("Settings (Ctrl+,)", View::Settings, |app| app.settings.open),
    ("Share", View::Share, |app| app.sharing.as_ref().is_some_and(|sharing| sharing.panel.open)),
];

#[test]
fn every_old_entry_is_there_by_its_old_name_at_every_size() {
    for size in WINDOWS.into_iter().chain([Vec2::new(320.0, 200.0)]) {
        for (name, _, opened) in ENTRIES {
            let mut h = harness(size, ThemeKind::Dark);
            if name == "Automation" {
                continue;
            }
            reveal(&mut h, name);
            let button = h.get_by_role_and_label(Role::Button, name);
            // Off in this shell, which has no host for them.
            if button.accesskit_node().is_disabled() {
                assert!(matches!(name, "Queue" | "Share" | "ComfyUI" | "Plugins"), "{name} at {size:?}");
                continue;
            }
            button.click();
            h.run_steps(8);
            assert!(opened(h.state()), "{name} at {size:?}: {:?}", h.state().notice);
            assert!(!h.state().files.menu_open(), "{name}: choosing it closes the menu");
        }
        for name in ["Tag filter", "Search (Ctrl+F)", "Comments", "Keyboard shortcuts"] {
            let mut h = harness(size, ThemeKind::Dark);
            open_entry(&mut h, name);
            h.run_steps(8);
            let app = h.state();
            assert!(app.tag_filter.open || app.search.open || app.comments.open || app.shortcuts_open, "{name} at {size:?}: {:?}", app.notice);
        }
    }
}

/// With every entry there can be, the project menu shows all its rows in a window 720 high.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_project_menu_fits_a_window_720_high() {
    let mut app = NodeCraftApp::headless().unwrap();
    crate::app::automation::tests::install_fake(&mut app);
    let mut h = with(app, Vec2::new(1280.0, 720.0), ThemeKind::Dark);
    open_entry(&mut h, "File");
    h.run_steps(8);
    let menu = egui::AreaState::load(&h.ctx, super::project_menu::file_popup_id()).unwrap().rect();
    for name in ["New project (Ctrl+N)", "Open… (Ctrl+O)", "Versions…", "Copies and backups", "Budgets", "Spending", "Automation", "Settings (Ctrl+,)", "Help"]
    {
        let row = h.get_by_role_and_label(Role::Button, name).rect();
        assert!(menu.contains_rect(row) && h.state().viewport.contains_rect(row), "{name} {row:?} is outside {menu:?}");
    }
}

/// A menu of the project menu opens beside it or over it, never over the bar above.
#[test]
fn the_project_menus_own_menus_leave_the_bar_free() {
    for size in [Vec2::new(1280.0, 720.0), Vec2::new(640.0, 400.0), Vec2::new(480.0, 320.0), Vec2::new(320.0, 240.0)] {
        for name in ["Appearance", "Help"] {
            let mut h = harness(size, ThemeKind::Dark);
            open_entry(&mut h, "File");
            h.run_steps(8);
            h.get_by_role_and_label(Role::Button, name).scroll_to_me();
            h.run_steps(30);
            h.get_by_role_and_label(Role::Button, name).click();
            h.run_steps(8);
            let first = if name == "Help" { (Role::Button, "Keyboard shortcuts") } else { (Role::RadioButton, "Dark theme") };
            let row = h.get_by_role_and_label(first.0, first.1).rect();
            let bar = h.state().shell_frame().project;
            // With the edge of the menu around it.
            assert!(row.top() - 5.0 >= bar.bottom(), "{name} at {size:?}: {row:?} lies over the bar {bar:?}");
            assert!(h.ctx.content_rect().contains_rect(row), "{name} at {size:?}: {row:?}");
        }
    }
}

#[test]
fn every_old_entry_opens_from_the_palette() {
    let mut h = harness(WINDOWS[0], ThemeKind::Dark);
    for (name, view, opened) in ENTRIES {
        if h.state().session.enabled(view.id(), &json!({})).is_err() {
            assert!(matches!(view, View::Share | View::Automation), "{name} isn't in this host");
            continue;
        }
        let entries = h.state().palette_entries();
        let entry = entries.iter().find(|entry| entry.target == palette::Target::Command(view.id())).unwrap();
        assert_eq!(entry.label, name.trim_end_matches('…').trim_end_matches(" (Ctrl+,)"));
        h.state_mut().session.dispatch(view.id(), &json!({})).unwrap();
        h.run_steps(6);
        let app = h.state();
        // What this shell can't open it says so about.
        assert!(opened(app) || (matches!(view, View::Queue | View::Comfy | View::Plugins) && app.notice.is_some()), "{name}: {:?}", app.notice);
        // Asked for again it stays.
        h.state_mut().session.dispatch(view.id(), &json!({})).unwrap();
        h.run_steps(4);
        assert!(opened(h.state()) || matches!(view, View::Queue | View::Comfy | View::Plugins), "{name} closed");
    }
    for (id, label) in [("canvas.search_open", "Search canvas"), ("canvas.tag_filter_open", "Open tag filter"), ("canvas.comments_toggle", "Show discussions")]
    {
        let ctx = h.ctx.clone();
        let entries = h.state_mut().live_palette_entries(&ctx);
        assert!(entries.iter().any(|entry| entry.target == palette::Target::Command(id) && entry.label == label), "{label}");
    }
    // Chosen the way a person does, from the `+` in the rail.
    for (label, opened) in
        [("Search canvas", (|app| app.search.open) as Opened), ("Open tag filter", |app| app.tag_filter.open), ("Show discussions", |app| app.comments.open)]
    {
        let mut h = harness(WINDOWS[0], ThemeKind::Dark);
        h.get_by_label("+ Add card").click();
        h.run_steps(4);
        h.event(egui::Event::Text(label.into()));
        h.run_steps(4);
        h.key_press(egui::Key::Enter);
        h.run_steps(6);
        assert!(opened(h.state()), "{label}: {:?}", h.state().notice);
    }
    h.state_mut().session.dispatch(View::ProjectMenu.id(), &json!({})).unwrap();
    h.run_steps(4);
    assert!(h.state().files.menu_open());
    assert!(h.query_by_label("Open… (Ctrl+O)").is_some());
}

/// The palette lists Open as app, and says what it needs while nothing is selected.
#[test]
fn open_as_app_says_in_the_palette_what_to_select() {
    let h = harness(WINDOWS[0], ThemeKind::Dark);
    let entries = h.state().palette_entries();
    let entry = entries.iter().find(|entry| entry.target == palette::Target::Command(View::App.id())).unwrap();
    assert_eq!((entry.label.as_str(), entry.unavailable.is_some()), ("Open as app", true));
    assert!(entry.description().starts_with("Select one Technique"), "{}", entry.description());
}

#[test]
fn the_agents_button_asks_the_host_and_only_where_there_is_an_agent() {
    let mut h = harness(WINDOWS[0], ThemeKind::Dark);
    assert!(h.query_by_role_and_label(Role::Button, "Agent").is_none());
    assert!(h.state().session.enabled(View::Agent.id(), &json!({})).is_err());
    h.state_mut().set_agent_open(false);
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Agent").click();
    h.run_steps(4);
    assert!(h.state_mut().take_agent_toggle() && !h.state_mut().take_agent_toggle());
    h.state_mut().session.dispatch(View::Agent.id(), &json!({})).unwrap();
    h.run_steps(4);
    assert!(h.state_mut().take_agent_toggle());
}

/// A press anywhere on a bar, on a button or beside one, never reaches the canvas or a card under it.
#[test]
fn no_click_falls_through_a_piece() {
    for size in WINDOWS.into_iter().chain([Vec2::new(320.0, 200.0)]) {
        let mut h = harness(size, ThemeKind::Dark);
        fill(&mut h);
        h.run_steps(6);
        let frame = h.state().shell_frame();
        let selected = h.state().selection.nodes().clone();
        let view = h.state().view;
        let revision = h.state().session.revision();
        for (name, rect) in frame.pieces() {
            // The very edge, where no button is.
            for at in [rect.left_top() + Vec2::new(rect.width() / 2.0, 1.5), rect.left_bottom() + Vec2::new(rect.width() / 2.0, -1.5)] {
                h.drag_at(at);
                h.run_steps(1);
                h.hover_at(at + Vec2::new(1.0, 0.0));
                h.run_steps(1);
                h.drop_at(at + Vec2::new(1.0, 0.0));
                h.run_steps(2);
                h.key_press(egui::Key::Escape);
                h.run_steps(2);
                let app = h.state();
                assert_eq!(app.view, view, "{name} at {size:?}: the canvas moved");
                assert_eq!(app.session.revision(), revision, "{name} at {size:?}");
                assert!(app.palette.is_none() && app.marquee.is_none(), "{name} at {size:?}");
                h.state_mut().selection = Default::default();
                for id in &selected {
                    h.state_mut().selection.add(*id);
                }
                h.run_steps(2);
            }
        }
    }
}

/// A panel taken out of the dock and put over the map has that room: the map is drawn over panels.
#[test]
fn the_map_gives_way_to_a_panel_that_reaches_it() {
    let mut h = harness(WINDOWS[1], ThemeKind::Dark);
    h.state_mut().navigation.visible = true;
    open_entry(&mut h, "Budgets");
    h.run_steps(8);
    assert!(h.query_by_label("Hide map").is_some(), "beside the dock it stays");
    let header = egui::AreaState::load(&h.ctx, egui::Id::new("nodecraft.budgets")).unwrap().rect().left_top() + Vec2::new(60.0, 16.0);
    h.drag_at(header);
    for by in [Vec2::new(-40.0, 40.0), Vec2::new(-40.0, 500.0)] {
        h.run_steps(2);
        h.hover_at(header + by);
    }
    h.run_steps(2);
    h.drop_at(header + Vec2::new(-40.0, 500.0));
    h.run_steps(8);
    assert!(h.state().shell.dock.holder().is_none());
    assert!(h.query_by_label("Hide map").is_none());
    let save = h.get_by_role_and_label(Role::Button, "Save").rect().center();
    assert_eq!(h.ctx.layer_id_at(save).map(|layer| layer.order), Some(crate::floating::PANEL_ORDER), "nothing lies on Save");
    h.state_mut().budgets.open = false;
    h.run_steps(8);
    assert!(h.query_by_label("Hide map").is_some(), "and comes back");
}

#[test]
fn the_chip_shows_a_filter_and_clears_it() {
    let mut h = harness(WINDOWS[0], ThemeKind::Dark);
    assert!(h.query_by_role_and_label(Role::Button, "Clear the tag filter").is_none());
    let ctx = h.ctx.clone();
    h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags": [], "untagged": true})).unwrap();
    h.run_steps(4);
    let name = format!("Tag filter ({} matches)", h.state().tag_filter.results.len());
    h.get_by_role_and_label(Role::Button, &name).click();
    h.run_steps(4);
    assert!(h.state().tag_filter.open);
    h.get_by_role_and_label(Role::Button, "Clear the tag filter").click();
    h.run_steps(4);
    assert!(!h.state().tag_filter.active() && h.query_by_role_and_label(Role::Button, "Clear the tag filter").is_none());
}

/// A project kept in a file, with room for its recovery copy.
fn kept(dir: &std::path::Path) -> NodeCraftApp {
    let storage = storage::StorageSetup { recovery: dir.join("journal"), locks: None, open: None };
    let mut app = NodeCraftApp::with_services_and_storage(Default::default(), storage).unwrap();
    app.session.dispatch("file.save_as", &json!({"location": dir.join("Dune film.ncraft")})).unwrap();
    app
}

/// Nearly fills what a project can hold, with pictures only undo keeps.
fn nearly_full(app: &mut NodeCraftApp) {
    use nodecraft_types::{AssetRef, MediaMeta, Value};
    for n in 0..22_u32 {
        let id = NodeId::from_bytes([100 + n as u8; 16]);
        let list = (0..39_u32).map(|at| {
            let hash = app.session.import_asset(&(n * 39 + at).to_le_bytes()).unwrap();
            Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() })
        });
        let mut node = nodecraft_graph::Node::new(id, "source.text");
        node.params.insert("pictures".into(), Value::List(list.collect()));
        app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": node})).unwrap();
        app.session.dispatch("node.remove", &json!({"canvas": app.canvas, "id": id})).unwrap();
    }
}

#[test]
fn the_project_bar_says_whose_project_it_is_and_whether_it_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = with(kept(dir.path()), WINDOWS[0], ThemeKind::Dark);
    let value = |h: &Harness<'static, NodeCraftApp>, name: &str| h.get_by_role_and_label(Role::Button, name).accesskit_node().value();
    let wide = |h: &Harness<'static, NodeCraftApp>| h.state().shell_frame().project.width();
    assert_eq!(value(&h, "File").as_deref(), Some("Dune film, saved"));
    let saved = wide(&h);
    let canvas = h.state().canvas;
    h.state_mut()
        .session
        .dispatch("node.create", &json!({"canvas": canvas, "id": NodeId::from_bytes([9; 16]), "kind": "source.text", "pos": {"x": 0.0, "y": 0.0}}))
        .unwrap();
    h.run_steps(4);
    assert_eq!(value(&h, "File").as_deref(), Some("Dune film, not saved"));
    let unsaved = wide(&h);
    nearly_full(h.state_mut());
    h.run_steps(4);
    assert_eq!(value(&h, "File (storage 83% full)").as_deref(), Some("Dune film, not saved"));
    assert!(saved < unsaved && unsaved < wide(&h), "each has its room");
}

/// Small windows leave out only what is in order.
#[test]
fn what_matters_about_the_project_shows_at_every_size() {
    let words = |state, storage: Option<&str>| project_bar::Words {
        name: "Dune film".into(),
        state,
        unsaved: state == Some("Not saved"),
        read_only: state == Some("Read-only"),
        storage: storage.map(str::to_owned),
    };
    let h = harness(WINDOWS[0], ThemeKind::Dark);
    let mut widths = Vec::new();
    let t = ThemeKind::Dark.tokens();
    egui::Area::new(egui::Id::new("measure")).show(&h.ctx, |ui| {
        for room in [Room::Wide, Room::Small, Room::Tiny] {
            let all = [words(None, None), words(Some("Saved"), None), words(Some("Not saved"), None), words(Some("Not saved"), Some("83% full"))];
            widths.push(all.map(|words| words.want(ui, room, t).full));
            let read_only = words(Some("Read-only"), None).want(ui, room, t).full;
            assert!(read_only > words(Some("Saved"), None).want(ui, room, t).full, "{room:?}: in words, or as a dot");
        }
    });
    let [wide, small, tiny] = widths[..] else { panic!("three sizes") };
    assert!(wide[0] < wide[1] && wide[1] < wide[2] && wide[2] < wide[3]);
    assert!(small[0] == small[1] && small[1] < small[2] && small[2] < small[3]);
    assert!(tiny[0] == tiny[1] && tiny[1] < tiny[2] && tiny[2] < tiny[3]);
}

/// Pictures to look at: `NODECRAFT_SHELL_SHOTS=<folder> cargo test … render_the_frame -- --ignored`.
#[test]
#[ignore = "writes pictures for a person to look at"]
fn render_the_frame() {
    let Some(root) = std::env::var_os("NODECRAFT_SHELL_SHOTS").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&root).unwrap();
    for kind in [ThemeKind::Dark, ThemeKind::Light] {
        for size in WINDOWS.into_iter().chain([Vec2::new(320.0, 200.0)]) {
            let mut app = NodeCraftApp::headless().unwrap();
            app.theme = kind;
            let mut h = Harness::builder().wgpu().with_size(size).with_pixels_per_point(2.0).build_ui_state(
                move |ui, app: &mut NodeCraftApp| {
                    app.look.set_theme(if kind == ThemeKind::Light { Theme::Light } else { Theme::Dark });
                    app.show(ui);
                },
                app,
            );
            h.state_mut().set_agent_open(false);
            h.run_steps(6);
            let save = |h: &mut Harness<'static, NodeCraftApp>, what: &str| {
                h.run_steps(8);
                h.render().unwrap().save(root.join(format!("{kind:?}-{}x{}-{what}.png", size.x, size.y))).unwrap();
            };
            save(&mut h, "rest");
            open_entry(&mut h, "File");
            save(&mut h, "menu");
            h.key_press(egui::Key::Escape);
            h.run_steps(2);
            fill(&mut h);
            save(&mut h, "full");
            open_entry(&mut h, "Budgets");
            save(&mut h, "budgets");
            h.state_mut().navigation.visible = true;
            save(&mut h, "map");
            h.state_mut().navigation.visible = false;
            use crate::app::notices::NoticeKind;
            h.state_mut().notice =
                h.state_mut().notices.with_action(NoticeKind::Error, "The provider is busy. Nothing was charged.", "Show card", "canvas.fit_all");
            save(&mut h, "notice-beside");
            h.state_mut().budgets.open = false;
            h.state_mut().notify(NoticeKind::Success, "Saved 2 results to the folder.");
            save(&mut h, "notices");
            open_entry(&mut h, "File");
            h.run_steps(4);
            reveal(&mut h, "Appearance");
            if let Some(row) = h.query_by_role_and_label(Role::Button, "Appearance") {
                row.scroll_to_me();
                h.run_steps(30);
            }
            h.get_by_role_and_label(Role::Button, "Appearance").click();
            save(&mut h, "appearance");
        }
        for size in WINDOWS.into_iter().chain([Vec2::new(320.0, 200.0)]) {
            let dir = tempfile::tempdir().unwrap();
            let app = kept(dir.path());
            app.look.set_theme(if kind == ThemeKind::Light { Theme::Light } else { Theme::Dark });
            let build = |ui: &mut egui::Ui, app: &mut NodeCraftApp| app.show(ui);
            let mut h = Harness::builder().wgpu().with_size(size).with_pixels_per_point(2.0).build_ui_state(build, app);
            h.state_mut().set_agent_open(true);
            let save = |h: &mut Harness<'static, NodeCraftApp>, what: &str| {
                h.run_steps(8);
                h.render().unwrap().save(root.join(format!("{kind:?}-{}x{}-{what}.png", size.x, size.y))).unwrap();
            };
            save(&mut h, "saved");
            nearly_full(h.state_mut());
            h.run_steps(4);
            open_entry(&mut h, "File (storage 83% full)");
            save(&mut h, "storage");
            h.key_press(egui::Key::Escape);
            h.run_steps(2);
            let sheet = CanvasId::from_bytes([31; 16]);
            h.state_mut().session.dispatch("sheet.create", &json!({"canvas": sheet, "title": "Shots"})).unwrap();
            let rows = json!({"canvas": sheet, "seed": NodeId::from_bytes([32; 16]), "prompts": ["Dunes at dawn", "Dunes at noon"]});
            let _ = h.state_mut().session.dispatch("sheet.rows_add", &rows);
            h.state_mut().open_canvas(sheet);
            save(&mut h, "sheet");
        }
    }
}
