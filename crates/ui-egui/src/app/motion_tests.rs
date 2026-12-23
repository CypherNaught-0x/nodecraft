//! What moves by itself: menus that open and what waits, with full and with less motion.
use super::appearance::tests::assert_still;
use super::tests::{chain_harness, chain_id};
use super::topbar_tests::open_entry;
use super::*;
use crate::card::states::{Kind, Mark, Status};
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use std::time::Duration;

type Shell = Harness<'static, NodeCraftApp>;

fn running() -> Status {
    Status { marks: vec![Mark { kind: Kind::Running(Some(0.4)), word: "40 %".into(), said: "40 %".into(), about: "".into(), act: None }], ..Default::default() }
}

/// Three cards at reading size, a wire between each two; the middle one runs.
fn scene() -> Shell {
    let mut h = chain_harness();
    let canvas = h.state().canvas;
    for (n, x, y) in [(2, 560.0, 120.0), (3, 860.0, 480.0)] {
        h.state_mut().session.dispatch("node.move", &json!({"canvas": canvas, "id": chain_id(n), "pos": {"x": x, "y": y}})).unwrap();
    }
    h.state_mut().view = CanvasView { pan: Vec2::new(60.0, 160.0), zoom: 0.8 };
    h.state_mut().card_states.posed.insert(chain_id(2), running());
    h.run_steps(30);
    h
}

fn less(h: &mut Shell, motion: &str) {
    h.state_mut().session.dispatch("view.motion.set", &json!({"motion": motion})).unwrap();
    h.run_steps(2);
}

#[test]
fn a_ring_that_turns_stands_still_with_less_motion() {
    for (reduced, turns) in [(false, true), (true, false)] {
        let mut h = Harness::builder().with_step_dt(1.0 / 60.0).build_ui(|ui| crate::controls::busy(ui, ThemeKind::Dark.tokens(), "Reading the file…"));
        crate::theme::apply(&h.ctx, ThemeKind::Dark);
        crate::theme::set_reduced_motion(&h.ctx, reduced);
        let ring = |h: &Harness<'static>| h.output().shapes.iter().map(|shape| format!("{:?}", shape.shape)).collect::<Vec<_>>();
        h.run_steps(3);
        let before = ring(&h);
        assert!(h.query_by_role(Role::ProgressIndicator).is_some() && h.query_by_label("Reading the file…").is_some());
        let wait = h.output().viewport_output.get(&egui::ViewportId::ROOT).unwrap().repaint_delay;
        assert!(wait < Duration::from_secs(1), "it still looks whether the work is done");
        h.run_steps(1);
        assert_eq!(ring(&h) != before, turns, "less: {reduced}");
        assert!(turns || wait >= Duration::from_millis(50), "but not in every frame: {wait:?}");
    }
}

/// Steps until the menu row called `name` is there and can be seen, and says where.
fn row(h: &mut Shell, name: &str) -> Rect {
    for _ in 0..10 {
        h.step();
        if let Some(row) = h.query_by_role_and_label(Role::Button, name)
            && opacity(h, name) > 0.0
        {
            return row.rect();
        }
    }
    panic!("no {name}");
}

/// How much of the words `name` in a menu can be seen: 1 is all, 0 none.
fn opacity(h: &Shell, name: &str) -> f32 {
    fn find(shape: &egui::Shape, name: &str) -> Option<f32> {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, name)),
            egui::Shape::Text(text) if text.galley.text() == name => {
                Some(text.opacity_factor * text.override_text_color.unwrap_or(text.fallback_color).to_normalized_gamma_f32()[3])
            }
            _ => None,
        }
    }
    h.output().shapes.iter().find_map(|shape| find(&shape.shape, name)).unwrap_or(0.0)
}

fn click_at(h: &mut Shell, pos: Pos2) {
    // As a hand does: the pointer comes, presses and lets go, a frame each.
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    h.step();
}

fn open_card_menu(h: &mut Shell) {
    let app = h.state();
    let card = app.view.rect_to_screen(app.viewport.min, app.painted[&chain_id(2)]);
    let pos = Pos2::new(card.center().x, card.top() + 6.0);
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
    }
}

#[test]
fn a_click_in_the_first_frame_of_a_menu_hits_what_is_under_the_pointer() {
    // Every place in the row counts, up to its edges: a menu that slides moves another one there.
    for share in [0.04, 0.5, 0.96] {
        let mut h = scene();
        open_card_menu(&mut h);
        let at = row(&mut h, "Select downstream");
        click_at(&mut h, Pos2::new(at.center().x, at.top() + at.height() * share));
        h.run_steps(3);
        assert_eq!(h.state().selection.nodes(), &[chain_id(2), chain_id(3)].into(), "at {share} of the row");
        assert!(h.query_by_role_and_label(Role::Button, "Select downstream").is_none(), "and the menu closes");

        let mut h = scene();
        open_entry(&mut h, "File");
        let at = row(&mut h, "Project storage…");
        assert!(!h.state().project_storage.open);
        click_at(&mut h, Pos2::new(at.center().x, at.top() + at.height() * share));
        h.run_steps(3);
        assert!(h.state().project_storage.open, "at {share} of the row");
    }
}

#[test]
fn a_menu_fades_in_where_it_stays() {
    let mut h = scene();
    h.state_mut().card_states.posed.clear();
    let time = |h: &Shell| h.ctx.input(|i| i.time);
    for (open, name) in [(open_card_menu as fn(&mut Shell), "Select downstream"), (|h| open_entry(h, "File"), "Project storage…")] {
        less(&mut h, "full");
        open(&mut h);
        let (at, began) = (row(&mut h, name), time(&h));
        let mut seen = vec![opacity(&h, name)];
        while *seen.last().unwrap() < 1.0 {
            assert!(time(&h) - began < 0.3, "{name}: {seen:?}");
            h.step();
            assert_eq!(h.get_by_role_and_label(Role::Button, name).rect(), at, "{name} never moves");
            seen.push(opacity(&h, name));
        }
        assert!(seen[0] < 0.5 && seen.is_sorted(), "{name}: {seen:?}");
        let took = time(&h) - began;
        assert!((0.1..=0.2).contains(&took), "{name} took {took} s: {seen:?}");
        assert_still(&mut h, name);
        h.key_press(egui::Key::Escape);
        h.run_steps(20);

        less(&mut h, "less");
        open(&mut h);
        assert_eq!(row(&mut h, name), at);
        assert_eq!(opacity(&h, name), 1.0, "{name} is there at once with less motion");
        assert_still(&mut h, name);
        h.key_press(egui::Key::Escape);
        h.run_steps(20);
    }
}
