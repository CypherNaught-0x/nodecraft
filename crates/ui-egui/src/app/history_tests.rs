//! The history strip on a card with results (#81), driven through real pointer and key events.
use super::tests::harness;
use super::*;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_types::GenerationId;

const NODE: NodeId = NodeId::from_bytes([3; 16]);

fn g(n: u8) -> GenerationId {
    GenerationId::from_bytes([0x40 + n; 16])
}

/// Opens the strip of a card's results from the chip called `chip`, unless it is open.
pub(super) fn open_results(h: &mut Harness<'static, NodeCraftApp>, chip: &str) {
    let at = h.get_by_label(chip);
    if at.accesskit_node().toggled() != Some(egui::accesskit::Toggled::True) {
        at.click();
        h.run();
    }
}

/// The headless app's text node with `n` results, the newest active, and its strip of them open.
fn with_results(n: u8) -> Harness<'static, NodeCraftApp> {
    let mut h = harness();
    for i in 1..=n {
        let canvas = h.state().canvas;
        let results = json!([{"node": NODE, "generation": {"id": g(i), "outputs": [{"type": "text", "value": format!("Take {i}: a forest")}]}}]);
        h.state_mut().session.dispatch("run.record", &json!({"canvas": canvas, "results": results})).unwrap();
    }
    h.run();
    open_results(&mut h, &if n > 1 { format!("Results: {n} of {n}") } else { "Results".to_owned() });
    h
}

fn card(app: &NodeCraftApp) -> &Node {
    app.session.document().canvases().get(&app.canvas).unwrap().nodes().get(&NODE).unwrap()
}

#[test]
fn the_strip_steps_through_results_with_buttons_chips_and_arrow_keys() {
    let mut h = with_results(3);
    assert!(h.query_by_label("Results: 3 of 3").is_some(), "the card says which one it shows");
    h.get_by_label("Previous result").click();
    h.run();
    assert_eq!(card(h.state()).active, Some(g(2)));
    h.get_by_label("Result 1 of 3").click();
    h.run();
    assert_eq!(card(h.state()).active, Some(g(1)));
    assert!(h.query_by_label("Results: 1 of 3").is_some());
    // The clicked chip keeps focus, and → / ← step from there.
    h.key_press(egui::Key::ArrowRight);
    h.run();
    assert_eq!(card(h.state()).active, Some(g(2)));
    for _ in 0..3 {
        h.key_press(egui::Key::ArrowLeft);
        h.run();
    }
    assert_eq!(card(h.state()).active, Some(g(1)), "stops at the oldest");
    // So does the focused card.
    // The compact body's center is now usable text, so focus its background padding.
    let rect = screen_rect(h.state());
    let at = Pos2::new(rect.center().x, rect.top() + h.state().theme.tokens().card_padding * h.state().view.zoom * 0.5);
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run();
    }
    assert!(!h.state().text_focused);
    h.key_press(egui::Key::ArrowRight);
    h.run();
    assert_eq!(card(h.state()).active, Some(g(2)));
    // Each step was one undo step.
    h.state_mut().session.dispatch("edit.undo", &serde_json::Value::Null).unwrap();
    h.run();
    assert_eq!(card(h.state()).active, Some(g(1)));
}

#[test]
fn the_active_chip_stays_in_sight_however_many_results() {
    for n in [12u8, 40, 150] {
        let mut h = with_results(n);
        for _ in 0..3 {
            let card_rect = screen_rect(h.state());
            let active = card(h.state()).active.and_then(|id| card(h.state()).history.iter().position(|g| g.id == id)).unwrap();
            let chip = h.get_by_label(&format!("Result {} of {n}, active", active + 1)).rect();
            assert!(h.ctx.content_rect().contains_rect(chip), "{n} results: chip {chip:?} outside the window");
            let number = h.get_by_label(&format!("Results: {} of {n}", active + 1)).rect();
            assert!(card_rect.contains_rect(number), "{n} results: {number:?} outside card {card_rect:?}");
            h.get_by_label("Previous result").click();
            h.run();
        }
    }
}

fn screen_rect(app: &NodeCraftApp) -> Rect {
    app.view.rect_to_screen(app.viewport.min, payload_rect(&app.session, app.canvas, card(app), app.theme.tokens()))
}

#[test]
fn clicking_elsewhere_after_a_chip_takes_focus_and_arrows_back() {
    let mut h = with_results(3);
    h.get_by_label("Result 2 of 3").click();
    h.run();
    assert_eq!(card(h.state()).active, Some(g(2)));
    h.key_press(egui::Key::ArrowLeft);
    h.run();
    h.run();
    assert_eq!(card(h.state()).active, Some(g(1)), "the chip steps");
    // Now the card's text field: it gets focus, and ← moves its cursor, not the history.
    // It reaches lower than the results, which hang under the row with their chip.
    let field = screen_rect(h.state()).left_bottom() + Vec2::new(50.0, -20.0);
    h.hover_at(field);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: field, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run();
    }
    h.run();
    assert!(h.state().text_focused, "the text field keeps the focus it was given");
    h.key_press(egui::Key::ArrowRight);
    h.run();
    h.run();
    assert_eq!(card(h.state()).active, Some(g(1)), "arrows belong to the text field");
}

#[test]
fn a_card_with_many_results_draws_a_bounded_window_of_chips() {
    let mut h = with_results(40);
    assert!(h.query_by_label("Result 40 of 40, active").is_some());
    assert!(h.query_by_label("Result 1 of 40").is_none(), "far-off results have no chip");
    h.get_by_label("Previous result").click();
    h.run();
    assert!(h.query_by_label("Result 39 of 40, active").is_some());
}

#[test]
fn the_context_menu_deletes_and_extracts_and_clear_is_undoable() {
    let mut h = with_results(3);
    let nodes = |h: &Harness<'static, NodeCraftApp>| h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().len();
    h.get_by_label("Result 3 of 3, active").click_secondary();
    h.run();
    h.get_by_label("Delete result").click();
    h.run();
    assert_eq!(card(h.state()).history.iter().map(|g| g.id).collect::<Vec<_>>(), [g(1), g(2)]);
    assert_eq!(card(h.state()).active, Some(g(2)), "the neighbour takes over");

    h.get_by_label("Clear results").click();
    h.run();
    assert!(card(h.state()).history.is_empty());
    assert!(h.query_by_label("Clear results").is_none(), "no strip without results");
    h.state_mut().session.dispatch("edit.undo", &serde_json::Value::Null).unwrap();
    h.run();
    assert_eq!(card(h.state()).active, Some(g(2)));
    open_results(&mut h, "Results: 2 of 2");

    h.get_by_label("Result 1 of 2").click_secondary();
    h.run();
    h.get_by_label("Extract to canvas").click();
    h.run();
    assert_eq!(nodes(&h), 2);
    let extracted = h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().values().find(|n| n.id != NODE).unwrap().clone();
    assert_eq!(extracted.kind, "source.text");
    assert_eq!(extracted.params.get("text"), Some(&Value::Text("Take 1: a forest".into())));
    assert!(extracted.pos.x > card(h.state()).pos.x, "lands to the right of its node");
    assert!(extracted.history.is_empty(), "a source feeds downstream from its parameter");
    assert_eq!(card(h.state()).active, Some(g(2)), "extracting leaves the source alone");
    h.get_by_label("Result 2 of 2, active").click_secondary();
    h.run();
    h.get_by_label("Extract to canvas").click();
    h.run();
    let nodes = h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().clone();
    let second = nodes.values().find(|n| n.id != NODE && n.id != extracted.id).unwrap();
    assert!(second.pos.y > extracted.pos.y, "the next extract steps down rather than stacking");
}

#[test]
fn the_chip_for_results_makes_no_card_taller() {
    let empty = harness();
    let t = *empty.state().theme.tokens();
    let before = payload_rect(&empty.state().session, empty.state().canvas, card(empty.state()), &t).height();
    let h = with_results(1);
    let after = payload_rect(&h.state().session, h.state().canvas, card(h.state()), &t).height();
    assert_eq!(after, before, "it has a place on the row of the card's port");
    let (chip, card) = (h.get_by_label("Results").rect(), screen_rect(h.state()));
    let port = card.top() + crate::noodle::anchor(Rect::from_min_size(Pos2::ZERO, card.size()), Side::Output, 0, 1).y;
    assert!((chip.center().y - port).abs() < 0.5 && chip.right() < card.right() - 18.0, "{chip:?} {card:?}");
}

#[test]
fn the_only_result_offers_all_that_can_be_done_with_it_at_once() {
    let mut h = with_results(1);
    for name in ["Use this result", "Extract to canvas", "Export…", "Copy", "Delete result", "Clear results"] {
        assert!(h.query_by_label(name).is_some(), "{name}");
    }
    assert!(h.query_by_label("Result 1 of 1, active").is_none(), "there is nothing to choose from");
    h.get_by_label("Clear results").click();
    h.run();
    assert!(card(h.state()).history.is_empty());
    assert!(h.query_by_label("Results").is_none());
    h.state_mut().session.dispatch("edit.undo", &serde_json::Value::Null).unwrap();
    h.run();
    // From the keyboard too.
    h.get_by_label("Results").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    h.get_by_label("Extract to canvas").click();
    h.run();
    assert_eq!(h.state().session.document().canvases()[&h.state().canvas].nodes().len(), 2);
}

#[test]
fn the_results_hang_under_what_they_are_of_and_say_nothing_twice() {
    let h = with_results(3);
    let card = screen_rect(h.state()).shrink(8.0);
    let clear = h.get_by_label("Clear results").rect();
    let one = h.get_by_label("Result 1 of 3").rect();
    let areas = h.ctx.memory(|memory| memory.layer_ids().filter_map(|layer| memory.area_rect(layer.id)).collect::<Vec<_>>());
    let popover = areas.into_iter().filter(|area| area.contains_rect(one)).min_by(|a, b| a.area().total_cmp(&b.area())).unwrap();
    assert!((popover.left() - card.left()).abs() <= 1.0 && (popover.right() - card.right()).abs() <= 1.0, "{popover:?} under {card:?}");
    assert!((clear.center().y - one.center().y).abs() < 0.5, "one row");
    let chip = h.get_by_label("Results: 3 of 3").rect();
    assert!((4.0..=8.0).contains(&(popover.top() - chip.bottom())), "{popover:?} {chip:?}");
    assert_eq!(h.query_all_by_label("Previous result").count(), 1);
}
