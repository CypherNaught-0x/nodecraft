//! The zoom pill and the map: closed until opened, remembered, clear of everything else, and in
//! the project menu where the window has no room for them.
use super::super::topbar_tests::open_entry;
use super::*;
use crate::theme::ThemeKind;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

type App = Harness<'static, NodeCraftApp>;

fn harness(size: Vec2) -> App {
    with(NodeCraftApp::headless().unwrap(), size)
}

fn with(app: NodeCraftApp, size: Vec2) -> App {
    let mut h = Harness::builder().with_size(size).build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            crate::theme::apply(ui.ctx(), ThemeKind::Dark);
            app.show(ui);
        },
        app,
    );
    h.run_steps(4);
    h
}

fn card(h: &mut App, n: u8, pos: Pos2) -> NodeId {
    let id = NodeId::from_bytes([n; 16]);
    let canvas = h.state().canvas;
    let params = json!({"canvas": canvas, "id": id, "kind": "source.text", "pos": {"x": pos.x, "y": pos.y}});
    h.state_mut().session.dispatch("node.create", &params).unwrap();
    h.run_steps(4);
    id
}

/// At every window and interface size, alone and beside a panel, with the map open.
#[test]
fn they_lie_on_nothing_else_of_the_window() {
    for window in [Vec2::new(1440.0, 900.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0)] {
        for scale in [0.8, 1.0, 1.25, 1.5, 2.0] {
            let size = window / scale;
            let mut h = harness(size);
            h.state_mut().navigation.visible = true;
            for panel in [None, Some("Budgets")] {
                if let Some(panel) = panel {
                    open_entry(&mut h, panel);
                }
                h.run_steps(8);
                let what = format!("{window:?} at {scale}, {panel:?}");
                let app = h.state();
                let frame = app.shell_frame();
                let layout = crate::navigation::layout(app.beside_dock(), true, app.theme.tokens());
                let fit = h.query_by_role_and_label(Role::Button, "Fit all");
                assert_eq!(fit.is_some(), frame.room != Room::Tiny && (frame.dock.is_none() || frame.beside), "{what}");
                let Some(fit) = fit else { continue };
                assert!(layout.toolbar.contains_rect(fit.rect()), "{what}");
                assert!(app.viewport.contains_rect(layout.overlay), "{what}");
                let map = layout.map_shown.then_some(("map", layout.map));
                for (name, rect) in [Some(("pill", layout.toolbar)), map].into_iter().flatten() {
                    for (other, theirs) in frame.pieces() {
                        assert!(!rect.intersect(theirs).is_positive(), "{what}: the {name} {rect:?} lies on {other} {theirs:?}");
                    }
                }
            }
        }
    }
}

/// A press on the pill beside its buttons, or on the map, reaches neither the canvas nor a card.
#[test]
fn no_click_falls_through_them() {
    let mut h = harness(Vec2::new(1000.0, 700.0));
    h.state_mut().navigation.visible = true;
    h.run_steps(4);
    let layout = crate::navigation::layout(h.state().beside_dock(), true, h.state().theme.tokens());
    let under = h.state().view.to_world(h.state().viewport.min, layout.overlay.min);
    let id = card(&mut h, 41, under);
    let revision = h.state().session.revision();
    let edge = |rect: Rect| rect.center_top() + Vec2::new(0.0, 1.5);
    for at in [edge(layout.toolbar), edge(layout.map), layout.map.center()] {
        h.state_mut().selection = Default::default();
        h.drag_at(at);
        h.run_steps(1);
        h.hover_at(at + Vec2::new(1.0, 0.0));
        h.run_steps(1);
        h.drop_at(at + Vec2::new(1.0, 0.0));
        h.run_steps(3);
        let app = h.state();
        assert!(!app.selection.contains(id) && app.marquee.is_none() && app.palette.is_none(), "{at:?}");
        assert_eq!(app.session.revision(), revision, "{at:?}");
    }
}

/// The largest thing on the window by default is no longer the map; opening it lasts.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn the_map_is_closed_until_it_is_opened_and_that_is_remembered() {
    use nodecraft_engine::settings::{Location, open};
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("nodecraft-ui-map-{}-{nanos}", std::process::id()));
    let start = |expected: bool| {
        let (store, _) = open(Location::Dir(dir.clone()));
        let mut h = with(NodeCraftApp::with_settings(&egui::Context::default(), store).unwrap(), Vec2::new(1000.0, 700.0));
        assert_eq!(h.state().navigation.visible, expected);
        h.get_by_role_and_label(Role::Button, if expected { "Hide map" } else { "Show map" }).click();
        h.run_steps(4);
        assert_eq!(h.state().navigation.visible, !expected);
        // Another project in the same window has it as it was.
        let next = NodeCraftApp::headless().unwrap();
        let session = nodecraft_engine::Session::new(next.session.document().clone()).unwrap();
        h.state_mut().replace_session(session, next.canvas).unwrap();
        h.run_steps(2);
        assert_eq!(h.state().navigation.visible, !expected);
        h.state_mut().store.as_mut().unwrap().flush().unwrap();
    };
    for open_before in [false, true, false] {
        start(open_before);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// What the pill does stays in reach in a window with no room for it.
#[test]
fn the_smallest_window_has_the_zoom_in_the_project_menu() {
    let mut h = harness(Vec2::new(320.0, 200.0));
    assert!(h.query_by_role_and_label(Role::Button, "100%").is_none());
    h.state_mut().view.zoom = 2.0;
    open_entry(&mut h, "Zoom to 100 %");
    h.run_steps(8);
    assert_eq!(h.state().view.zoom, 1.0);
    open_entry(&mut h, "File");
    h.run_steps(4);
    // By the names the menu gives everything with a shortcut.
    let named = [("Fit all", "Shift+1"), ("Fit selected", "Shift+2")].map(|(name, keys)| crate::shortcut::with_shortcut(&h.ctx, name, keys));
    assert!(h.state().selection.is_empty());
    assert!(h.get_by_role_and_label(Role::Button, &named[1]).accesskit_node().is_disabled(), "nothing is selected");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    let id = card(&mut h, 42, Pos2::new(1200.0, 900.0));
    for name in &named {
        h.state_mut().selection.only(id);
        h.state_mut().view = Default::default();
        h.run_steps(2);
        open_entry(&mut h, name);
        h.run_steps(8);
        let app = h.state();
        let shown = app.view.rect_to_screen(app.viewport.min, app.navigation.geometry.rects[&id]);
        assert!(app.viewport.contains(shown.center()), "{name}: {shown:?}");
    }
}
