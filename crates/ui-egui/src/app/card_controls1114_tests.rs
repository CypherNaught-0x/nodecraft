//! #1114: a card's controls take clicks only while a control row is at least
//! `control_min_screen` points tall on screen. Zoomed out further they keep their look, a click
//! on one goes to the card (select, drag), hovering says to zoom in, and the wheel pans the
//! canvas rather than scrolling a body that takes no input.
use super::tests::{schema_harness, spec};
use super::*;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use nodecraft_types::ParamControl;

const ID: NodeId = NodeId::from_bytes([3; 16]);

fn toggles(count: usize, zoom: f32) -> Harness<'static, NodeCraftApp> {
    let mut h = schema_harness((0..count).map(|n| spec(&format!("p{n}"), ParamControl::Toggle, Value::Bool(false))).collect());
    h.state_mut().view.zoom = zoom;
    h.run();
    h
}

fn value(h: &Harness<'static, NodeCraftApp>, name: &str) -> Option<Value> {
    let canvas = h.state().canvas;
    h.state().session.document().canvases().get(&canvas)?.nodes().get(&ID)?.params.get(name).cloned()
}

fn click(h: &mut Harness<'static, NodeCraftApp>, at: egui::Pos2) {
    h.hover_at(at);
    h.run();
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.run();
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(3);
}

fn below_threshold() -> f32 {
    let zoom = (crate::card::edit_min_zoom(&crate::theme::DARK) + crate::card::BODY_MIN_ZOOM) / 2.0;
    assert!(zoom > crate::card::BODY_MIN_ZOOM && zoom < crate::card::edit_min_zoom(&crate::theme::DARK));
    zoom
}

#[test]
fn card_controls1114_take_clicks_at_editing_zoom() {
    let mut h = toggles(2, 1.0);
    let at = h.get_by_role_and_label(Role::CheckBox, "p0").rect().center();
    click(&mut h, at);
    assert_eq!(value(&h, "p0"), Some(Value::Bool(true)), "at 100% a click toggles the control");
}

#[test]
fn card_controls1114_too_small_to_aim_at_give_the_click_to_the_card() {
    let mut h = toggles(2, below_threshold());
    let control = h.get_by_role_and_label(Role::CheckBox, "p0");
    assert!(control.accesskit_node().is_disabled(), "the control says it takes no input");
    let at = control.rect().center();
    assert!(!h.state().selection.contains(ID));
    click(&mut h, at);
    assert_eq!(value(&h, "p0"), Some(Value::Bool(false)), "the control did not change");
    assert!(h.state().selection.contains(ID), "the click selected the card instead");
}

#[test]
fn card_controls1114_hovering_small_controls_says_to_zoom_in() {
    let mut h = toggles(2, below_threshold());
    let at = h.get_by_role_and_label(Role::CheckBox, "p0").rect().center();
    h.hover_at(at);
    // Past the tooltip delay, holding still.
    for _ in 0..90 {
        h.step();
    }
    assert!(h.query_by_label(crate::card::ZOOM_TO_EDIT).is_some(), "hovering says how to edit");

    let mut h = toggles(2, 1.0);
    let at = h.get_by_role_and_label(Role::CheckBox, "p0").rect().center();
    h.hover_at(at);
    for _ in 0..90 {
        h.step();
    }
    assert!(h.query_by_label(crate::card::ZOOM_TO_EDIT).is_none(), "nothing to say at editing zoom");
}

#[test]
fn card_controls1114_a_card_is_dragged_by_its_small_controls() {
    let mut h = toggles(2, below_threshold());
    let canvas = h.state().canvas;
    let before = h.state().session.document().canvases()[&canvas].nodes()[&ID].pos;
    let at = h.get_by_role_and_label(Role::CheckBox, "p0").rect().center();
    h.hover_at(at);
    h.run();
    h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.run();
    for step in 1..=8 {
        h.hover_at(at + egui::Vec2::new(8.0 * step as f32, 0.0));
        h.run();
    }
    let end = at + egui::Vec2::new(64.0, 0.0);
    h.event(egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(3);
    let after = h.state().session.document().canvases()[&canvas].nodes()[&ID].pos;
    assert!(after.x > before.x + 10.0, "the card moved: {before:?} -> {after:?}");
    assert_eq!(value(&h, "p0"), Some(Value::Bool(false)));
}

#[test]
fn card_controls1114_the_threshold_keeps_a_control_row_at_least_the_minimum_on_screen() {
    let t = &crate::theme::DARK;
    let zoom = crate::card::edit_min_zoom(t);
    assert!(zoom > crate::card::BODY_MIN_ZOOM && zoom <= 1.0, "{zoom}");
    assert!((t.body_size + t.control_gap) * zoom >= t.control_min_screen - 1e-4);
    // Hostile tokens fall back to the body's own threshold rather than NaN or zero.
    let mut broken = *t;
    broken.body_size = 0.0;
    broken.control_gap = 0.0;
    assert_eq!(crate::card::edit_min_zoom(&broken), crate::card::BODY_MIN_ZOOM);
    broken.control_min_screen = f32::NAN;
    assert_eq!(crate::card::edit_min_zoom(&broken), crate::card::BODY_MIN_ZOOM);
}

#[test]
fn card_controls1114_the_wheel_over_small_controls_pans_the_canvas() {
    // Taller than the card, so at editing zoom the body itself would scroll first (#413).
    let mut h = toggles(40, below_threshold());
    let card = h.state().view.rect_to_screen(h.state().viewport.min, *h.state().painted.get(&ID).unwrap());
    let row = h.get_by_role_and_label(Role::CheckBox, "p1").rect().min.y - card.min.y;
    let pan = h.state().view.pan;
    let at = card.intersect(h.state().viewport).center();
    super::scroll413_tests::notch(&mut h, at, egui::Vec2::new(0.0, -40.0));
    let card = h.state().view.rect_to_screen(h.state().viewport.min, *h.state().painted.get(&ID).unwrap());
    assert!((h.get_by_role_and_label(Role::CheckBox, "p1").rect().min.y - card.min.y - row).abs() < 0.5, "the body did not scroll");
    assert!((h.state().view.pan.y - pan.y + 40.0).abs() < 1.0, "the canvas took the whole scroll: {pan:?} -> {:?}", h.state().view.pan);
}

#[test]
fn card_controls1114_a_slider_drag_that_crosses_the_threshold_still_commits() {
    for zoom_out in [false, true] {
        let mut h = schema_harness(vec![spec(
            "level",
            ParamControl::Slider {
                min: Some(nodecraft_types::Number::new(0.0).unwrap()),
                max: Some(nodecraft_types::Number::new(1.0).unwrap()),
                step: nodecraft_types::Number::new(0.01).unwrap(),
            },
            Value::Number(nodecraft_types::Number::new(0.0).unwrap()),
        )]);
        h.run();
        let track = h.get_by_role(Role::Slider).rect();
        let (start, end) = (track.left_center() + egui::Vec2::new(2.0, 0.0), track.center());
        h.drag_at(start);
        h.run();
        h.hover_at(end);
        h.run();
        // Zoom out past the threshold about the pointer while the slider is held.
        if zoom_out {
            let (origin, factor) = (h.state().viewport.min, below_threshold() / h.state().view.zoom);
            h.state_mut().view.zoom_at(origin, end, factor);
            h.run();
        }
        h.drop_at(end);
        h.run_steps(3);
        assert!(
            matches!(value(&h, "level"), Some(Value::Number(n)) if n.get() > 0.2),
            "zoomed out {zoom_out}: the drag committed its value: {:?}",
            value(&h, "level")
        );
    }
}
