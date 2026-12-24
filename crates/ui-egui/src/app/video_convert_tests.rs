//! A card whose video can't be edited as it is names what it is, and one press converts it.
use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_engine::import::{Incoming, import_files};
use nodecraft_types::EdgeId;

fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}
const VIDEO: u8 = 1;
const TRIM: u8 = 2;
const REFUSED: &str = "A connected video is 10-bit HEVC in HDR (HLG), which can't be edited as it is.";
const OTHER: &str = "The separator is empty.";

/// An app that can run its cards, with `clip` on one and a Trim video card it goes into.
fn app_with(clip: &[u8]) -> Harness<'static, NodeCraftApp> {
    let mut app = super::sheet_tests::empty_app();
    let canvas = app.canvas;
    let at = nodecraft_graph::Position { x: 0.0, y: 0.0 };
    import_files(&mut app.session, canvas, at, 300.0, &[Incoming { name: "phone.mov", bytes: clip }], &[id(VIDEO)]).unwrap();
    let session = &mut app.session;
    session.dispatch("node.create", &json!({"canvas": canvas, "id": id(TRIM), "kind": "video.trim", "pos": {"x": 420, "y": 0}})).unwrap();
    let wire = json!({"id": EdgeId::from_bytes([3; 16]), "from": {"node": id(VIDEO), "port": "out"}, "to": {"node": id(TRIM), "port": "video"}, "order": 0});
    session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": wire})).unwrap();
    let mut h = Harness::builder().with_size(Vec2::new(1300.0, 850.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.step();
    h
}

/// Shows frames until `done`. Steps, not runs: a card asks to be redrawn while its video is read.
fn until(h: &mut Harness<'static, NodeCraftApp>, what: &str, mut done: impl FnMut(&Harness<'static, NodeCraftApp>) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let ctx = h.ctx.clone();
    let frame = |h: &mut Harness<'static, NodeCraftApp>| {
        h.state_mut().tick_runs(&ctx);
        h.step();
    };
    frame(h);
    while !done(h) {
        assert!(std::time::Instant::now() < deadline, "{what}: {:?}", h.state().notice);
        std::thread::sleep(std::time::Duration::from_millis(5));
        frame(h);
    }
    // Two more frames, so what a press starts from is where it is drawn.
    h.run_steps(2);
}

fn canvas<'a>(h: &'a Harness<'static, NodeCraftApp>) -> &'a Canvas {
    let app = h.state();
    app.session.document().canvases().get(&app.canvas).unwrap()
}

/// The Convert for editing card, wired between the video and the Trim card.
fn conversion<'a>(h: &'a Harness<'static, NodeCraftApp>) -> Option<&'a Node> {
    let card = canvas(h).nodes().values().find(|node| node.kind == nodecraft_nodes::video_convert::ID)?;
    let wires: Vec<_> = canvas(h).edges().values().map(|edge| (edge.from.node, edge.to.node)).collect();
    assert_eq!(wires.len(), 2);
    assert!(wires.contains(&(id(VIDEO), card.id)) && wires.contains(&(card.id, id(TRIM))), "{wires:?}");
    Some(card)
}

#[test]
fn a_video_that_needs_converting_says_what_it_is_and_one_press_converts_it() {
    let mut clip = b"\x1A\x45\xDF\xA3\x9f\x42\x82\x84webm".to_vec();
    clip.resize(64, 0);
    let mut h = app_with(&clip);
    assert!(h.query_by_label("Convert for editing").is_none(), "nothing is known about it yet");
    let hash = crate::video::video_of(&canvas(&h).nodes()[&id(VIDEO)]).unwrap().hash;
    h.state_mut().videos.test_foreign(hash, "10-bit HEVC in HDR (HLG)");
    h.run_steps(3);
    assert!(h.query_by_label_contains("10-bit HEVC in HDR (HLG)").is_some());
    h.get_by_label("Convert for editing").click();
    until(&mut h, "the card is added", |h| conversion(h).is_some());
    assert!(h.state().run_confirm.is_none(), "a conversion is free, so it doesn't ask");
    let card = conversion(&h).unwrap().id;
    // There is no FFmpeg here, and the card says so.
    let app_canvas = h.state().canvas;
    until(&mut h, "the conversion ran", |h| h.state().runs.as_ref().unwrap().failure(app_canvas, card).is_some_and(|why| why.contains("ffmpeg")));
    assert!(h.query_by_label_contains("10-bit HEVC in HDR (HLG)").is_none(), "it isn't offered twice");
    // One undo step takes the card away and gives the video back to the Trim card.
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!((canvas(&h).nodes().len(), canvas(&h).edges().len()), (2, 1));
}

/// The failure of a card is no longer told once the video it couldn't take was converted for it.
#[test]
fn converting_a_video_takes_back_what_was_said_about_it() {
    let mut clip = b"\x1A\x45\xDF\xA3\x9f\x42\x82\x84webm".to_vec();
    clip.resize(64, 0);
    let mut h = app_with(&clip);
    let hash = crate::video::video_of(&canvas(&h).nodes()[&id(VIDEO)]).unwrap().hash;
    h.state_mut().videos.test_foreign(hash, "10-bit HEVC in HDR (HLG)");
    // The Trim card was refused it, and a third card failed for a reason of its own.
    let app = h.state_mut();
    let canvas_id = app.canvas;
    for (text, node) in [(REFUSED, id(TRIM)), (OTHER, id(9))] {
        app.notice = app.notices.failure(super::notices::NoticeKind::Warning, text, ((canvas_id, node), super::notices::Work::Live), None);
    }
    h.run_steps(3);
    h.get_by_label("Convert for editing").click();
    until(&mut h, "the card is added", |h| conversion(h).is_some());
    assert!(h.state().notices.kind_of(REFUSED).is_none(), "it was put right");
    assert!(h.state().notices.kind_of(OTHER).is_some());
}

/// Where there isn't room for the video and the card that converts it, that card is the one shown.
#[test]
fn the_card_convert_adds_is_in_view_and_stays_so() {
    let mut clip = b"\x1A\x45\xDF\xA3\x9f\x42\x82\x84webm".to_vec();
    clip.resize(64, 0);
    for size in [Vec2::new(640.0, 400.0), Vec2::new(900.0, 640.0)] {
        let mut h = app_with(&clip);
        h.set_size(size);
        let hash = crate::video::video_of(&canvas(&h).nodes()[&id(VIDEO)]).unwrap().hash;
        h.state_mut().videos.test_foreign(hash, "10-bit HEVC in HDR (HLG)");
        h.run_steps(3);
        let t = h.state().theme.tokens();
        let area = h.state().usable_canvas(t);
        let press = h.get_by_label("Convert for editing").rect();
        h.state_mut().view.pan_by(area.right_bottom() - press.right_bottom() - Vec2::splat(8.0));
        h.run_steps(2);
        h.get_by_label("Convert for editing").click();
        until(&mut h, "the card is added", |h| conversion(h).is_some());
        let card = conversion(&h).unwrap().id;
        super::free_spot::assert_in_view(h.state(), card, &format!("{size:?}, added"));
        let app_canvas = h.state().canvas;
        until(&mut h, "the conversion ran", |h| h.state().runs.as_ref().unwrap().failure(app_canvas, card).is_some());
        super::free_spot::assert_in_view(h.state(), card, &format!("{size:?}, done"));
    }
}

#[test]
fn a_card_that_was_given_such_a_video_offers_the_same() {
    let mut clip = b"\x1A\x45\xDF\xA3\x9f\x42\x82\x84webm".to_vec();
    clip.resize(64, 0);
    let h = app_with(&clip);
    let app = h.state();
    let why = "a connected video is AV1, which can't be edited as it is; convert it for editing first";
    let message = media_convert::message(&app.session, &app.videos, app.canvas, id(TRIM), why).unwrap();
    assert!(message.about.contains("AV1") && message.main.is_some_and(|(label, ..)| label == "Convert for editing"));
    assert!(media_convert::message(&app.session, &app.videos, app.canvas, id(TRIM), "the render failed").is_none());
    assert!(media_convert::message(&app.session, &app.videos, app.canvas, id(VIDEO), why).is_none(), "nothing is connected to it");
}

/// The whole way with a real clip: `NODECRAFT_VIDEO_TEST_SHOT=/abs/dir` also saves pictures of it.
#[test]
#[ignore = "needs installed ffmpeg with libx265, and ffprobe"]
fn actual_phone_video_is_converted_and_then_edited() {
    let ffmpeg = nodecraft_media::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let ffprobe = nodecraft_media::video_test_tool("NODECRAFT_VIDEO_TEST_FFPROBE").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("phone.mov");
    let hlg = "log-level=error:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc";
    let made = std::process::Command::new(&ffmpeg)
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=2", "-f", "lavfi", "-i", "sine=duration=2"])
        .args(["-c:v", "libx265", "-pix_fmt", "yuv420p10le", "-x265-params", hlg, "-tag:v", "hvc1", "-c:a", "aac"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(made.success());
    let mut h = app_with(&std::fs::read(&path).unwrap());
    let mut settings = NodeCraftSettings::default();
    settings.media.ffmpeg = Some(ffmpeg);
    settings.media.ffprobe = Some(ffprobe);
    let ctx = h.ctx.clone();
    h.state_mut().apply_settings(&ctx, &settings);
    let shot = |h: &mut Harness<'static, NodeCraftApp>, name: &str| {
        if let Some(dir) = std::env::var_os("NODECRAFT_VIDEO_TEST_SHOT") {
            h.render().unwrap().save(std::path::Path::new(&dir).join(name)).unwrap();
        }
    };
    until(&mut h, "the video is named", |h| h.query_by_label_contains("10-bit HEVC in HDR (HLG)").is_some());
    // The Trim card, run on the original, says the same.
    h.state_mut().media_fix_run(id(TRIM));
    let app_canvas = h.state().canvas;
    until(&mut h, "the trim refuses", |h| h.state().runs.as_ref().unwrap().failure(app_canvas, id(TRIM)).is_some());
    let offers: Vec<_> = h.query_all_by_label("Convert for editing").collect();
    assert_eq!(offers.len(), 2, "on the video and on the card it was given to");
    drop(offers);
    shot(&mut h, "convert-1-offered.png");
    h.query_all_by_label("Convert for editing").last().unwrap().click();
    until(&mut h, "converted, then trimmed", |h| canvas(h).nodes()[&id(TRIM)].active.is_some());
    assert!(conversion(&h).unwrap().active.is_some());
    until(&mut h, "the converted video plays", |h| h.query_all_by_label("Play video").count() == 2);
    shot(&mut h, "convert-2-done.png");
}
