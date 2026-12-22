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
fn next_frame(h: &Harness<'static, NodeCraftApp>) -> Duration {
    h.output().viewport_output.get(&egui::ViewportId::ROOT).unwrap().repaint_delay
}

/// Runs until nothing asks for a frame, following only what the app itself schedules.
#[track_caller]
fn assert_still(h: &mut Harness<'static, NodeCraftApp>, what: &str) {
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
    let mut h = chain_harness();
    assert_still(&mut h, "a canvas with cards and wires");

    let node = chain_id(2);
    h.state_mut().selection.only(node);
    h.run();
    assert_still(&mut h, "a selected card");

    let card = h.get_by_role_and_label(Role::Button, "File").rect().center();
    h.hover_at(card);
    h.run();
    assert_still(&mut h, "the pointer resting on a button");

    h.get_by_role_and_label(Role::Button, "File").click();
    h.run_steps(4);
    assert!(h.query_by_label("Open recent").is_some());
    assert_still(&mut h, "an open menu");
    h.key_press(egui::Key::Escape);
    h.run();

    h.get_by_role_and_label(Role::Button, "Queue").click();
    h.run();
    assert_still(&mut h, "an open panel");

    h.state_mut().view.zoom = 0.3;
    h.run();
    assert_still(&mut h, "the zoomed-out canvas");

    h.state_mut().theme = ThemeKind::Light;
    assert_still(&mut h, "after a change of theme");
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

/// The colour the last frame drew the words `text` in.
fn text_color(h: &Harness<'static, NodeCraftApp>, text: &str) -> Option<egui::Color32> {
    fn find(shape: &egui::Shape, text: &str) -> Option<egui::Color32> {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, text)),
            egui::Shape::Text(drawn) if drawn.galley.text() == text => {
                let own = drawn.galley.job.sections.first().map_or(egui::Color32::PLACEHOLDER, |section| section.format.color);
                let color = if own == egui::Color32::PLACEHOLDER { drawn.fallback_color } else { own };
                Some(drawn.override_text_color.unwrap_or(color).gamma_multiply(drawn.opacity_factor))
            }
            _ => None,
        }
    }
    h.output().shapes.iter().find_map(|clipped| find(&clipped.shape, text))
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
        h.get_by_role_and_label(Role::Button, "File").click();
        h.run_steps(6);
        assert!(h.query_by_label("Open recent").is_some(), "the menu is open");
        assert!(filled(&h, color) >= cards, "{kind:?}: {} of {cards} cards at full strength", filled(&h, color));
        // Nor do the bars, which only wait; what is off for its own reasons stays dimmed.
        assert!(h.get_by_role_and_label(Role::Button, "Fit all").accesskit_node().is_disabled());
        let shown = |label: &str| text_color(&h, label).map(|color| color.a());
        assert_eq!((shown("Budgets"), shown("Fit all")), (Some(255), Some(255)), "{kind:?}");
        assert!(shown("Fit selected").is_some_and(|alpha| alpha < 255), "{kind:?}");
        let card = h.state().painted.get(&chain_id(2)).copied().unwrap();
        let at = h.state().view.rect_to_screen(h.state().viewport.min, card).left_center() + Vec2::new(12.0, 0.0);
        h.hover_at(at);
        h.drag_at(at);
        h.drop_at(at);
        h.run_steps(3);
        assert!(h.state().selection.is_empty(), "{kind:?}: the click that closes the menu selects nothing");
    }
}
