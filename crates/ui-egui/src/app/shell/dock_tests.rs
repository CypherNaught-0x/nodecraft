//! The dock: one panel at a time, its size, taking a panel out and putting it back, the canvas's room
//! and the keyboard.
use super::super::topbar_tests::open_entry;
use super::dock::Dockable;
use super::*;
use crate::theme::ThemeKind;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};

type App = Harness<'static, NodeCraftApp>;

fn harness(width: f32, height: f32) -> App {
    let mut h = Harness::builder().with_size(Vec2::new(width, height)).with_max_steps(16).build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            crate::theme::apply(ui.ctx(), ThemeKind::Dark);
            app.show(ui);
        },
        NodeCraftApp::headless().unwrap(),
    );
    h.run();
    h
}

fn open(h: &mut App, name: &str) {
    open_entry(h, name);
    h.run_steps(8);
}

fn shown(h: &App, panel: Dockable) -> Rect {
    egui::AreaState::load(&h.ctx, panel.id()).unwrap().rect()
}

fn holder(h: &App) -> Option<Dockable> {
    h.state().shell.dock.holder()
}

fn drag(h: &mut App, from: Pos2, by: Vec2) {
    h.drag_at(from);
    h.run_steps(2);
    for part in [0.5, 1.0] {
        h.hover_at(from + by * part);
        h.run_steps(2);
    }
    h.drop_at(from + by);
    h.run_steps(4);
}

fn near(a: Rect, b: Rect) -> bool {
    (a.min - b.min).length() < 1.0 && (a.max - b.max).length() < 1.0
}

/// 360 wide at the right from the bars to the margin; the canvas has the rest, and all of it again
/// once the panel is closed.
#[test]
fn a_panel_stands_beside_the_canvas_and_gives_the_room_back() {
    for size in [Vec2::new(1440.0, 900.0), Vec2::new(1000.0, 700.0)] {
        let mut h = harness(size.x, size.y);
        let t = ThemeKind::Dark.tokens();
        let (free, before) = (h.state().shell_frame().content, h.state().usable_canvas(t));
        for (name, panel) in [("Budgets", Dockable::Budgets), ("Comments", Dockable::Comments), ("Canvases", Dockable::Sheets)] {
            open(&mut h, name);
            let (app, viewport) = (h.state(), h.state().viewport);
            let frame = app.shell_frame();
            let right = viewport.right() - 12.0;
            let place = Rect::from_min_max(Pos2::new(right - 360.0, viewport.top() + 68.0), Pos2::new(right, viewport.bottom() - 12.0));
            assert_eq!((frame.dock, frame.beside), (Some(place), true));
            assert!(near(shown(&h, panel), place), "{name}: {:?} in {place:?}", shown(&h, panel));
            assert_eq!(frame.content.right(), place.left() - 12.0);
            assert!(app.usable_canvas(t).right() <= place.left() && !app.floating_bounds().area.intersects(place));
        }
        h.state_mut().sheet.open = false;
        h.run_steps(4);
        assert_eq!((holder(&h), h.state().shell_frame().content, h.state().usable_canvas(t)), (None, free, before));
    }
}

/// However a panel is opened, the one before closes; the same entry closes it again.
#[test]
fn there_is_one_panel_at_a_time() {
    let mut h = harness(1440.0, 900.0);
    for (name, panel) in [
        ("Techniques", Dockable::Techniques),
        ("Comments", Dockable::Comments),
        ("Elements", Dockable::Elements),
        ("API keys", Dockable::Keys),
        ("Spending", Dockable::Spending),
        ("Versions…", Dockable::Versions),
        ("Budgets", Dockable::Budgets),
    ] {
        open(&mut h, name);
        assert_eq!(holder(&h), Some(panel));
        let others: Vec<_> = Dockable::ALL.into_iter().filter(|other| *other != panel && h.state().dockable_open(*other)).collect();
        assert!(others.is_empty(), "{name}: {others:?} stay open");
        assert!(crate::floating::shown(&h.ctx).iter().all(|(id, _)| *id == panel.id()), "{name}");
    }
    open(&mut h, "Budgets");
    assert_eq!(holder(&h), None);
    // By a command, and from the shell itself.
    h.state_mut().session.dispatch("view.shortcuts", &json!({})).unwrap();
    h.run_steps(6);
    assert_eq!(holder(&h), Some(Dockable::Shortcuts));
    h.state_mut().session.dispatch("view.sheets", &json!({})).unwrap();
    h.run_steps(6);
    assert_eq!((holder(&h), h.state().shortcuts_open), (Some(Dockable::Sheets), false), "the one before is closed");
    h.state_mut().project_storage.open();
    h.run_steps(6);
    assert_eq!(holder(&h), Some(Dockable::Storage));
    assert!(h.state().dockable_open(Dockable::Storage) && !h.state().sheet.open);
}

/// Opens `panel` in a window that has it; whether it has.
pub(in crate::app) fn open_panel(app: &mut NodeCraftApp, panel: Dockable) -> bool {
    match panel {
        Dockable::Comments => app.comments.open = true,
        Dockable::Techniques => app.library.open = true,
        Dockable::Elements => app.element_library.open = true,
        Dockable::Sheets => app.sheet.open = true,
        Dockable::Budgets => app.budgets.open(),
        Dockable::Keys => app.keys.open = true,
        #[cfg(not(target_arch = "wasm32"))]
        Dockable::Comfy => app.comfy_server.open = true,
        Dockable::Plugins => app.plugin_panel.open = true,
        Dockable::Storage => app.project_storage.open(),
        Dockable::Spending => app.spending.toggle(),
        Dockable::Versions => app.versions.toggle(),
        Dockable::Details => app.open_details(None),
        Dockable::Settings => app.settings.open = true,
        Dockable::Shortcuts => app.shortcuts_open = true,
        Dockable::Queue => app.queue_open = true,
        Dockable::Share => app.sharing.iter_mut().for_each(|sharing| sharing.panel.open = true),
        Dockable::Automation => app.automation.open = true,
        Dockable::Providers => app.browser_providers.iter_mut().for_each(|providers| providers.open = true),
    }
    // Some have hosts that not every window has.
    app.dockable_open(panel)
}

/// Nothing a person presses or types in is cut off at the side, however narrow the dock is.
#[test]
fn every_control_of_every_panel_is_inside_it() {
    let mut h = harness(1440.0, 900.0);
    open(&mut h, "Budgets");
    for (by, width) in [(0.0, 360.0), (400.0, 320.0)] {
        let place = h.state().shell_frame().dock.unwrap();
        drag(&mut h, Pos2::new(place.left() + 2.0, place.center().y), Vec2::new(by, 0.0));
        for panel in Dockable::ALL {
            if !open_panel(h.state_mut(), panel) {
                continue;
            }
            h.run_steps(8);
            assert_eq!(holder(&h), Some(panel));
            let place = h.state().shell_frame().dock.unwrap();
            assert!((place.width() - width).abs() <= 2.5, "{place:?}");
            let inside = place.x_range().expand(0.5);
            h.ctx.viewport(|viewport| {
                let widgets = &viewport.prev_pass.widgets;
                let own = widgets.layers().filter(|(layer, _)| layer.id == panel.id()).flat_map(|(_, widgets)| widgets.iter());
                let mut checked = 0;
                for widget in own.filter(|widget| widget.sense.interactive()) {
                    checked += 1;
                    assert!(
                        inside.contains(widget.rect.left()) && inside.contains(widget.rect.right()),
                        "{panel:?} at {width}: {:?} in {place:?}",
                        widget.rect
                    );
                }
                assert!(checked > 2, "{panel:?}: only {checked} checked");
            });
        }
        let ctx = h.ctx.clone();
        h.state_mut().arrange_dock(&ctx);
    }
}

/// Selecting several cards brings their bar and nothing else: what stands at the right stays.
#[test]
fn a_selection_leaves_the_panels_at_the_right_where_they_are() {
    for (width, height) in [(1440.0, 900.0), (1000.0, 700.0)] {
        let mut h = harness(width, height);
        let canvas = h.state().canvas;
        let params = json!({"canvas": canvas, "id": NodeId::from_bytes([77; 16]), "kind": "source.text", "pos": {"x": 420.0, "y": 60.0}});
        h.state_mut().session.dispatch("node.create", &params).unwrap();
        open(&mut h, "Budgets");
        let places = |h: &App| (h.state().shell_frame().dock, h.state().floating_bounds().home);
        let before = places(&h);
        let nodes: Vec<NodeId> = h.state().session.document().canvases().get(&canvas).unwrap().nodes().keys().copied().collect();
        for node in nodes {
            h.state_mut().selection.add(node);
        }
        h.run_steps(8);
        assert!(h.state().shell_frame().format.is_some());
        assert_eq!(places(&h), before, "{width}");
        assert!(near(shown(&h, Dockable::Budgets), before.0.unwrap()));
    }
}

#[test]
fn a_half_written_comment_outlives_the_panel_that_replaced_it() {
    let mut h = harness(1440.0, 900.0);
    let ctx = h.ctx.clone();
    h.state_mut().dispatch_comments(&ctx, "comment.compose", &json!({"pos": {"x": 0.0, "y": 0.0}})).unwrap();
    h.run_steps(6);
    h.event(egui::Event::Text("Keep this".into()));
    h.run_steps(4);
    h.state_mut().project_storage.open();
    h.run_steps(6);
    assert_eq!(holder(&h), Some(Dockable::Storage));
    assert!(h.state().comments.drafts.values().any(|draft| draft.text == "Keep this"));
}

/// Its left edge makes it wider and narrower, within its limits, and the next panel is as wide.
#[test]
fn the_edge_resizes_the_dock_within_its_limits() {
    let mut h = harness(1440.0, 900.0);
    open(&mut h, "Budgets");
    for (by, width) in [(-60.0, 420.0), (-300.0, 480.0), (400.0, 320.0), (-50.0, 370.0)] {
        let place = h.state().shell_frame().dock.unwrap();
        drag(&mut h, Pos2::new(place.left() + 2.0, place.center().y), Vec2::new(by, 0.0));
        let now = h.state().shell_frame().dock.unwrap();
        assert!((now.width() - width).abs() <= 2.5, "{by}: {now:?}");
        assert_eq!(now.right(), place.right());
        assert!(near(shown(&h, Dockable::Budgets), now));
    }
    let wide = h.state().shell_frame().dock;
    open(&mut h, "Comments");
    assert_eq!(h.state().shell_frame().dock, wide);
    let place = wide.unwrap();
    drag(&mut h, Pos2::new(place.left() + 2.0, place.center().y), Vec2::new(-40.0, 0.0));
    assert!((h.state().shell_frame().dock.unwrap().width() - place.width() - 40.0).abs() <= 2.5, "the comments' edge does the same");
    // However wide it was made, a smaller window keeps some canvas.
    h.set_size(Vec2::new(740.0, 600.0));
    h.run_steps(4);
    let frame = h.state().shell_frame();
    assert!(frame.beside && frame.content.width() >= 200.0, "{frame:?}");
}

/// Dragged by its header it floats where the pointer takes it, another takes its place, and its
/// header puts it back.
#[test]
fn the_header_takes_a_panel_out_and_puts_it_back() {
    let mut h = harness(1440.0, 900.0);
    open(&mut h, "Budgets");
    let place = shown(&h, Dockable::Budgets);
    let grip = place.min + Vec2::new(60.0, 22.0);
    // A press that trembles is no drag.
    drag(&mut h, grip, Vec2::new(3.0, 2.0));
    assert_eq!(holder(&h), Some(Dockable::Budgets));
    drag(&mut h, grip, Vec2::new(-500.0, 60.0));
    assert_eq!((holder(&h), h.state().shell_frame().dock), (None, None));
    let out = shown(&h, Dockable::Budgets);
    assert!((out.min - place.min - Vec2::new(-500.0, 60.0)).length() < 2.0, "{place:?} to {out:?}");
    assert!((out.width() - place.width()).abs() < 1.0 && out.height() < place.height() * 0.8, "as tall as it needs: {out:?}");
    open(&mut h, "API keys");
    assert_eq!(holder(&h), Some(Dockable::Keys));
    assert!(h.state().budgets.open, "one that floats stays open");
    // Closed and opened again it floats where it was.
    open(&mut h, "Budgets");
    open(&mut h, "Budgets");
    assert_eq!((holder(&h), shown(&h, Dockable::Budgets).min), (Some(Dockable::Keys), out.min));
    h.get_by_role_and_label(Role::Button, "Dock panel").click();
    h.run_steps(8);
    assert_eq!(holder(&h), Some(Dockable::Budgets));
    assert!(!h.state().keys.open && near(shown(&h, Dockable::Budgets), h.state().shell_frame().dock.unwrap()));
    assert!(h.query_by_label("Dock panel").is_none());
}

/// Where there is no room beside the canvas it fills the window below the bars; the later of a panel
/// and the tag filter has it, and the filter itself stays on.
#[test]
fn in_a_small_window_a_panel_has_all_the_room() {
    for size in [Vec2::new(640.0, 400.0), Vec2::new(320.0, 200.0)] {
        let mut h = harness(size.x, size.y);
        open(&mut h, "Budgets");
        let frame = h.state().shell_frame();
        let place = frame.dock.unwrap();
        assert!(!frame.beside && near(shown(&h, Dockable::Budgets), place));
        assert!(place.bottom() > h.state().viewport.bottom() - 9.0 && place.right() > h.state().viewport.right() - 9.0, "{place:?}");
        assert!(h.query_by_label("Fit all").is_none(), "nothing lies on it");
        for (_, piece) in frame.pieces().filter(|(name, _)| *name != "dock") {
            assert!(!piece.intersect(place).is_positive());
        }
        // Its header doesn't take it anywhere: there is nowhere to go.
        drag(&mut h, place.min + Vec2::new(40.0, 14.0), Vec2::new(60.0, 40.0));
        assert_eq!(holder(&h), Some(Dockable::Budgets));
        let ctx = h.ctx.clone();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags": [], "untagged": true})).unwrap();
        h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_open", &json!({})).unwrap();
        h.run_steps(6);
        assert_eq!((holder(&h), h.state().budgets.open, h.state().tag_filter.open), (None, false, true));
        h.state_mut().budgets.open();
        h.run_steps(6);
        assert_eq!((holder(&h), h.state().tag_filter.open, h.state().tag_filter.active()), (Some(Dockable::Budgets), false, true));
    }
}

/// Opened with the keyboard, the panel has it, and hands it back to the button that opened it. Opened
/// with the pointer it takes nothing.
#[test]
fn the_keyboard_goes_into_the_dock_and_comes_back() {
    let mut h = harness(1440.0, 900.0);
    for (name, close) in [("Techniques", "Close window"), ("Comments", "Close comments")] {
        h.get_by_role_and_label(Role::Button, name).focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(8);
        assert!(h.get_by_role_and_label(Role::Button, close).is_focused(), "{name}: its close button has the keyboard");
        h.key_press(egui::Key::Enter);
        h.run_steps(8);
        assert_eq!(holder(&h), None);
        assert!(h.get_by_role_and_label(Role::Button, name).is_focused(), "{name} has it back");
    }
    // From a menu, which is gone by then: to the button of that menu.
    open_entry(&mut h, "File");
    h.run_steps(6);
    h.get_by_role_and_label(Role::Button, "Budgets").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(8);
    assert!(h.get_by_role_and_label(Role::Button, "Close window").is_focused());
    h.key_press(egui::Key::Enter);
    h.run_steps(8);
    assert!(h.get_by_role_and_label(Role::Button, "File").is_focused());
    let ctx = h.ctx.clone();
    ctx.memory_mut(|m| m.stop_text_input());
    h.run_steps(2);
    open(&mut h, "Techniques");
    assert!(!h.get_by_role_and_label(Role::Button, "Close window").is_focused());
}

/// The agent narrows the window's canvas itself, as the host does: the dock stands beside it.
#[test]
fn the_dock_stands_beside_the_agent() {
    let app = NodeCraftApp::headless().unwrap();
    let mut h = Harness::builder().with_size(Vec2::new(1440.0, 900.0)).build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            let agent = egui::Panel::right("agent").exact_size(380.0).show(ui, |ui| ui.label("Agent")).response.rect;
            ui.ctx().data_mut(|data| data.insert_temp(egui::Id::new("agent_rect"), agent));
            app.set_agent_open(true);
            egui::CentralPanel::default().show(ui, |ui| app.show(ui));
        },
        app,
    );
    h.run_steps(4);
    open(&mut h, "Budgets");
    let agent: Rect = h.ctx.data(|data| data.get_temp(egui::Id::new("agent_rect"))).unwrap();
    let frame = h.state().shell_frame();
    let dock = frame.dock.unwrap();
    assert!(frame.beside && dock.right() <= agent.left(), "{dock:?} beside {agent:?}");
    assert!(near(shown(&h, Dockable::Budgets), dock));
    for (name, piece) in frame.pieces() {
        assert!(!piece.intersects(agent), "{name}");
    }
}
