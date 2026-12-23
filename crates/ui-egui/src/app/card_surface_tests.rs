//! The card as an object: which one lies on top.
use super::tests::bulk71_app;
use super::*;
use egui_kittest::{Harness, kittest::Queryable};

type Shell = Harness<'static, NodeCraftApp>;

/// Two text cards, the later one 200 to the right of the earlier and over it. Nothing is selected.
fn overlapping() -> (Shell, NodeId, NodeId) {
    let mut app = bulk71_app();
    app.selection.clear();
    let canvas = app.canvas;
    let nodes: Vec<_> = app.session.document().canvases()[&canvas].nodes().values().cloned().collect();
    let [back, front] = nodes.as_slice() else { panic!("two cards") };
    let (back, front) = (back.id, front.id);
    for (id, x) in [(back, -260.0), (front, -60.0)] {
        app.session.dispatch("node.move", &json!({"canvas": canvas, "id": id, "pos": {"x": x, "y": -120.0}})).unwrap();
    }
    let mut h = Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(120)
        .with_size(Vec2::new(1200.0, 800.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    (h, back, front)
}

fn click(h: &mut Shell, pos: Pos2) {
    h.hover_at(pos);
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run();
    }
}

/// Where a card's body is on screen.
fn body(h: &Shell, id: NodeId) -> Rect {
    let app = h.state();
    app.view.rect_to_screen(app.viewport.min, app.painted[&id])
}

/// A card's place in the order of layers: a higher one lies on top.
fn place(h: &Shell, id: NodeId) -> usize {
    let layer = card::layer(egui::LayerId::background(), id);
    h.ctx.memory(|memory| memory.layer_ids().position(|other| other == layer)).unwrap()
}

#[test]
fn a_selected_card_comes_to_the_front_and_stays_there() {
    let (mut h, back, front) = overlapping();
    assert!(place(&h, back) < place(&h, front), "the later card starts on top");
    let (left, right) = (body(&h, back), body(&h, front));
    let shared = left.intersect(right);
    assert!(shared.is_positive() && right.left() > left.left() + 40.0);

    click(&mut h, Pos2::new(left.left() + 20.0, left.bottom() - 12.0));
    assert!(h.state().selection.contains(back));
    assert!(place(&h, back) > place(&h, front), "the selected card lies on top of its neighbour");

    // What is seen is what is hit.
    click(&mut h, Pos2::new(shared.center().x, shared.bottom() - 4.0));
    assert_eq!(h.state().selection.nodes().iter().copied().collect::<Vec<_>>(), [back]);

    // Letting go of it doesn't send it back, and neither does a menu that holds the canvas.
    h.state_mut().selection.clear();
    h.run();
    assert!(place(&h, back) > place(&h, front));
    h.get_by_label("File").click();
    h.run_steps(8);
    assert!(h.query_by_label("Open recent").is_some());
    assert!(place(&h, back) > place(&h, front));
    h.key_press(egui::Key::Escape);
    h.run();
    h.state_mut().selection.only(front);
    h.run();
    assert!(place(&h, front) > place(&h, back), "the last one selected is the one on top");
}
