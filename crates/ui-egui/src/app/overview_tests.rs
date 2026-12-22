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
        incomplete: None,
    };
    app.session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": chain_id(2), "generation": generation}]})).unwrap();
    h.run();
    assert!(says(&h, chain_id(2), card::overview::HAS_RESULT), "{:?}", painted(&h, chain_id(2)));
    // At reading zoom the body is back, and the overview's words are gone.
    h.state_mut().view.zoom = 0.9;
    h.run();
    assert!(!says(&h, chain_id(2), card::overview::HAS_RESULT));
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
