//! #1119: an empty canvas says how to add a node, its button opens the palette, and the hint goes
//! once a node exists; the sample card's tip can be dismissed.
use super::*;
use egui_kittest::kittest::Queryable;

fn empty() -> egui_kittest::Harness<'static, NodeCraftApp> {
    let mut h = super::tests::harness();
    h.state_mut().guidance = true;
    h.run();
    let canvas = h.state().canvas;
    let node = super::tests::node(h.state()).id;
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": canvas, "id": node})).unwrap();
    h.run();
    assert!(h.state().session.document().canvases().get(&canvas).unwrap().nodes().is_empty());
    h
}

#[test]
fn an_empty_canvas_shows_the_hint_and_its_button_opens_the_palette() {
    let mut h = empty();
    assert!(h.query_by_label("Double-click anywhere to add a node").is_some());
    assert!(h.query_by_label("Drop images, video or a folder here").is_some());
    assert!(h.query_by_label("Open a Technique…").is_some());
    h.get_by_label("Add a node").click();
    h.run();
    assert!(h.state().palette.is_some(), "the button opens the quick-add palette");
}

#[test]
fn adding_a_node_hides_the_hint() {
    let mut h = empty();
    let canvas = h.state().canvas;
    h.state_mut()
        .session
        .dispatch("node.create", &json!({"canvas": canvas, "id": NodeId::from_bytes([0x19; 16]), "kind": "source.image", "pos": {"x": 0.0, "y": 0.0}}))
        .unwrap();
    h.run();
    assert!(h.query_by_label("Double-click anywhere to add a node").is_none());
    assert!(h.query_by_label("Add a node").is_none());
}

#[test]
fn the_sample_cards_tip_shows_until_dismissed() {
    let mut h = super::tests::harness();
    h.state_mut().guidance = true;
    h.run();
    assert!(h.query_by_label("Drag from + to connect to a model").is_some(), "the lone sample Text card has a tip");
    h.get_by_label("Dismiss the tip").click();
    h.run();
    assert!(h.query_by_label("Drag from + to connect to a model").is_none());
}

#[test]
fn the_add_node_button_stays_with_nodes_on_the_canvas_and_opens_the_palette() {
    let mut h = super::tests::harness();
    h.state_mut().guidance = true;
    h.run();
    assert!(!h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().is_empty());
    assert!(h.state().palette.is_none());
    h.get_by_label("+ Add node").click();
    h.run();
    assert!(h.state().palette.is_some(), "the button opens the quick-add palette");
}

#[test]
fn without_guidance_the_tools_can_still_add_a_node() {
    let mut h = super::tests::harness();
    h.run();
    h.get_by_label("+ Add node");
    assert!(h.query_by_label("Drag from + to connect to a model").is_none(), "programmatic and headless windows get no first-run guidance");
}

/// Opens the palette with "+ Add node", types `query` and takes the first row.
fn add_from_the_button(h: &mut egui_kittest::Harness<'static, NodeCraftApp>, query: &str) {
    h.get_by_label("+ Add node").click();
    h.run();
    h.event(egui::Event::Text(query.into()));
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(h.state().palette.is_none(), "{:?}", h.state().notice);
}

/// The button opens the palette in the middle of the view, which on first launch is where the
/// sample card is: every new card landed on the last.
#[test]
fn cards_added_with_the_button_never_cover_each_other_and_come_into_view() {
    let mut h = super::tests::harness();
    h.set_size(Vec2::new(1400.0, 1000.0));
    h.state_mut().guidance = true;
    h.run();
    for (count, query) in [(2, "Generate image"), (3, "Generate image"), (4, "Blur"), (5, "Generate video"), (6, "Note")] {
        let before = h.state().view;
        add_from_the_button(&mut h, query);
        let state = h.state();
        let painted: Vec<(NodeId, Rect)> = state.painted.iter().map(|(id, rect)| (*id, *rect)).collect();
        let added = state.selection.nodes().iter().next().copied().unwrap();
        assert_eq!(state.session.document().canvases().get(&state.canvas).unwrap().nodes().len(), count);
        for (n, (a, first)) in painted.iter().enumerate() {
            for (b, second) in painted.iter().skip(n + 1) {
                assert!(!first.intersects(*second), "{a} {first:?} covers {b} {second:?} after adding {query}");
            }
        }
        let shown = state.view.rect_to_screen(state.viewport.min, *state.painted.get(&added).unwrap());
        assert!(state.viewport.expand(1.0).contains(shown.min), "the new card is in view: {shown:?}");
        if count == 2 {
            assert_eq!(state.view, before, "with room beside the sample card, the view stays");
        }
    }
}

/// Double-clicking says where: the card goes exactly there, over whatever is under it.
#[test]
fn a_double_click_still_places_the_card_at_the_pointer() {
    let mut h = super::tests::harness();
    h.run();
    let at = Pos2::new(700.0, 520.0);
    let world = h.state().view.to_world(h.state().viewport.min, at);
    h.state_mut().palette = Some(Palette::new(world, at));
    h.run();
    h.event(egui::Event::Text("Blur".into()));
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    let added = h.state().selection.nodes().iter().next().copied().unwrap();
    let centre = h.state().painted.get(&added).unwrap().center();
    assert!((centre - world).length() < 1.0, "{centre:?} {world:?}");
}

/// The tip follows its card but never goes under the bars, the rail or the map: it is gone while there is
/// no room for it beside the +, rather than over the card.
#[test]
fn the_tip_stays_clear_of_the_frame() {
    let mut h = super::tests::harness();
    h.state_mut().guidance = true;
    h.run();
    let tip = |h: &egui_kittest::Harness<'static, NodeCraftApp>| h.query_by_label("Drag from + to connect to a model").map(|tip| tip.rect());
    let first = tip(&h).unwrap();
    // Its close button and margin are right of its words.
    let edge = h.state().usable_canvas(h.state().theme.tokens()).right() - first.right() - 50.0;
    for (by, there) in [(Vec2::new(edge - 20.0, 100.0), true), (Vec2::new(edge + 30.0, 0.0), false), (Vec2::new(-500.0, -320.0), false)] {
        let before = h.state().view.pan;
        h.state_mut().view.pan = before + by;
        h.run();
        let free = h.state().usable_canvas(h.state().theme.tokens());
        assert_eq!(tip(&h).map(|tip| free.contains_rect(tip)), there.then_some(true), "{by:?}: {:?} in {free:?}", tip(&h));
        h.state_mut().view.pan = before;
        h.run();
        assert_eq!(tip(&h), Some(first));
    }
}
