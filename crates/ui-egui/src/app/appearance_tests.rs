//! The theme is the app's own business, and an idle window is still.
use super::super::tests::{chain_harness, chain_id};
use super::*;
use crate::theme::visuals;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use std::time::Duration;

/// How long egui would wait before the next frame if nothing happened.
pub(in crate::app) fn next_frame(h: &Harness<'static, NodeCraftApp>) -> Duration {
    h.output().viewport_output.get(&egui::ViewportId::ROOT).unwrap().repaint_delay
}

/// Runs until nothing asks for a frame, following only what the app itself schedules.
#[track_caller]
pub(in crate::app) fn assert_still(h: &mut Harness<'static, NodeCraftApp>, what: &str) {
    for _ in 0..40 {
        h.step();
        if next_frame(h) == Duration::MAX {
            // And it stays that way.
            for _ in 0..4 {
                h.step();
                assert_eq!(next_frame(h), Duration::MAX, "{what}: a still window asked for a frame again");
            }
            return;
        }
    }
    panic!("{what}: the window still asks for a frame every {:?}", next_frame(h));
}

#[test]
fn the_first_frame_installs_the_theme_and_a_change_replaces_it() {
    let mut h = chain_harness();
    for kind in [ThemeKind::Dark, ThemeKind::Light, ThemeKind::Dark] {
        h.state_mut().theme = kind;
        h.step();
        assert_eq!(theme::applied(&h.ctx), Some(kind));
        assert_eq!(h.ctx.global_style().visuals, visuals(kind), "{kind:?}: no stock egui colours are left");
        // The system switching between light and dark must not bring egui's own style back.
        h.input_mut().system_theme = Some(egui::Theme::Light);
        h.step();
        h.input_mut().system_theme = Some(egui::Theme::Dark);
        h.step();
        assert_eq!(h.ctx.global_style().visuals, visuals(kind), "{kind:?}");
    }
}

#[test]
fn an_idle_window_asks_for_no_repaint() {
    for motion in ["full", "less"] {
        idle_with(motion);
    }
}

fn idle_with(motion: &str) {
    let mut h = chain_harness();
    h.state_mut().session.dispatch("view.motion.set", &json!({"motion": motion})).unwrap();
    assert_still(&mut h, "a canvas with cards and wires");

    let node = chain_id(2);
    h.state_mut().selection.only(node);
    h.run();
    assert_still(&mut h, "a selected card");

    let card = h.get_by_role_and_label(Role::Button, "File").rect().center();
    h.hover_at(card);
    h.run();
    assert_still(&mut h, "the pointer resting on a button");

    crate::app::topbar_tests::open_entry(&mut h, "File");
    h.run_steps(4);
    assert!(h.query_by_label("Open recent").is_some());
    assert_still(&mut h, "an open menu");
    h.key_press(egui::Key::Escape);
    h.run();

    crate::app::topbar_tests::open_entry(&mut h, "Queue");
    h.run();
    assert_still(&mut h, "an open panel");

    h.state_mut().view.zoom = 0.3;
    h.run();
    assert_still(&mut h, "the zoomed-out canvas");

    h.state_mut().theme = ThemeKind::Light;
    assert_still(&mut h, "after a change of theme");
}

/// Every panel, a notice that stays and a panel that floats: none of them keeps the window drawing.
#[test]
fn an_idle_window_with_a_panel_or_a_notice_open_asks_for_no_repaint() {
    use crate::app::shell::{dock::Dockable, dock_tests::open_panel};
    for motion in ["full", "less"] {
        let mut h = chain_harness();
        h.state_mut().session.dispatch("view.motion.set", &json!({"motion": motion})).unwrap();
        h.state_mut().sharing = Some(crate::app::sharing::tests::crowd(&["Mara", "Jon"]));
        h.run_steps(8);
        let mut opened = 0;
        for panel in Dockable::ALL {
            if open_panel(h.state_mut(), panel) {
                opened += 1;
                assert_still(&mut h, &format!("{panel:?} open, {motion} motion"));
            }
        }
        assert!(opened >= Dockable::ALL.len() - 3, "{opened} panels opened");
        h.state_mut().selection.only(chain_id(2));
        h.state_mut().open_details(None);
        assert_still(&mut h, &format!("the details of a card, {motion} motion"));
        h.state_mut().details.open = false;
        assert!(h.state_mut().publish_canvas(None), "{:?}", h.state().notice);
        assert_still(&mut h, &format!("the panel to publish with, {motion} motion"));
        h.state_mut().publishing = None;
        let app = h.state_mut();
        app.notice = app.notices.with_action(NoticeKind::Error, "One result was made but not kept.", "Show card", "canvas.fit_all");
        assert_still(&mut h, &format!("a notice that stays, {motion} motion"));
    }
}

#[test]
fn an_empty_window_asks_for_no_repaint() {
    let mut h =
        Harness::builder().with_size(Vec2::new(1280.0, 720.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), NodeCraftApp::headless().unwrap());
    assert_still(&mut h, "a new project");
}

/// How many filled shapes of exactly `color` the last frame drew: a faded one isn't counted.
fn filled(h: &Harness<'static, NodeCraftApp>, color: egui::Color32) -> usize {
    fn count(shape: &egui::Shape, color: egui::Color32) -> usize {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().map(|shape| count(shape, color)).sum(),
            egui::Shape::Rect(rect) => usize::from(rect.fill == color),
            _ => 0,
        }
    }
    h.output().shapes.iter().map(|clipped| count(&clipped.shape, color)).sum()
}

/// How strongly the last frame drew the icon of the button `name`.
fn icon_alpha(h: &Harness<'static, NodeCraftApp>, name: &str) -> Option<u8> {
    fn find(shape: &egui::Shape, inside: Rect) -> Option<u8> {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, inside)),
            egui::Shape::Rect(rect) if rect.brush.is_some() && inside.contains_rect(rect.rect) => Some(rect.fill.a()),
            egui::Shape::Mesh(mesh) if inside.contains_rect(mesh.calc_bounds()) => mesh.vertices.first().map(|corner| corner.color.a()),
            _ => None,
        }
    }
    let inside = h.get_by_role_and_label(Role::Button, name).rect();
    h.output().shapes.iter().find_map(|clipped| find(&clipped.shape, inside))
}

/// A menu or an open panel leaves the cards behind it at full strength, and still blocks their clicks.
#[test]
fn an_open_menu_does_not_fade_the_canvas() {
    for kind in [ThemeKind::Dark, ThemeKind::Light] {
        let mut h = chain_harness();
        h.state_mut().theme = kind;
        h.run();
        // The panel's own fill is white in the light theme, as a card's is.
        let color = kind.tokens().card_fill;
        let cards = filled(&h, color);
        assert!(cards >= 3, "{kind:?}: {cards} cards");
        crate::app::topbar_tests::open_entry(&mut h, "File");
        h.run_steps(6);
        assert!(h.query_by_label("Open recent").is_some(), "the menu is open");
        assert!(filled(&h, color) >= cards, "{kind:?}: {} of {cards} cards at full strength", filled(&h, color));
        // Nor does the map, which only waits; what is off for its own reasons stays dimmed.
        assert!(h.get_by_role_and_label(Role::Button, "Fit all").accesskit_node().is_disabled());
        assert_eq!(icon_alpha(&h, "Fit all"), Some(255), "{kind:?}");
        assert!(icon_alpha(&h, "Fit selected").is_some_and(|alpha| alpha < 255), "{kind:?}");
        let at = crate::app::tests::card_grip(h.state(), chain_id(2));
        h.hover_at(at);
        h.drag_at(at);
        h.drop_at(at);
        h.run_steps(3);
        assert!(h.state().selection.is_empty(), "{kind:?}: the click that closes the menu selects nothing");
    }
}

/// The commands change the window on its next frame, and only the window.
#[test]
fn the_commands_change_the_theme_and_the_motion_of_the_window() {
    let mut h = chain_harness();
    h.step();
    let document = h.state().session.document().clone();
    h.state_mut().session.dispatch("view.theme.set", &json!({"theme": "light"})).unwrap();
    h.step();
    assert_eq!((h.state().theme, theme::applied(&h.ctx)), (ThemeKind::Light, Some(ThemeKind::Light)));
    assert_eq!((h.ctx.global_style().animation_time, theme::press_time(&h.ctx)), (theme::LIGHT.motion_open, theme::LIGHT.motion_press));
    h.state_mut().session.dispatch("view.motion.set", &json!({"motion": "less"})).unwrap();
    h.step();
    assert!(h.state().reduced_motion() && theme::reduced_motion(&h.ctx));
    assert_eq!((h.ctx.global_style().animation_time, theme::press_time(&h.ctx)), (0.0, 0.0), "nothing fades");
    // A theme set on the app itself, as tests do, isn't undone, and the command then replaces it.
    h.state_mut().theme = ThemeKind::Dark;
    h.step();
    assert_eq!(theme::applied(&h.ctx), Some(ThemeKind::Dark));
    assert_eq!(h.ctx.global_style().animation_time, 0.0, "still less motion");
    h.state_mut().session.dispatch("view.theme.set", &json!({"theme": "light"})).unwrap();
    h.state_mut().session.dispatch("view.motion.set", &json!({"motion": "full"})).unwrap();
    h.step();
    assert_eq!((h.state().theme, h.state().reduced_motion()), (ThemeKind::Light, false));
    assert_eq!(h.state().session.document(), &document);
}

/// Both settings outlive the window, and a new project.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn the_look_persists_across_restarts_and_projects() {
    let dir = tempfile::tempdir().unwrap();
    let open = || nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(dir.path().to_path_buf())).0;
    let app = NodeCraftApp::with_settings_and_storage(&egui::Context::default(), open(), None).unwrap();
    assert_eq!((app.theme, app.reduced_motion()), (ThemeKind::Dark, false));
    let mut h = Harness::builder().with_size(Vec2::new(900.0, 600.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.state_mut().session.dispatch("view.theme.set", &json!({"theme": "light"})).unwrap();
    h.state_mut().session.dispatch("view.motion.set", &json!({"motion": "less"})).unwrap();
    h.step();
    let (session, canvas) = {
        let canvas = CanvasId::from_bytes([9; 16]);
        let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([8; 16]), "Another").unwrap();
        nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
        (Session::new(project).unwrap(), canvas)
    };
    h.state_mut().replace_session(session, canvas).unwrap();
    h.step();
    assert_eq!((h.state().theme, h.state().reduced_motion()), (ThemeKind::Light, true), "a new project keeps the look");
    h.state_mut().session.dispatch("view.theme.set", &json!({"theme": "dark"})).unwrap();
    h.step();
    assert_eq!(h.state().theme, ThemeKind::Dark, "and its commands reach the window");
    h.state_mut().session.dispatch("view.theme.set", &json!({"theme": "light"})).unwrap();
    h.step();
    h.state_mut().store.as_mut().unwrap().flush().unwrap();
    drop(h);
    let text = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("theme = \"light\"") && text.contains("motion = \"less\""), "{text}");
    let app = NodeCraftApp::with_settings_and_storage(&egui::Context::default(), open(), None).unwrap();
    assert_eq!((app.theme, app.reduced_motion()), (ThemeKind::Light, true));
}

/// File → Appearance offers both settings, marks the ones in use and sets the one clicked.
#[test]
fn the_file_menu_sets_the_look() {
    let mut h = chain_harness();
    h.run();
    for (choice, theme, less) in [("Light theme", ThemeKind::Light, false), ("Less motion", ThemeKind::Light, true), ("Dark theme", ThemeKind::Dark, true)] {
        crate::app::topbar_tests::open_entry(&mut h, "File");
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Appearance").click();
        h.run_steps(3);
        for (name, used) in [("Dark theme", h.state().theme == ThemeKind::Dark), ("Full motion", !h.state().reduced_motion())] {
            let node = h.get_by_role_and_label(Role::RadioButton, name);
            assert!(node.rect().height() == 32.0 && node.rect().width() >= 180.0, "{name}: a row like every other menu's");
            assert_eq!(node.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True), used, "{name} before {choice}");
        }
        h.get_by_role_and_label(Role::RadioButton, choice).click();
        h.run_steps(3);
        assert_eq!((h.state().theme, h.state().reduced_motion()), (theme, less), "{choice}");
        assert!(h.query_by_label("Appearance").is_none(), "choosing closes the menu");
    }
}

/// It also changes the interface size, says the keys that do, and offers nothing that does nothing.
#[test]
fn the_file_menu_sets_the_interface_size() {
    let mut h = chain_harness();
    h.run();
    for (choice, percent) in [("Larger interface", 110), ("Smaller interface", 100), ("Smaller interface", 90), ("Reset interface size", 100)] {
        crate::app::topbar_tests::open_entry(&mut h, "File");
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Appearance").click();
        h.run_steps(3);
        let reset = h.get_by_role_and_label(Role::Button, "Reset interface size").accesskit_node().is_disabled();
        assert_eq!(reset, h.state().interface_size().percent() == 100);
        h.get_by_role_and_label(Role::Button, choice).click();
        h.run_steps(4);
        assert_eq!(h.state().interface_size().percent(), percent, "{choice}");
    }
}
