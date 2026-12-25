//! Zoomed out below the scale its controls can be read at, a card still says what it is: its
//! title, a thumbnail or its kind, and whether it has a result.
use super::tests::{chain_harness, chain_id};
use super::*;
use egui_kittest::Harness;

/// The text painted inside a card, as `(text, screen rect, font size on screen)`.
fn painted(h: &Harness<'static, NodeCraftApp>, id: NodeId) -> Vec<(String, Rect)> {
    let card = on_screen(h, id);
    let mut out = texts(h);
    out.retain(|(_, rect)| card.expand(0.5).contains_rect(*rect));
    out
}

/// Every text painted, with where it is on screen.
pub(super) fn texts(h: &Harness<'static, NodeCraftApp>) -> Vec<(String, Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
        match shape {
            egui::Shape::Text(text) => out.push((text.galley.text().to_owned(), text.visual_bounding_rect())),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    h.output().shapes.iter().for_each(|clipped| walk(&clipped.shape, &mut out));
    out
}

fn on_screen(h: &Harness<'static, NodeCraftApp>, id: NodeId) -> Rect {
    let app = h.state();
    app.view.rect_to_screen(app.viewport.min, *app.painted.get(&id).unwrap())
}

fn says(h: &Harness<'static, NodeCraftApp>, id: NodeId, text: &str) -> bool {
    painted(h, id).iter().any(|(painted, _)| painted == text)
}

#[test]
fn a_zoomed_out_card_says_its_kind_and_whether_it_has_a_result() {
    let mut h = chain_harness();
    for zoom in [0.54, 0.4, 0.3] {
        h.state_mut().view.zoom = zoom;
        h.run();
        assert!(says(&h, chain_id(1), "Text"), "a source says its kind at {zoom}: {:?}", painted(&h, chain_id(1)));
        assert!(!says(&h, chain_id(1), "No result yet"), "a source has nothing to run");
        assert!(says(&h, chain_id(2), "Relay"), "an action says its kind at {zoom}");
        assert!(says(&h, chain_id(2), "No result yet"), "and that it has no result at {zoom}: {:?}", painted(&h, chain_id(2)));
        for (text, rect) in painted(&h, chain_id(2)) {
            assert!(rect.height() >= 8.0, "{text} stays readable at {zoom}: {rect:?}");
        }
    }
    let app = h.state_mut();
    let canvas = app.canvas;
    let generation = nodecraft_graph::Generation {
        id: nodecraft_types::GenerationId::from_bytes([9; 16]),
        outputs: vec![Value::Text("Made".into())],
        input_hash: None,
        items: Vec::new(),
        settings: Vec::new(),
        source_versions: Vec::new(),
        job_keys: None,
        incomplete: None,
    };
    app.session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": chain_id(2), "generation": generation}]})).unwrap();
    h.run();
    assert!(says(&h, chain_id(2), card::states::HAS_RESULT), "{:?}", painted(&h, chain_id(2)));
    // At reading zoom the body is back, and the overview's words are gone.
    h.state_mut().view.zoom = 0.9;
    h.run();
    assert!(!says(&h, chain_id(2), card::states::HAS_RESULT));
}

#[test]
fn a_zoomed_out_image_card_shows_a_thumbnail() {
    use nodecraft_engine::import::{Incoming, import_files};
    let mut h = super::tests::harness();
    let png = nodecraft_media::encode_png(8, 6, &[90; 8 * 6 * 4], &Default::default()).unwrap();
    let canvas = h.state().canvas;
    let id = NodeId::from_bytes([40; 16]);
    let at = nodecraft_graph::Position { x: 200.0, y: -110.0 };
    import_files(&mut h.state_mut().session, canvas, at, 300.0, &[Incoming { name: "pic.png", bytes: &png }], &[id]).unwrap();
    h.state_mut().view.zoom = 0.3;
    let picture = |h: &Harness<'static, NodeCraftApp>| {
        let card = on_screen(h, id);
        h.output().shapes.iter().any(|clipped| match &clipped.shape {
            egui::Shape::Rect(r) => r.brush.is_some() && r.rect.is_positive() && card.contains_rect(r.rect),
            egui::Shape::Mesh(mesh) => mesh.texture_id != egui::TextureId::default() && card.contains_rect(mesh.calc_bounds()),
            _ => false,
        })
    };
    let mut shown = false;
    for _ in 0..200 {
        h.run();
        shown = picture(&h);
        if shown {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(shown, "the picture is there without zooming in");
}

/// On a low card there is no room for both.
#[test]
fn nothing_is_written_under_the_icons_of_a_state() {
    use crate::card::states::{Kind, Mark, Status};
    let mut app = NodeCraftApp::headless().unwrap();
    let canvas = app.canvas;
    let old: Vec<_> = app.session.document().canvases()[&canvas].nodes().keys().copied().collect();
    for id in old {
        app.session.dispatch("node.remove", &json!({"canvas": canvas, "id": id})).unwrap();
    }
    let id = NodeId::from_bytes([1; 16]);
    app.session.dispatch("node.create", &json!({"canvas": canvas, "id": id, "kind": "video.extract_audio", "pos": {"x": 0.0, "y": 0.0}})).unwrap();
    let mark = |kind| Mark { kind, word: "Failed".into(), said: "Failed".into(), about: "".into(), act: None };
    app.card_states.posed.insert(id, Status { marks: vec![mark(Kind::Failed), mark(Kind::Stopped)], ..Status::default() });
    (app.centred, app.view) = (true, CanvasView { zoom: 0.4, pan: Vec2::new(200.0, 200.0) });
    let mut h = Harness::builder().with_size(Vec2::new(800.0, 600.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(4);
    let card = h.state().view.rect_to_screen(h.state().viewport.min, h.state().painted[&id]);
    // Two discs of 20, 4 apart.
    let corner = Rect::from_min_max(card.right_top() - Vec2::new(52.0, 0.0), card.right_top() + Vec2::new(0.0, 24.0));
    let words: Vec<_> = texts(&h).into_iter().filter(|(_, at)| card.contains(at.center())).collect();
    assert!(!words.is_empty() && words.iter().all(|(_, at)| !at.intersects(corner)), "{words:?} and {corner:?}");
}
