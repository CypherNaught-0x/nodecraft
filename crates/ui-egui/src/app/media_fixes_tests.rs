//! What a card offers when the media it holds can't be worked on as it is.
use super::tests::{card_grip, pictures};
use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_engine::import::{Incoming, import_files};

const CANVAS: CanvasId = CanvasId::from_bytes([1; 16]);

fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

/// An app whose canvas holds `files`, one card each, from the left.
fn app_with(files: &[(&str, &[u8])]) -> Harness<'static, NodeCraftApp> {
    let mut project = Project::new(ProjectId::from_bytes([75; 16]), "Media").unwrap();
    Change::AddCanvas { canvas: Canvas::new(CANVAS, "Canvas") }.apply(&mut project).unwrap();
    let mut session = Session::new(project).unwrap();
    let files: Vec<_> = files.iter().map(|(name, bytes)| Incoming { name, bytes }).collect();
    let ids: Vec<_> = (1..=files.len() as u8).map(id).collect();
    import_files(&mut session, CANVAS, nodecraft_graph::Position { x: 0.0, y: 0.0 }, 300.0, &files, &ids).unwrap();
    let app = NodeCraftApp::from_session(session, CANVAS).unwrap();
    let mut h = Harness::builder().with_size(Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    pictures(&mut h);
    h
}

fn open_menu(h: &mut Harness<'static, NodeCraftApp>, node: NodeId) {
    let pos = card_grip(h.state(), node);
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run();
}

fn profile(h: &Harness<'static, NodeCraftApp>) -> Option<nodecraft_types::ColorProfile> {
    match h.state().session.document().canvases().get(&CANVAS).unwrap().nodes().get(&id(1)).unwrap().params.get("asset") {
        Some(Value::Media(asset)) => asset.meta.color_profile,
        other => panic!("no asset: {other:?}"),
    }
}

#[test]
fn a_card_offers_to_use_or_ignore_the_profile_its_image_embeds() {
    let png = nodecraft_media::display_p3_png(64, 64, [200, 100, 50]).unwrap();
    let mut h = app_with(&[("p3.png", &png)]);
    assert_eq!(profile(&h), Some(nodecraft_types::ColorProfile::DisplayP3));
    open_menu(&mut h, id(1));
    assert!(h.query_by_label("Use embedded color profile").is_none());
    h.get_by_label("Ignore embedded color profile").click();
    h.run();
    pictures(&mut h);
    assert_eq!(profile(&h), None);
    open_menu(&mut h, id(1));
    h.get_by_label("Use embedded color profile").click();
    h.run();
    pictures(&mut h);
    assert_eq!(profile(&h), Some(nodecraft_types::ColorProfile::DisplayP3));

    let plain = nodecraft_media::encode_png(2, 2, &[9; 16], &Default::default()).unwrap();
    let mut h = app_with(&[("plain.png", &plain)]);
    open_menu(&mut h, id(1));
    assert!(h.query_by_label("Use embedded color profile").is_none() && h.query_by_label("Ignore embedded color profile").is_none());
}
