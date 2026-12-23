//! The card as an object: which one lies on top, what its title row says and does, and what can be
//! seen through.
use super::tests::bulk71_app;
use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_engine::import::{Incoming, import_files};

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

#[test]
fn a_card_that_comes_into_view_arrives_under_the_selected_one() {
    let (mut h, back, front) = overlapping();
    let canvas = h.state().canvas;
    let node = h.state().session.document().canvases()[&canvas].nodes()[&front].clone();
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": canvas, "id": front})).unwrap();
    h.state_mut().selection.only(back);
    h.run();
    let late = NodeId::from_bytes([99; 16]);
    let node = Node { id: late, ..node };
    h.state_mut().session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    h.run();
    assert!(body(&h, back).intersects(body(&h, late)));
    assert!(place(&h, back) > place(&h, late));
}

#[test]
fn the_title_row_is_a_part_of_its_card() {
    let (mut h, back, _) = overlapping();
    let (t, app) = (h.state().theme.tokens(), h.state());
    let object = app.view.rect_to_screen(app.viewport.min, card::object(app.painted[&back], app.view.zoom, t));
    let title = Pos2::new(object.left() + 60.0, object.top() + 12.0);
    assert!(!body(&h, back).contains(title), "above the body");

    click(&mut h, title);
    assert!(h.state().selection.contains(back), "a click on the title selects the card");
    // Its ring lies outside, round the title row too, and hides nothing.
    let ring = |shape: &egui::Shape| matches!(shape, egui::Shape::Rect(r) if r.stroke.color == t.card_stroke_selected && r.stroke_kind == egui::StrokeKind::Outside && r.rect.min.distance(object.min) < 0.1 && r.rect.max.distance(object.max) < 0.1);
    assert_eq!(h.output().shapes.iter().filter(|clipped| ring(&clipped.shape)).count(), 1);

    let from = body(&h, back).min;
    h.drag_at(title);
    h.run();
    h.hover_at(title + Vec2::new(0.0, 60.0));
    h.run();
    h.drop_at(title + Vec2::new(0.0, 60.0));
    h.run();
    assert!((body(&h, back).min - from - Vec2::new(0.0, 60.0)).length() < 8.0, "it moves by its title: {:?}", body(&h, back).min - from);

    for _ in 0..2 {
        click(&mut h, title + Vec2::new(0.0, 60.0));
    }
    let typing = h.query_all_by_role(egui::accesskit::Role::TextInput).filter(|field| field.is_focused()).count();
    assert_eq!(typing, 1, "a double click renames it");
}

/// A landscape of our own, for a card to show.
pub(in crate::app) fn picture() -> Vec<u8> {
    let (width, height) = (480_u32, 270_u32);
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
            let ridge = 0.62 + 0.07 * (fx * 6.0).sin() + 0.03 * (fx * 17.0).cos();
            let sun = ((fx - 0.62) * 1.78).hypot(fy - 0.42) < 0.13;
            let color = match (fy > ridge + 0.16, fy > ridge, sun) {
                (true, ..) => [44, 32, 74],
                (_, true, _) => [92, 54, 110],
                (_, _, true) => [255, 226, 170],
                _ => [(90.0 + 170.0 * fy) as u8, (60.0 + 90.0 * fy) as u8, (120.0 + 20.0 * fy) as u8],
            };
            rgba.extend(color.into_iter().chain([255]));
        }
    }
    nodecraft_media::encode_png(width, height, &rgba, &Default::default()).unwrap()
}

/// A small film: words, a picture, what is made of them and what is done with it.
fn film() -> (NodeCraftApp, [NodeId; 7]) {
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let old: Vec<_> = app.session.document().canvases()[&canvas].nodes().keys().copied().collect();
    for id in old {
        app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
    }
    let ids: [NodeId; 7] = std::array::from_fn(|i| NodeId::from_bytes([i as u8 + 1; 16]));
    let text = |words: &str| Value::Text(words.into());
    let cards = [
        (0, "source.text", "Mood", (0.0, 0.0), vec![("text", text("Dunes at dusk, low sun behind the ridge. Nobody in the frame."))]),
        (
            1,
            "generation.image",
            "Dune at dusk",
            (450.0, 0.0),
            vec![("model", text("openai-images.sunburst")), ("prompt", text("Same ridge, ten minutes later. Keep the haze."))],
        ),
        (2, "image.grade", "Colour grade", (900.0, 0.0), vec![]),
        (3, "structure.router", "", (0.0, 640.0), vec![]),
        (4, "generation.audio", "Narration", (450.0, 640.0), vec![("prompt", text("The desert keeps its own time."))]),
        (5, "media.export", "", (900.0, 640.0), vec![]),
    ];
    for (i, kind, title, (x, y), params) in cards {
        let values = params.into_iter().map(|(name, value)| (name.into(), value)).collect();
        let mut node = app.session.kinds().get(kind).unwrap().instantiate_instance(ids[i], Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = nodecraft_graph::Position { x, y };
        app.session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    }
    let at = nodecraft_graph::Position { x: 0.0, y: 290.0 };
    import_files(&mut app.session, canvas, at, 300.0, &[Incoming { name: "Dune reference.png", bytes: &picture() }], &[ids[6]]).unwrap();
    (app, ids)
}

pub(super) fn pictured(name: &str, size: Vec2, app: NodeCraftApp, scene: impl Fn(&mut Shell)) {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let mut h = appearance::look_tests::shell(app, size, crate::theme::ThemeKind::Dark);
    for _ in 0..60 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    scene(&mut h);
    appearance::look_tests::save_both(&mut h, std::path::Path::new(&folder), name);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_cards() {
    let window = Vec2::new(1440.0, 900.0);
    for zoom in [1.0, 0.7, 0.4, 0.15] {
        let (app, ids) = film();
        pictured(&format!("cards-{:.0}", zoom * 100.0), window, app, |h| {
            h.state_mut().view = CanvasView { zoom, pan: Vec2::new(70.0, 150.0) };
            // One with a tag, one with words that aren't saved, one selected.
            h.state_mut().selection.only(ids[6]);
            h.state_mut().apply_tag_action(super::tags::TagAction::Palette(5)).unwrap();
            h.state_mut().editors.entry(ids[0]).or_default().hidden_dirty = true;
            h.state_mut().selection.only(ids[1]);
            h.run_steps(20);
            let over = body(h, ids[2]);
            h.hover_at(Pos2::new(over.center().x, over.top() + 4.0));
            h.run_steps(20);
            assert!(h.query_by_label("Rename Dune at dusk").is_some());
        });
    }
    let (mut app, ids) = film();
    let canvas = app.canvas;
    for (id, x, y) in [(ids[1], 220.0, 40.0), (ids[2], 420.0, 150.0)] {
        app.session.dispatch("node.move", &json!({"canvas": canvas, "id": id, "pos": {"x": x, "y": y}})).unwrap();
    }
    pictured("cards-overlapping", Vec2::new(1000.0, 700.0), app, |h| {
        h.state_mut().view = CanvasView { zoom: 1.0, pan: Vec2::new(60.0, 130.0) };
        h.state_mut().selection.only(ids[1]);
        h.run_steps(20);
    });
}

/// Every kind of card there is, as it is when it has just been made.
#[test]
#[ignore = "pictures for a look by eye: NODECRAFT_SHOTS"]
fn pictures_of_every_kind_of_card() {
    let kinds: Vec<String> = NodeCraftApp::headless().unwrap().session.kinds().descriptors().map(|kind| kind.id.clone()).collect();
    for (page, kinds) in kinds.chunks(12).enumerate() {
        let mut app = NodeCraftApp::headless().unwrap();
        let canvas = app.canvas;
        let old: Vec<_> = app.session.document().canvases()[&canvas].nodes().keys().copied().collect();
        for id in old {
            app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
        }
        let mut columns = [0.0_f32; 6];
        for (i, kind) in kinds.iter().enumerate() {
            let column = i % 6;
            let id = NodeId::from_bytes([i as u8 + 1; 16]);
            let pos = json!({"x": 350.0 * column as f32, "y": columns[column]});
            if app.session.dispatch("node.create", &json!({"canvas": canvas, "id": id, "kind": kind, "pos": pos})).is_err() {
                // One that can't be made from nothing, such as a workflow's.
                continue;
            }
            let node = &app.session.document().canvases()[&canvas].nodes()[&id];
            let contract = app.session.kinds().get(kind).unwrap();
            columns[column] += card::world_size(node, Some(contract.descriptor()), crate::theme::ThemeKind::Dark.tokens()).y + 60.0;
        }
        pictured(&format!("kinds-{page}"), Vec2::new(2140.0, 1300.0), app, |h| {
            let ctx = h.ctx.clone();
            h.state_mut().dispatch_navigation(&ctx, "canvas.minimap_toggle", &json!({})).unwrap();
            h.state_mut().view = CanvasView { zoom: 1.0, pan: Vec2::new(30.0, 120.0) };
            h.run_steps(20);
        });
    }
}
