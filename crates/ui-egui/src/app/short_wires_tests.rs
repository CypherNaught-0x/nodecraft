//! A connection over a short way: dragged a few pixels out of its port, or between cards side by side.
use super::tests::port_at;
use super::*;
use egui_kittest::Harness;

const SOURCE: NodeId = NodeId::from_bytes([161; 16]);
const TARGET: NodeId = NodeId::from_bytes([162; 16]);

/// Two cards, the second `gap` right of the first and a row lower.
fn harness(zoom: f32, gap: f64, render: bool) -> Harness<'static, NodeCraftApp> {
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let ids: Vec<_> = app.session.document().canvases().get(&canvas).unwrap().nodes().keys().copied().collect();
    for id in ids {
        app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
    }
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": SOURCE, "kind": "source.text", "pos": {"x": 0, "y": 0}})).unwrap();
    app.centred = true;
    app.view = CanvasView { pan: Vec2::new(200.0, 200.0), zoom };
    let builder = Harness::builder().with_size(Vec2::new(1000.0, 700.0)).with_max_steps(160);
    let builder = if render { builder.wgpu() } else { builder };
    let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    theme::apply(&h.ctx, ThemeKind::Dark);
    h.run();
    let x = f64::from(h.state().painted.get(&SOURCE).unwrap().right()) + gap;
    h.state_mut().session.dispatch("node.create", &json!({"canvas": canvas, "id": TARGET, "kind": "text.replace", "pos": {"x": x, "y": 24}})).unwrap();
    h.run();
    h
}

/// Where the source's output and the target's input are on screen.
fn ends(h: &Harness<'static, NodeCraftApp>) -> (Pos2, Pos2) {
    let app = h.state();
    let canvas = app.session.document().canvases().get(&app.canvas).unwrap();
    let output = &canvas.nodes().get(&SOURCE).unwrap().outputs.first().unwrap().name;
    let input = &canvas.nodes().get(&TARGET).unwrap().inputs.first().unwrap().name;
    (port_at(app, SOURCE, Side::Output, output), port_at(app, TARGET, Side::Input, input))
}

/// Every wire drawn; the two in the project bar's mark are above them.
fn wires(h: &Harness<'static, NodeCraftApp>) -> Vec<[Pos2; 4]> {
    fn each(shape: &egui::Shape, found: &mut Vec<[Pos2; 4]>) {
        match shape {
            egui::Shape::CubicBezier(curve) if curve.points[0].y > 100.0 => found.push(curve.points),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| each(shape, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    h.output().shapes.iter().for_each(|shape| each(&shape.shape, &mut found));
    found
}

/// How far a drawn wire goes past its ends, to either side.
fn strays(curve: &[Pos2; 4]) -> f32 {
    let ends = Rect::from_two_pos(curve[0], curve[3]);
    noodle::samples(curve).map(|p| ends.distance_to_pos(p)).fold(0.0, f32::max)
}

#[test]
fn a_wire_dragged_a_few_pixels_is_a_few_pixels_long() {
    for zoom in [0.5, 1.0, 2.0] {
        let mut h = harness(zoom, 900.0, false);
        let (from, _) = ends(&h);
        h.hover_at(from);
        h.run();
        h.drag_at(from);
        h.run();
        for by in [Vec2::new(8.0, 3.0), Vec2::new(0.0, 14.0), Vec2::new(-20.0, 5.0), Vec2::new(-30.0, -30.0), Vec2::new(30.0, 40.0), Vec2::ZERO] {
            h.hover_at(from + by);
            h.run();
            let drawn = wires(&h);
            let [wire] = drawn.as_slice() else { panic!("{zoom} {by:?}: {drawn:?}") };
            assert!(wire[0].distance(from) < 0.5 && wire[3].distance(from + by) < 0.5, "{zoom} {by:?}: {wire:?}");
            assert!(strays(wire) <= by.length() * 0.15 + 0.01, "{zoom} {by:?}: strays {}", strays(wire));
        }
        h.drop_at(from);
        h.run();
    }
}

#[test]
fn a_wire_between_cards_side_by_side_keeps_between_them_and_can_be_clicked() {
    let mut h = harness(1.0, 30.0, false);
    let (from, to) = ends(&h);
    super::tests::wire_drag(&mut h, from, to);
    let drawn = wires(&h);
    let [wire] = drawn.as_slice() else { panic!("{drawn:?}") };
    assert!(wire[0].distance(from) < 0.5 && wire[3].distance(to) < 0.5, "{wire:?}");
    let sideways = noodle::samples(wire).map(|p| (from.x - p.x).max(p.x - to.x)).fold(0.0, f32::max);
    assert!(sideways < 3.0, "it goes {sideways} into the cards");
    let middle = noodle::point(wire, 0.5);
    h.hover_at(middle);
    h.run();
    h.drag_at(middle);
    // One frame: each counts as a quarter of a second, and a press of more than 0.8 s is no click.
    h.step();
    h.drop_at(middle);
    h.run();
    let app = h.state();
    let edge = *app.session.document().canvases().get(&app.canvas).unwrap().edges().keys().next().unwrap();
    assert!(app.selection.contains_edge(edge));
}
