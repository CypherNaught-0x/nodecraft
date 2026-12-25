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
const SEPARATOR: &str = "The separator is empty.";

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
    for (text, node) in [(REFUSED, id(TRIM)), (SEPARATOR, id(9))] {
        app.notice = app.notices.failure(super::notices::NoticeKind::Warning, text, [((canvas_id, node), super::notices::Work::Live)], None);
    }
    h.run_steps(3);
    h.get_by_label("Convert for editing").click();
    until(&mut h, "the card is added", |h| conversion(h).is_some());
    assert!(h.state().notices.kind_of(REFUSED).is_none(), "it was put right");
    assert!(h.state().notices.kind_of(SEPARATOR).is_some());
}

/// A card that gets the converted video too, and failed for a reason of its own, keeps being told.
#[test]
fn converting_a_video_leaves_what_was_said_about_another_failure() {
    let mut clip = b"\x1A\x45\xDF\xA3\x9f\x42\x82\x84webm".to_vec();
    clip.resize(64, 0);
    for (why, stays) in [(SEPARATOR, true), (WHY, false)] {
        let mut h = app_with(&clip);
        let hash = crate::video::video_of(&canvas(&h).nodes()[&id(VIDEO)]).unwrap().hash;
        h.state_mut().videos.test_foreign(hash, "AV1");
        let app = h.state_mut();
        let canvas_id = app.canvas;
        app.runs.as_mut().unwrap().test_failed(canvas_id, id(TRIM), why);
        app.notice = app.notices.failure(super::notices::NoticeKind::Error, why, [((canvas_id, id(TRIM)), super::notices::Work::Run)], None);
        app.convert_video(id(VIDEO));
        assert!(conversion(&h).is_some());
        assert_eq!(h.state().notices.kind_of(why).is_some(), stays, "{why}");
    }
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
    let message = media_convert::message(&app.session, &app.videos, app.runs.as_ref(), app.canvas, id(TRIM), why).unwrap();
    assert!(message.about.contains("AV1") && message.main.is_some_and(|(label, ..)| label == "Convert for editing"));
    assert!(media_convert::message(&app.session, &app.videos, app.runs.as_ref(), app.canvas, id(TRIM), "the render failed").is_none());
    assert!(media_convert::message(&app.session, &app.videos, app.runs.as_ref(), app.canvas, id(VIDEO), why).is_none(), "nothing is connected to it");
}

const OTHER: u8 = 4;
const THROUGH: u8 = 5;
const WHY: &str = "a connected video is AV1, which can't be edited as it is; convert it for editing first";

/// Two clips that go through a Batch into the Trim card, as those chosen among a card's results do (#1248).
fn batched(first: &[u8], second: &[u8]) -> Harness<'static, NodeCraftApp> {
    let mut h = app_with(first);
    let app = h.state_mut();
    let (canvas_id, at) = (app.canvas, nodecraft_graph::Position { x: 0.0, y: 310.0 });
    import_files(&mut app.session, canvas_id, at, 300.0, &[Incoming { name: "second.mov", bytes: second }], &[id(OTHER)]).unwrap();
    let config = nodecraft_nodes::batch::config(Modality::Video);
    let mut node = app.session.kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(id(THROUGH), config, &Default::default()).unwrap();
    node.pos = nodecraft_graph::Position { x: 420.0, y: 450.0 };
    app.session.dispatch("node.add", &json!({"canvas": canvas_id, "node": node})).unwrap();
    app.session.dispatch("edge.disconnect", &json!({"canvas": canvas_id, "id": EdgeId::from_bytes([3; 16])})).unwrap();
    for (n, from, output, to, input, order) in
        [(6, VIDEO, "out", THROUGH, "in", 0), (7, OTHER, "out", THROUGH, "in", 1), (8, THROUGH, "item", TRIM, "video", 0)]
    {
        connect(app, n, (from, output), (to, input), order);
    }
    h
}

fn connect(app: &mut NodeCraftApp, n: u8, from: (u8, &str), to: (u8, &str), order: u32) {
    let ends = (json!({"node": id(from.0), "port": from.1}), json!({"node": id(to.0), "port": to.1}));
    let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": ends.0, "to": ends.1, "order": order});
    app.session.dispatch("edge.connect", &json!({"canvas": app.canvas, "edge": edge})).unwrap();
}

/// Two files that are told apart, and that nothing here can read.
fn clips() -> [Vec<u8>; 2] {
    [0, 1].map(|last| {
        let mut clip = b"\x1A\x45\xDF\xA3\x9f\x42\x82\x84webm".to_vec();
        clip.resize(64, 0);
        clip.push(last);
        clip
    })
}

/// The video of card `card` has been looked at, and is AV1.
fn is_foreign(h: &mut Harness<'static, NodeCraftApp>, card: u8) {
    let hash = crate::video::video_of(&canvas(h).nodes()[&id(card)]).unwrap().hash;
    h.state_mut().videos.test_foreign(hash, "AV1");
}

/// What the Trim card says when a video it was given has to be converted.
fn says(h: &Harness<'static, NodeCraftApp>) -> Option<crate::card::states::Message> {
    let app = h.state();
    media_convert::message(&app.session, &app.videos, app.runs.as_ref(), app.canvas, id(TRIM), WHY)
}

fn main_of(h: &Harness<'static, NodeCraftApp>) -> Option<&'static str> {
    says(h).and_then(|message| message.main).map(|(label, ..)| label)
}

/// What the Batch collects, in its order.
fn collected(h: &Harness<'static, NodeCraftApp>) -> Vec<(EdgeId, NodeId)> {
    canvas(h).edges().values().filter(|edge| edge.to.node == id(THROUGH)).map(|edge| (edge.id, edge.from.node)).collect()
}

fn conversion_of(h: &Harness<'static, NodeCraftApp>, card: u8) -> Option<NodeId> {
    nodecraft_engine::convert_cmds::conversion(canvas(h), id(card))
}

fn conversions(h: &Harness<'static, NodeCraftApp>) -> usize {
    canvas(h).nodes().values().filter(|node| node.kind == nodecraft_nodes::video_convert::ID).count()
}

/// How often `card` ran, and nothing runs any more. There is no FFmpeg here: a card that ran says so.
fn ran(h: &mut Harness<'static, NodeCraftApp>, card: NodeId) -> usize {
    until(h, "everything ran", |h| !h.state().runs.as_ref().unwrap().is_busy());
    let runs = h.state().runs.as_ref().unwrap();
    let jobs: BTreeSet<_> = runs.jobs().iter().filter(|job| job.node == card).map(|job| job.key.run).collect();
    assert!(jobs.is_empty() || runs.failure(h.state().canvas, card).is_some_and(|why| why.contains("ffmpeg")), "{card:?}");
    jobs.len()
}

/// As if the Convert for editing card `card` had made its video.
fn converted(h: &mut Harness<'static, NodeCraftApp>, card: NodeId) {
    let app = h.state_mut();
    let hash = app.session.import_asset(card.as_bytes()).unwrap();
    let video = nodecraft_types::Value::Media(nodecraft_types::AssetRef { hash, mime: "video/webm".parse().unwrap(), meta: Default::default() });
    let result = nodecraft_graph::Generation::new(nodecraft_types::GenerationId::from_bytes(*card.as_bytes()), vec![video]);
    app.session.dispatch("run.record", &json!({"canvas": app.canvas, "results": [{"node": card, "generation": result}]})).unwrap();
}

/// Gives the project a storage of its own, which [`hold`] can keep in use. Its folder comes first, so that it
/// is dropped after the app that has it open.
fn stored(mut h: Harness<'static, NodeCraftApp>) -> (tempfile::TempDir, Harness<'static, NodeCraftApp>) {
    let dir = tempfile::tempdir().unwrap();
    h.state_mut().session.attach_storage(Box::new(nodecraft_format::NativeStorage::new(dir.path().join("recovery")).unwrap())).unwrap();
    (dir, h)
}

/// While this is held a conversion waits for its clip, so it is still going however fast it would fail.
fn hold(h: &Harness<'static, NodeCraftApp>) -> super::layer_fonts::busy::Hold {
    super::layer_fonts::busy::Hold::new(h.state().session.assets())
}

/// The card that edits several clips offers to convert the one that needs it, and gets it converted, in its
/// place. A Batch takes only what is there already, so the conversion runs first, and the card after it.
#[test]
fn a_card_behind_a_batch_converts_the_clip_that_needs_it_and_then_runs() {
    let [first, second] = clips();
    let (_dir, mut h) = stored(batched(&first, &second));
    assert_eq!(says(&h), None, "nobody knows yet which of the two it is");
    is_foreign(&mut h, OTHER);
    assert_eq!(main_of(&h), Some("Convert for editing"));
    failed(&mut h);
    h.state_mut().convert_video(id(TRIM));
    assert!(!still_told(&h), "it was put right");
    let convert = conversion_of(&h, OTHER).unwrap();
    let taken = [(EdgeId::from_bytes([6; 16]), id(VIDEO)), (EdgeId::from_bytes([7; 16]), convert)];
    assert_eq!(collected(&h), taken);
    assert!(h.state().run_confirm.is_none(), "a conversion is free, so it doesn't ask");
    assert_eq!((ran(&mut h, convert), ran(&mut h, id(TRIM))), (1, 0), "it ran, and the card doesn't run without it");

    // Pressed again, it is that conversion that is tried again, and never the clip that needs none.
    let conversion_failed = h.state().notice.clone().unwrap();
    assert!(conversion_failed.contains("ffmpeg"), "{conversion_failed}");
    let told = says(&h).unwrap();
    assert!(told.about.contains("no result yet") && told.main.is_some_and(|(label, ..)| label == "Convert for editing"), "{told:?}");
    h.state_mut().convert_video(id(TRIM));
    assert!(h.state().notices.kind_of(&conversion_failed).is_none(), "it is tried again");
    assert_eq!((conversions(&h), collected(&h)), (1, taken.to_vec()));
    assert_eq!((ran(&mut h, convert), ran(&mut h, id(TRIM))), (2, 0));

    // Once it has its video, the card that waited runs by itself.
    let busy = hold(&h);
    h.state_mut().convert_video(id(TRIM));
    let ctx = h.ctx.clone();
    h.state_mut().tick_runs(&ctx);
    assert!(says(&h).unwrap().about.contains("runs when that is done"));
    drop(busy);
    converted(&mut h, convert);
    until(&mut h, "the card after it ran", |h| h.state().runs.as_ref().unwrap().jobs().iter().any(|job| job.node == id(TRIM)));
    assert_eq!((ran(&mut h, convert), ran(&mut h, id(TRIM)), conversions(&h)), (3, 1, 1));
    // And what is left to do is to run it.
    let told = says(&h).unwrap();
    assert!(told.about.contains("same after another run") && told.main.is_some_and(|(label, ..)| label == "Run again"), "{told:?}");
    h.state_mut().convert_video(id(TRIM));
    assert_eq!((ran(&mut h, convert), ran(&mut h, id(TRIM)), conversions(&h)), (3, 2, 1));
}

/// Puts a card of `kind` that is bypassed, between the first clip and the Trim card.
fn past_a_bypassed_card(h: &mut Harness<'static, NodeCraftApp>, mut card: Node, input: &str) {
    let app = h.state_mut();
    card.config.insert(nodecraft_nodes::bypass::BYPASS_CONFIG.into(), nodecraft_types::Value::Bool(true));
    card.pos = nodecraft_graph::Position { x: 420.0, y: 450.0 };
    app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": card})).unwrap();
    app.session.dispatch("edge.disconnect", &json!({"canvas": app.canvas, "id": EdgeId::from_bytes([3; 16])})).unwrap();
    connect(app, 6, (VIDEO, "out"), (THROUGH, input), 0);
    connect(app, 8, (THROUGH, "out"), (TRIM, "video"), 0);
}

/// The clip a bypassed card passes on is the one to convert, and the card after it is put right by that.
#[test]
fn a_card_behind_a_bypassed_one_converts_the_clip_that_reaches_it() {
    let [clip, _] = clips();
    let mut h = app_with(&clip);
    let reverse = h.state().session.kinds().get("video.reverse").unwrap().instantiate_instance(id(THROUGH), Default::default(), &Default::default()).unwrap();
    past_a_bypassed_card(&mut h, reverse, "video");
    is_foreign(&mut h, VIDEO);
    assert_eq!(main_of(&h), Some("Convert for editing"));
    failed(&mut h);
    h.state_mut().convert_video(id(VIDEO));
    assert!(!still_told(&h), "it was put right");
    let convert = conversion_of(&h, VIDEO).unwrap();
    assert_eq!(collected(&h), [(EdgeId::from_bytes([6; 16]), convert)]);
    assert!(says(&h).unwrap().about.contains("no result yet"));

    // With the conversion itself left out, the original arrives again, and another one wouldn't help.
    let params = json!({"canvas": h.state().canvas, "nodes": [convert], "bypassed": true});
    h.state_mut().session.dispatch("node.bypass_set", &params).unwrap();
    let told = says(&h).unwrap();
    assert!(told.about.contains("is bypassed") && told.main.is_none(), "{told:?}");
}

/// A bypassed card with two videos passes on the first of them: the other isn't converted for the card after it.
#[test]
fn a_clip_a_bypassed_card_keeps_to_itself_isnt_converted_for_the_next() {
    let [first, second] = clips();
    let mut h = app_with(&first);
    let port = |name: &str| nodecraft_graph::Port { name: name.into(), port_type: nodecraft_types::PortType { modality: Modality::Video, many: false } };
    let mut mix = Node::new(id(THROUGH), "plugin.gone");
    (mix.inputs, mix.outputs) = (vec![port("a"), port("b")], vec![port("out")]);
    past_a_bypassed_card(&mut h, mix, "a");
    let app = h.state_mut();
    let at = nodecraft_graph::Position { x: 0.0, y: 310.0 };
    import_files(&mut app.session, app.canvas, at, 300.0, &[Incoming { name: "second.mov", bytes: &second }], &[id(OTHER)]).unwrap();
    connect(app, 7, (OTHER, "out"), (THROUGH, "b"), 0);
    is_foreign(&mut h, OTHER);
    h.state_mut().convert_video(id(TRIM));
    assert_eq!((conversion_of(&h, OTHER), conversion_of(&h, VIDEO).is_some()), (None, true), "the one that reaches it");
}

/// Tells that the Trim card was refused its videos.
fn failed(h: &mut Harness<'static, NodeCraftApp>) {
    let app = h.state_mut();
    let card = (app.canvas, id(TRIM));
    app.notice = app.notices.failure(super::notices::NoticeKind::Error, REFUSED, [(card, super::notices::Work::Run)], None);
}

fn still_told(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.state().notices.kind_of(REFUSED).is_some()
}

/// Converted from the clips' own cards, the card behind the Batch is put right by the last of them.
#[test]
fn a_failure_behind_a_batch_is_told_until_every_clip_it_needs_is_converted() {
    let [first, second] = clips();
    let mut h = batched(&first, &second);
    is_foreign(&mut h, VIDEO);
    is_foreign(&mut h, OTHER);
    failed(&mut h);
    h.state_mut().convert_video(id(VIDEO));
    assert!(still_told(&h), "the other one is refused as before");
    h.state_mut().convert_video(id(OTHER));
    assert!(!still_told(&h));
}

#[test]
fn every_clip_that_needs_converting_gets_its_turn() {
    let [first, second] = clips();
    let mut h = batched(&first, &second);
    is_foreign(&mut h, VIDEO);
    is_foreign(&mut h, OTHER);
    h.state_mut().convert_video(id(TRIM));
    let cards = [VIDEO, OTHER].map(|clip| conversion_of(&h, clip).unwrap());
    assert_eq!(collected(&h), [(EdgeId::from_bytes([6; 16]), cards[0]), (EdgeId::from_bytes([7; 16]), cards[1])]);
    assert_eq!((cards.map(|card| ran(&mut h, card)), ran(&mut h, id(TRIM))), ([1, 1], 0));
    // One is done: only the other is converted again.
    converted(&mut h, cards[0]);
    h.state_mut().convert_video(id(TRIM));
    assert_eq!((cards.map(|card| ran(&mut h, card)), ran(&mut h, id(TRIM)), conversions(&h)), ([1, 2], 0, 2));
    // One found out about later is converted beside those that are.
    let app = h.state_mut();
    app.session.dispatch("edge.disconnect", &json!({"canvas": app.canvas, "id": EdgeId::from_bytes([7; 16])})).unwrap();
    connect(app, 9, (OTHER, "out"), (THROUGH, "in"), 1);
    assert_eq!(main_of(&h), Some("Convert for editing"));
    h.state_mut().convert_video(id(TRIM));
    assert_eq!((collected(&h), conversions(&h)), (vec![(EdgeId::from_bytes([6; 16]), cards[0]), (EdgeId::from_bytes([9; 16]), cards[1])], 2));
}

/// Behind a Batch that also feeds a card which takes the original, the original stays, and the card says so.
#[test]
fn a_clip_that_stays_in_its_batch_is_converted_and_the_card_says_what_to_do() {
    let [first, second] = clips();
    let (_dir, mut h) = stored(batched(&first, &second));
    is_foreign(&mut h, OTHER);
    let app = h.state_mut();
    let writes = json!({"canvas": app.canvas, "id": id(9), "kind": nodecraft_nodes::export::ID, "pos": {"x": 900, "y": 0}});
    app.session.dispatch("node.create", &writes).unwrap();
    connect(app, 9, (THROUGH, "item"), (9, "video"), 0);
    failed(&mut h);
    let busy = hold(&h);
    h.state_mut().convert_video(id(TRIM));
    assert!(still_told(&h), "that card is as it was");
    let convert = conversion_of(&h, OTHER).unwrap();
    let going = |h: &mut Harness<'static, NodeCraftApp>| {
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        let told = says(h).unwrap();
        assert!(told.title == "Converting the video first" && told.main.is_none(), "{told:?}");
        assert!(told.about.contains("yourself when that is done"), "{told:?}");
    };
    going(&mut h);
    drop(busy);
    assert_eq!(collected(&h), [(EdgeId::from_bytes([6; 16]), id(VIDEO)), (EdgeId::from_bytes([7; 16]), id(OTHER))]);
    assert_eq!((ran(&mut h, convert), ran(&mut h, id(TRIM))), (1, 0));
    // It failed: there is no converted video to connect, and the same press tries again.
    let told = says(&h).unwrap();
    assert!(told.about.contains("no result yet") && !told.about.contains("Connect"), "{told:?}");
    assert_eq!(told.main.map(|(label, ..)| label), Some("Convert for editing"));
    let busy = hold(&h);
    h.state_mut().convert_video(id(TRIM));
    going(&mut h);
    drop(busy);
    assert_eq!((ran(&mut h, convert), ran(&mut h, id(TRIM)), conversions(&h)), (2, 0, 1));
    converted(&mut h, convert);
    let told = says(&h).unwrap();
    assert!(told.about.contains("Connect the converted video to this card yourself") && told.main.is_none(), "{told:?}");
}

/// The same with real clips, one ordinary and one from a phone: one press on the card, and both are trimmed.
/// `NODECRAFT_VIDEO_TEST_SHOT=/abs/dir` also saves pictures of it.
#[test]
#[ignore = "needs installed ffmpeg with libx265, and ffprobe"]
fn actual_clips_behind_a_batch_are_converted_and_then_edited() {
    let tools = Tools::from_env();
    let mut h = batched(&tools.ordinary(), &tools.phone());
    tools.install(&mut h);
    until(&mut h, "the video is named", |h| h.query_by_label_contains("10-bit HEVC in HDR (HLG)").is_some());
    h.state_mut().media_fix_run(id(TRIM));
    let app_canvas = h.state().canvas;
    until(&mut h, "the trim refuses", |h| h.state().runs.as_ref().unwrap().failure(app_canvas, id(TRIM)).is_some());
    shot(&mut h, "batch-1-offered.png");
    let offers: Vec<_> = h.query_all_by_label("Convert for editing").map(|offer| offer.rect().center()).collect();
    assert_eq!(offers.len(), 2, "on the video and on the card it was given to");
    h.query_all_by_label("Convert for editing").max_by(|a, b| a.rect().center().x.total_cmp(&b.rect().center().x)).unwrap().click();
    // The view went to the new card, and the one that waits is outside of it.
    until(&mut h, "it is converting", |h| conversion_of(h, OTHER).is_some());
    h.state_mut().bring_into_view(&[id(TRIM)]);
    until(&mut h, "the card says so", |h| h.query_by_label_contains("Converting the video first").is_some());
    shot(&mut h, "batch-2-converting.png");
    let whole = |h: &Harness<'static, NodeCraftApp>| {
        let trim = &canvas(h).nodes()[&id(TRIM)];
        trim.history.iter().find(|result| Some(result.id) == trim.active).is_some_and(|result| result.items.len() == 2 && result.incomplete.is_none())
    };
    until(&mut h, "both are trimmed", whole);
    assert_eq!(conversions(&h), 1);
    let convert = conversion_of(&h, OTHER).unwrap();
    assert_eq!(collected(&h)[1].1, convert);
    until(&mut h, "nothing is left to say", |h| h.query_by_label_contains("needs converting").is_none());
    shot(&mut h, "batch-3-done.png");
}

/// The project's storage is in use when the conversion wants its clip, and again when the card that waited
/// for it does. Each says so and goes on when it is free, and one press is enough for both.
#[test]
#[ignore = "needs installed ffmpeg with libx265, and ffprobe"]
fn actual_clips_behind_a_batch_wait_for_busy_storage_twice() {
    let tools = Tools::from_env();
    let (_dir, mut h) = stored(batched(&tools.ordinary(), &tools.phone()));
    tools.install(&mut h);
    until(&mut h, "the video is named", |h| h.query_by_label_contains("10-bit HEVC in HDR (HLG)").is_some());
    let job = |h: &Harness<'static, NodeCraftApp>, card: NodeId| h.state().runs.as_ref().unwrap().jobs().iter().rfind(|job| job.node == card).cloned();
    let waits = |h: &Harness<'static, NodeCraftApp>, card: NodeId| job(h, card).is_some_and(|job| job.status() == "Waiting for the project's storage");

    let first = hold(&h);
    h.state_mut().convert_video(id(TRIM));
    let convert = conversion_of(&h, OTHER).unwrap();
    until(&mut h, "the conversion waits", |h| waits(h, convert));
    assert!(says(&h).unwrap().about.contains("runs when that is done"));
    drop(first);
    // It has read its clip once FFmpeg works on it.
    let done = |h: &Harness<'static, NodeCraftApp>, card: NodeId| crate::video::video_of(&canvas(h).nodes()[&card]).is_some();
    until(&mut h, "it converts", |h| {
        done(h, convert)
            || job(h, convert).is_some_and(|job| matches!(job.state, nodecraft_engine::run_jobs::JobState::Running { fraction: Some(part), .. } if part > 0.0))
    });
    assert!(job(&h, id(TRIM)).is_none(), "a Batch takes only what is there already");
    let second = hold(&h);
    until(&mut h, "the card after it waits", |h| waits(h, id(TRIM)));
    drop(second);
    until(&mut h, "both are trimmed", |h| {
        let trim = &canvas(h).nodes()[&id(TRIM)];
        trim.history.iter().any(|result| result.items.len() == 2 && result.incomplete.is_none())
    });
    let runs =
        |card: NodeId| h.state().runs.as_ref().unwrap().jobs().iter().filter(|job| job.node == card).map(|job| job.key.run).collect::<BTreeSet<_>>().len();
    assert_eq!((runs(convert), runs(id(TRIM)), conversions(&h)), (1, 1, 1));
}

/// The whole way with a real clip: `NODECRAFT_VIDEO_TEST_SHOT=/abs/dir` also saves pictures of it.
#[test]
#[ignore = "needs installed ffmpeg with libx265, and ffprobe"]
fn actual_phone_video_is_converted_and_then_edited() {
    let tools = Tools::from_env();
    let mut h = app_with(&tools.phone());
    tools.install(&mut h);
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

/// The FFmpeg a test is told of, and clips made with it.
struct Tools {
    ffmpeg: std::path::PathBuf,
    ffprobe: std::path::PathBuf,
}

impl Tools {
    fn from_env() -> Self {
        let tool = |name| nodecraft_media::video_test_tool(name).unwrap();
        Self { ffmpeg: tool("NODECRAFT_VIDEO_TEST_FFMPEG"), ffprobe: tool("NODECRAFT_VIDEO_TEST_FFPROBE") }
    }

    fn install(&self, h: &mut Harness<'static, NodeCraftApp>) {
        let mut settings = NodeCraftSettings::default();
        (settings.media.ffmpeg, settings.media.ffprobe) = (Some(self.ffmpeg.clone()), Some(self.ffprobe.clone()));
        let ctx = h.ctx.clone();
        h.state_mut().apply_settings(&ctx, &settings);
    }

    /// Two seconds of a test picture and a tone.
    fn clip(&self, name: &str, coded: &[&str]) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let made = std::process::Command::new(&self.ffmpeg)
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=2", "-f", "lavfi", "-i", "sine=duration=2"])
            .args(coded)
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        std::fs::read(&path).unwrap()
    }

    fn phone(&self) -> Vec<u8> {
        let hlg = "log-level=error:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc";
        self.clip("phone.mov", &["-c:v", "libx265", "-pix_fmt", "yuv420p10le", "-x265-params", hlg, "-tag:v", "hvc1", "-c:a", "aac"])
    }

    fn ordinary(&self) -> Vec<u8> {
        self.clip("clip.webm", &["-c:v", "libvpx-vp9", "-b:v", "300k", "-c:a", "libopus"])
    }
}

fn shot(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    if let Some(dir) = std::env::var_os("NODECRAFT_VIDEO_TEST_SHOT") {
        h.render().unwrap().save(std::path::Path::new(&dir).join(name)).unwrap();
    }
}
