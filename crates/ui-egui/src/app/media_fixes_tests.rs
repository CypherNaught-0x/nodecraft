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

/// Waits until `done`, for work on other threads.
fn until(h: &mut Harness<'static, NodeCraftApp>, what: &str, mut done: impl FnMut(&Harness<'static, NodeCraftApp>) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    h.step();
    while !done(h) {
        assert!(std::time::Instant::now() < deadline, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.step();
    }
    h.run();
}

/// An app with `photo` going into a `kind` card, which has refused it.
fn refused(photo: &[u8], kind: &str) -> Harness<'static, NodeCraftApp> {
    let mut h = app_with(&[("photo", photo)]);
    let session = &mut h.state_mut().session;
    session.dispatch("node.create", &json!({"canvas": CANVAS, "id": id(2), "kind": kind, "pos": {"x": 320, "y": 0}})).unwrap();
    let edge =
        json!({"id": nodecraft_types::EdgeId::from_bytes([3; 16]), "from": {"node": id(1), "port": "out"}, "to": {"node": id(2), "port": "image"}, "order": 0});
    session.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": edge})).unwrap();
    until(&mut h, "the card refuses", |h| h.state().live.failure(CANVAS, id(2)).is_some());
    h
}

/// The photos phones take: 24 megapixels held upright, and 48.
#[test]
fn a_phone_photo_that_is_too_large_is_offered_to_be_reduced() {
    for (size, turned, says) in [((5712, 4284), true, "24.5 megapixels"), ((8064, 6048), false, "48.8 megapixels")] {
        let h = refused(&nodecraft_media::photo_jpeg((16, 16), size, turned).unwrap(), "image.blur");
        let why = h.state().live.failure(CANVAS, id(2)).unwrap();
        assert!(why.contains(says), "{why}");
        assert!(h.query_by_label("This photo is too large").is_some(), "{says}");
        assert!(h.query_by_label("Reduce to 16 MP").is_some(), "{says}");
    }
}

/// A Resize card couldn't take it either, so offering one would go on for ever.
#[test]
fn a_photo_no_card_takes_says_so_and_offers_nothing() {
    let photo = nodecraft_media::photo_jpeg((16, 16), (12000, 9000), false).unwrap();
    for kind in ["image.blur", "image.resize"] {
        let h = refused(&photo, kind);
        let why = h.state().live.failure(CANVAS, id(2)).unwrap();
        assert!(why.contains("108.0 megapixels") && why.contains("another app"), "{kind}: {why}");
        assert!(h.query_by_label("This photo is too large").is_some(), "{kind}");
        assert!(h.query_by_label("Reduce to 16 MP").is_none(), "{kind}");
    }
}

#[test]
fn a_card_that_refuses_a_large_photo_offers_to_reduce_it_and_then_works() {
    let pixels = [90, 120, 150, 255].repeat(4200 * 4100);
    let png = nodecraft_media::encode_png(4200, 4100, &pixels, &Default::default()).unwrap();
    // The cheapest card that only takes 16 megapixels: what it does isn't what is tested.
    let mut h = refused(&png, "image.duplicate");
    assert!(h.query_by_label_contains("This photo is too large").is_some());
    // The notice says why; put right, it has nothing left to tell.
    let why = crate::palette::sentence(h.state().live.failure(CANVAS, id(2)).unwrap());
    assert!(why.starts_with(char::is_uppercase) && h.state().notices.kind_of(&why).is_some(), "{why}: {:?}", h.state().notice);
    h.get_by_label("Reduce to 16 MP").click();
    h.run_steps(3);
    assert!(h.state().notices.kind_of(&why).is_none() && h.state().notice.is_none(), "{:?}", h.state().notice);
    until(&mut h, "the smaller photo is taken", |h| {
        h.state().session.document().canvases().get(&CANVAS).unwrap().nodes().get(&id(2)).unwrap().active.is_some()
    });
    pictures(&mut h);
    assert!(h.query_by_label("Reduce to 16 MP").is_none());
    assert_eq!(h.state().session.document().canvases().get(&CANVAS).unwrap().nodes().len(), 3);
}

/// In a small window, and in one that shows no more than the card that was pressed: the added card
/// is in view when it comes, and still is with its picture on it.
#[test]
fn the_card_reduce_adds_is_in_view_and_stays_so() {
    let pixels = [90, 120, 150, 255].repeat(4200 * 4100);
    let png = nodecraft_media::encode_png(4200, 4100, &pixels, &Default::default()).unwrap();
    for size in [Vec2::new(640.0, 400.0), Vec2::new(1000.0, 700.0)] {
        let mut h = refused(&png, "image.duplicate");
        h.set_size(size);
        h.run_steps(3);
        // The photo at the bottom of the window, so what goes under it is past the edge.
        let t = h.state().theme.tokens();
        let area = h.state().usable_canvas(t);
        let press = h.get_by_label("Reduce to 16 MP").rect();
        h.state_mut().view.pan_by(area.right_bottom() - press.right_bottom() - Vec2::splat(8.0));
        h.run_steps(2);
        h.get_by_label("Reduce to 16 MP").click();
        h.run_steps(3);
        let canvas = |h: &Harness<'static, NodeCraftApp>| h.state().session.document().canvases().get(&CANVAS).unwrap().clone();
        let resize = canvas(&h).nodes().values().find(|node| node.kind == "image.resize").unwrap().id;
        super::free_spot::assert_in_view(h.state(), resize, &format!("{size:?}, added"));
        until(&mut h, "the smaller photo is taken", |h| canvas(h).nodes()[&id(2)].active.is_some());
        pictures(&mut h);
        super::free_spot::assert_in_view(h.state(), resize, &format!("{size:?}, done"));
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

    // One without a profile, and one whose profile can't be used, have nothing to choose.
    let plain = nodecraft_media::encode_png(2, 2, &[9; 16], &Default::default()).unwrap();
    for png in [plain, nodecraft_media::unusable_profile_png().unwrap()] {
        let mut h = app_with(&[("plain.png", &png)]);
        open_menu(&mut h, id(1));
        assert!(h.query_by_label("Use embedded color profile").is_none() && h.query_by_label("Ignore embedded color profile").is_none());
    }
}
