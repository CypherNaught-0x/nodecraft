//! Small windows (#1115): at the desktop's smallest window, a small laptop window and a full one,
//! the navigation panel leaves the canvas mostly clear, and the panels and windows opened from the
//! shell stay on the screen. Where the bars and the rail are is in `shell::tests`.
use super::panel_check::{check_menu, check_open_panels};
use super::topbar_tests::open_entry;
use super::*;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

/// The desktop app's smallest window, a small laptop window and its default window.
const SIZES: [Vec2; 3] = [Vec2::new(640.0, 400.0), Vec2::new(800.0, 520.0), Vec2::new(1440.0, 900.0)];

fn harness(size: Vec2, kind: crate::theme::ThemeKind) -> Harness<'static, NodeCraftApp> {
    let mut app = NodeCraftApp::headless().unwrap();
    app.theme = kind;
    let mut h = Harness::builder().with_size(size).build_ui_state(
        move |ui, app: &mut NodeCraftApp| {
            crate::theme::apply(ui.ctx(), kind);
            app.show(ui);
        },
        app,
    );
    h.run();
    h
}

#[test]
fn the_zoom_pill_and_the_map_leave_most_of_the_canvas_clear() {
    for size in SIZES {
        let mut h = harness(size, crate::theme::ThemeKind::Dark);
        let t = h.state().theme.tokens();
        let viewport = h.state().viewport;
        assert!(!h.state().navigation.visible, "{size:?}: the map is closed until it is opened");
        let closed = crate::navigation::layout(viewport, false, t);
        assert!(closed.overlay.area() / viewport.area() <= 0.05, "{size:?}: the pill is small");
        // The map needs room; the zoom and Fit stay without it.
        let short = viewport.height() < t.minimap_hide_height;
        assert_eq!(h.query_by_role_and_label(Role::Button, "Show map").is_none(), short, "{size:?}");
        if !short {
            h.get_by_label("Show map").click();
            h.run();
            assert!(h.query_by_role_and_label(Role::Button, "Hide map").is_some(), "{size:?}");
        }
        let layout = crate::navigation::layout(viewport, true, t);
        assert_eq!(layout.map_shown, !short, "{size:?}");
        let cover = layout.overlay.area() / viewport.area();
        assert!(cover <= 0.15, "{size:?}: the map and the pill cover {:.0}% of the canvas", cover * 100.0);
        assert!(viewport.contains_rect(layout.overlay), "{size:?}");
        assert!(!layout.map.intersect(layout.toolbar).is_positive(), "{size:?}: the map lies over the pill");
        let mut cells = Vec::new();
        for label in ["Fit all", "Fit selected", "100%"] {
            let rect = h.get_by_label(label).rect();
            assert!(layout.toolbar.expand(1.0).contains_rect(rect), "{size:?}: {label} {rect:?} leaves the pill {:?}", layout.toolbar);
            cells.push(rect);
        }
        for (i, a) in cells.iter().enumerate() {
            for b in cells.iter().skip(i + 1) {
                assert!(!a.intersect(*b).is_positive(), "{size:?}: the pill's buttons cross");
            }
        }
    }
}

/// The widest zoom there is, in the largest letters, stays inside the pill.
#[test]
fn every_zoom_fits_the_pill() {
    for zoom in [crate::canvas::MIN_ZOOM, 1.0, crate::canvas::MAX_ZOOM] {
        let mut h = harness(SIZES[2], crate::theme::ThemeKind::Dark);
        h.state_mut().view.zoom = zoom;
        h.run();
        let t = h.state().theme.tokens();
        let pill = crate::navigation::layout(h.state().viewport, false, t).toolbar;
        let rect = h.get_by_label(&format!("{:.0}%", zoom * 100.0)).rect();
        assert!(pill.contains_rect(rect), "{zoom}: {rect:?} in {pill:?}");
    }
}

/// The run bar says less where it has less room, and never more than the size of the window allows.
#[test]
fn the_run_bar_takes_the_first_step_that_fits() {
    use shell::Room;
    use shell::run_bar::{Fold, fit};
    let steps = [500.0, 420.0, 300.0, 200.0, 150.0, 130.0, 110.0, 40.0];
    assert_eq!(fit(&steps, Room::Wide, 500.0), (Fold::Full, 500.0));
    assert_eq!(fit(&steps, Room::Wide, 499.0), (Fold::Alone, 420.0));
    assert_eq!(fit(&steps, Room::Wide, 199.0), (Fold::Few, 150.0));
    assert_eq!(fit(&steps, Room::Wide, 149.0), (Fold::Signs, 130.0));
    assert_eq!(fit(&steps, Room::Wide, 129.0), (Fold::Cost, 110.0));
    assert_eq!(fit(&steps, Room::Small, 900.0), (Fold::Icons, 300.0));
    assert_eq!(fit(&steps, Room::Tiny, 900.0), (Fold::Few, 150.0));
    // With no room at all it is the last step, and hostile widths never panic.
    assert_eq!(fit(&steps, Room::Wide, -3.0), (Fold::Least, 40.0));
    assert_eq!(fit(&[f32::NAN; 8], Room::Wide, f32::NAN).0, Fold::Least);
}

#[test]
fn panels_and_windows_stay_on_screen_at_every_size() {
    for size in SIZES {
        let mut h = harness(size, crate::theme::ThemeKind::Dark);
        for label in ["Techniques", "Budgets", "Spending", "Versions…", "API keys"] {
            open_entry(&mut h, label);
            h.run_steps(12);
            check_open_panels(&h, &format!("{label} at {size:?}"));
            open_entry(&mut h, label);
            h.run_steps(12);
        }
        open_entry(&mut h, "File");
        h.run_steps(4);
        check_menu(&h, shell::project_menu::file_popup_id(), &format!("File menu at {size:?}"));
        h.key_press(egui::Key::Escape);
        h.run();
    }
}

/// #1123: File, the project bar, opens the project menu below it at 640 × 400; Open recent lists the recent projects; Escape closes the menu and doesn't also clear the canvas selection.
#[test]
fn file1123_menu_opens_below_file_lists_recent_and_escape_closes_only_it() {
    let mut app = NodeCraftApp::headless().unwrap();
    // Absolute on every platform; the files needn't exist to be listed.
    for name in ["Public forest.ncraft", "Public river.ncraft"] {
        app.files.projects.remember(std::env::temp_dir().join(name).to_str().unwrap());
    }
    let mut h = Harness::builder().with_size(SIZES[0]).build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            crate::theme::apply(ui.ctx(), crate::theme::ThemeKind::Dark);
            app.show(ui);
        },
        app,
    );
    h.run();
    let node = *h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().keys().next().unwrap();
    h.state_mut().selection.only(node);
    let file = h.get_by_role_and_label(Role::Button, "File").rect();
    let bar = h.state().shell_frame().project;
    assert!(bar.contains_rect(file), "File is the project bar: {file:?} {bar:?}");
    open_entry(&mut h, "File");
    h.run_steps(4);
    assert!(h.state().files.menu_open());
    check_menu(&h, shell::project_menu::file_popup_id(), "File menu at 640 × 400");
    let open = h.get_by_label("Open… (Ctrl+O)").rect();
    let menu = egui::AreaState::load(&h.ctx, shell::project_menu::file_popup_id()).unwrap().rect();
    assert!((menu.top() - bar.bottom() - 4.0).abs() < 0.6 && open.top() > menu.top(), "it opens just below the bar: {menu:?} {bar:?}");
    assert!(menu.bottom() <= 392.6, "it keeps the margin of the frame below it: {menu:?}");
    // Submenus are rows like the others: the words of all of them start in one column.
    for label in ["Open recent", "Appearance", "Save (Ctrl+S)", "Save as… (Ctrl+Shift+S)"] {
        let row = h.get_by_label(label).rect();
        assert_eq!((row.x_range(), row.height()), (open.x_range(), 32.0), "{label}");
    }
    for label in ["New project (Ctrl+N)", "Save (Ctrl+S)", "Save as… (Ctrl+Shift+S)", "Versions…", shell::project_menu::COPIES] {
        h.get_by_label(label);
    }
    let screen = h.ctx.content_rect();
    // What is needed rarely has a menu of its own, which stays inside this window too.
    h.get_by_label(shell::project_menu::COPIES).click();
    h.run_steps(4);
    for label in ["Save a copy…", "Save workflow results…", "Import folder…", "Back up…", "Restore a backup…", "Recovery copies…"] {
        let rect = h.get_by_label(label).rect();
        assert!(screen.contains_rect(rect), "{label} {rect:?} leaves the window");
    }
    h.get_by_label("Open recent").click();
    h.run_steps(4);
    for label in ["Public river.ncraft", "Public forest.ncraft", "Clear recent projects"] {
        let rect = h.get_by_label(label).rect();
        assert!(screen.contains_rect(rect), "{label} {rect:?} leaves the window");
    }
    assert!(!h.get_by_label("Clear recent projects").accesskit_node().is_disabled());
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(!h.state().files.menu_open());
    assert!(h.query_by_label("Open… (Ctrl+O)").is_none() && h.query_by_label("Public river.ncraft").is_none());
    assert!(h.state().selection.nodes().contains(&node), "Escape closed the menu without reaching the canvas");
}

/// #1123: the Tag filter entry opens the existing tag panel below the bars, and while a filter is
/// active a chip beside the project bar carries the match count, in words and in its accessible name.
#[test]
fn tags1123_the_tag_filter_entry_opens_the_panel_and_counts_matches() {
    let mut h = harness(SIZES[2], crate::theme::ThemeKind::Dark);
    open_entry(&mut h, "Tag filter");
    h.run();
    assert!(h.state().tag_filter.open);
    assert!(h.state().tag_rect().top() >= h.state().shell_frame().project.bottom(), "the panel opens below the bars");
    h.get_by_label("Tag filter · highlight matches");
    // The entry closes it again.
    open_entry(&mut h, "Tag filter");
    h.run();
    assert!(!h.state().tag_filter.open);
    // An active filter: every untagged card matches.
    let ctx = h.ctx.clone();
    h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags":[],"untagged":true})).unwrap();
    h.run();
    assert!(h.state().tag_filter.active());
    let matches = h.state().tag_filter.results.len();
    assert!(matches > 0);
    let name = format!("Tag filter ({matches} matches)");
    let chip = h.get_by_role_and_label(Role::Button, &name).rect();
    assert!(h.state().shell_frame().chip.unwrap().contains_rect(chip));
}

/// #1116: the Shared parameters panel stays pinned on the screen at 640 × 400; it closes when
/// Escape clears the selection it edits.
#[test]
fn dialogs1116_shared_parameters_stay_on_screen_and_go_with_the_selection() {
    let mut h = harness(SIZES[0], crate::theme::ThemeKind::Dark);
    let canvas = h.state().canvas;
    let mut nodes = std::collections::BTreeSet::new();
    for n in [201, 202] {
        let node = nodecraft_graph::Node::new(NodeId::from_bytes([n; 16]), "source.text");
        h.state_mut().session.dispatch("node.add", &serde_json::json!({"canvas": canvas, "node": node})).unwrap();
        nodes.insert(node.id);
    }
    h.state_mut().selection.replace(nodes);
    h.run_steps(4);
    let panel = h.get_by_role_and_label(Role::Window, "Shared parameters").rect();
    let screen = h.ctx.content_rect();
    assert!(screen.contains_rect(panel), "{panel:?} leaves the window {screen:?}");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().selection.nodes().is_empty());
    assert!(h.query_by_role_and_label(Role::Window, "Shared parameters").is_none());
}

/// #1123: in the narrowest window the project bar is still there, and its menu opens below it, on
/// the screen.
#[test]
fn file1123_is_there_in_the_narrowest_window() {
    let mut h = harness(Vec2::new(150.0, 400.0), crate::theme::ThemeKind::Dark);
    let bar = h.get_by_role_and_label(Role::Button, "File").rect();
    open_entry(&mut h, "File");
    h.run_steps(4);
    assert!(h.state().files.menu_open());
    check_menu(&h, shell::project_menu::file_popup_id(), "File menu at 150 × 400");
    assert!(h.get_by_label("Open… (Ctrl+O)").rect().top() >= bar.bottom(), "it opens below the bar");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(!h.state().files.menu_open());
}

/// #1123: with the most recent projects listed (16), at 640 × 400 and at 200 % interface size,
/// the File menu stays below File and on the screen, and Open recent scrolls so Clear recent
/// projects can be reached.
#[test]
fn file1123_a_full_recent_list_scrolls_in_a_short_window() {
    for percent in [100, 200] {
        let mut app = NodeCraftApp::headless().unwrap();
        for n in 0..16 {
            app.files.projects.remember(std::env::temp_dir().join(format!("Public project {n:02}.ncraft")).to_str().unwrap());
        }
        assert_eq!(app.files.projects.recent().len(), 16);
        let mut h = Harness::builder().with_size(SIZES[0]).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        h.run();
        h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
        h.run();
        let what = format!("{percent} %");
        let file = h.get_by_role_and_label(Role::Button, "File").rect();
        open_entry(&mut h, "File");
        h.run_steps(4);
        check_menu(&h, shell::project_menu::file_popup_id(), &format!("File menu at {what}"));
        let menu = egui::AreaState::load(&h.ctx, shell::project_menu::file_popup_id()).unwrap().rect();
        assert!(menu.top() >= file.bottom() - 1.0, "{what}: the menu {menu:?} stays below File {file:?}");
        // At 200 % the menu has room for three rows under what is wrong with the storage, and scrolls.
        h.get_by_label("Open recent").scroll_to_me();
        h.run_steps(8);
        h.get_by_label("Open recent").click();
        h.run_steps(4);
        let screen = h.ctx.content_rect();
        h.get_by_label("Clear recent projects").scroll_to_me();
        h.run_steps(12);
        let clear = h.get_by_label("Clear recent projects").rect();
        assert!(screen.expand(1.0).contains_rect(clear), "{what}: Clear recent projects {clear:?} leaves {screen:?}");
        h.get_by_label("Clear recent projects").click();
        h.run();
        assert!(h.state().files.projects.recent().is_empty(), "{what}: Clear was reached and cleared the list");
    }
}

/// Drawn over panels, the map's row would take the clicks meant for the end of a panel that has
/// the whole of a short window: it goes while one is open, and comes back after.
#[test]
fn a_panels_last_button_can_be_pressed_in_the_smallest_window() {
    let mut h = harness(SIZES[0], crate::theme::ThemeKind::Dark);
    assert!(h.query_by_label("Fit all").is_some());
    open_entry(&mut h, "Budgets");
    h.run();
    assert!(h.query_by_label("Fit all").is_none(), "a panel has its room");
    let id = egui::Id::new("nodecraft.budgets");
    let panel = egui::AreaState::load(&h.ctx, id).unwrap().rect();
    h.hover_at(panel.center());
    for _ in 0..4 {
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -2000.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(8);
    }
    let save = h.get_by_role_and_label(Role::Button, "Save").rect();
    let panel = egui::AreaState::load(&h.ctx, id).unwrap().rect();
    assert!(panel.contains_rect(save), "{save:?} in {panel:?}");
    for pos in [save.center(), save.left_top() + Vec2::splat(4.0), save.right_bottom() - Vec2::splat(4.0)] {
        assert_eq!(h.ctx.layer_id_at(pos), Some(crate::floating::layer(id)), "nothing lies over Save at {pos:?}");
    }
    h.drag_at(save.center());
    h.run_steps(1);
    h.drop_at(save.center());
    h.run();
    assert!(h.state().budgets.status.is_some(), "the press reached Save");
    h.get_by_label("Close window").click();
    h.run();
    assert!(h.query_by_label("Fit all").is_some());

    // The panel two selected cards bring up counts as well.
    let mut h = harness(SIZES[0], crate::theme::ThemeKind::Dark);
    let canvas = h.state().canvas;
    let nodes: std::collections::BTreeSet<_> = [201, 202].map(|n| nodecraft_types::NodeId::from_bytes([n; 16])).into();
    for id in &nodes {
        let node = nodecraft_graph::Node::new(*id, "source.text");
        h.state_mut().session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    }
    h.state_mut().selection.replace(nodes);
    h.run();
    let panel = h.get_by_role_and_label(Role::Window, "Shared parameters").rect();
    let row = crate::navigation::layout(h.state().viewport, true, h.state().theme.tokens()).overlay;
    assert_eq!(h.query_by_label("Fit all").is_none(), panel.intersects(row), "{panel:?} {row:?}");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.query_by_label("Fit all").is_some());
}

/// A refused change is said above the settings, on the screen, and the panel keeps its size however
/// long it stays: said below a list that takes all the room, it grew by a line with every frame.
#[test]
fn a_message_in_shared_parameters_stays_on_screen_and_the_panel_keeps_its_size() {
    let mut h = harness(Vec2::new(900.0, 420.0), crate::theme::ThemeKind::Dark);
    let canvas = h.state().canvas;
    // The deterministic tool with the most settings: more than fit.
    let kind = h
        .state()
        .session
        .kinds()
        .descriptors()
        .filter(|kind| !nodecraft_nodes::generation::is_generation(&kind.id))
        .max_by_key(|kind| kind.params.params.len())
        .unwrap()
        .clone();
    let nodes: std::collections::BTreeSet<_> = [201, 202].map(|n| NodeId::from_bytes([n; 16])).into();
    for id in &nodes {
        let node = kind.instantiate(*id, &Default::default()).unwrap();
        h.state_mut().session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    }
    h.state_mut().selection.replace(nodes);
    h.run();
    let panel = |h: &Harness<'static, NodeCraftApp>| h.get_by_role_and_label(Role::Window, "Shared parameters").rect();
    let before = panel(&h);
    const WHY: &str = "The text is longer than a card can hold. Shorten it and try again.";
    h.state_mut().bulk.failed(WHY.to_owned());
    h.run_steps(2);
    let first = panel(&h);
    h.run_steps(30);
    assert_eq!(panel(&h), first, "it stays as it is");
    assert!((first.height() - before.height()).abs() < 1.0, "{before:?} {first:?}: the list was already as tall as fits");
    let said = h.get_by_label(WHY).rect();
    let screen = h.ctx.content_rect();
    assert!(screen.contains_rect(first) && first.contains_rect(said), "{said:?} in {first:?} in {screen:?}");
    let resets: Vec<_> = h.query_all_by_label("Reset all to default").map(|node| node.rect().height()).collect();
    assert!(resets.len() > 3 && resets.iter().all(|height| *height >= 24.0), "{resets:?}");
}
