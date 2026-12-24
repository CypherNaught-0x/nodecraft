//! The results in App mode (#1250): every kind is shown, played or read in the form, by pointer and by
//! keyboard, and nothing of it goes on once the form is closed or something else is shown.
use super::app_mode_tests::{PLACED, V1, WINDOWS, one, opened, priced, swap};
use super::card_states::failure;
use super::*;
use crate::card::states::{Act, Cost, Going, Kind, Mark, Message, Status};
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::import::{Incoming, import_files};
use nodecraft_graph::Generation;
use nodecraft_types::{GenerationId, TechniqueId};

type App = Harness<'static, NodeCraftApp>;

/// What each output of [`every_kind`] is of, in their order.
const KINDS: [(&str, &str); 6] = [("picture", "Picture"), ("clip", "Video"), ("tune", "Sound"), ("shape", "3D model"), ("paper", "PDF"), ("words", "Text")];

const CUBE: &[u8] =
    b"v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 0 0 1\nv 1 0 1\nv 1 1 1\nv 0 1 1\nf 1 2 3 4\nf 5 6 7 8\nf 1 2 6 5\nf 3 4 8 7\nf 2 3 7 6\nf 1 4 8 5\n";

fn picture(w: u32, h: u32) -> Vec<u8> {
    let pixels: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| [(x * 255 / w) as u8, (y * 255 / h) as u8, 170, 255])).collect();
    nodecraft_media::encode_png(w, h, &pixels, &Default::default()).unwrap()
}

fn wav() -> Vec<u8> {
    let mut bytes = b"RIFF\x24\x00\x00\x00WAVEfmt ".to_vec();
    bytes.resize(64, 0);
    bytes
}

fn webm() -> Vec<u8> {
    let mut bytes = vec![0x1a, 0x45, 0xdf, 0xa3, 0x9f, 0x42, 0x82, 0x84];
    bytes.extend(b"webm");
    bytes.resize(64, 0);
    bytes
}

fn pdf() -> Vec<u8> {
    nodecraft_media::pdf_fixture::pdf(&["BT /F1 12 Tf 20 150 Td (Cover) Tj ET", "BT /F1 12 Tf 20 150 Td (The end) Tj ET"])
}

/// A technique that gives one of everything out again: with `sound` and `video` for its files.
fn every_kind(mut h: App, sound: &[u8], video: &[u8]) -> App {
    let app = h.state_mut();
    let canvas = app.canvas;
    let (photo, paper) = (picture(320, 200), pdf());
    let files = [("picture.png", photo.as_slice()), ("clip.webm", video), ("tune.wav", sound), ("shape.obj", CUBE), ("paper.pdf", paper.as_slice())];
    let ids: Vec<NodeId> = (0..KINDS.len()).map(|n| NodeId::from_bytes([0x91 + n as u8; 16])).collect();
    for ((name, bytes), id) in files.into_iter().zip(&ids) {
        let at = nodecraft_graph::Position { x: 0.0, y: 400.0 };
        import_files(&mut app.session, canvas, at, 300.0, &[Incoming { name, bytes }], &[*id]).unwrap();
    }
    let long = "The hills lie still at noon, and nobody is on the road. ".repeat(60);
    let values = [("text".to_owned(), Value::Text(long))].into();
    let words = app.session.kinds().get("source.text").unwrap().instantiate_instance(ids[5], Default::default(), &values).unwrap();
    app.session.dispatch("canvas.paste", &json!({"canvas": canvas, "nodes": [words]})).unwrap();
    let outputs: Vec<_> = ids.iter().zip(KINDS).map(|(id, (name, _))| json!({"node": id, "name": name})).collect();
    let publish = json!({"canvas": canvas, "published": V1, "seed": NodeId::from_bytes([40; 16]), "technique": TechniqueId::from_bytes([0x7e; 16]),
        "name": "Everything", "inputs": [], "outputs": outputs, "params": []});
    app.session.dispatch("technique.publish", &publish).unwrap();
    app.session.dispatch("technique.place", &json!({"canvas": canvas, "version": V1, "id": PLACED, "pos": {"x": 260.0, "y": -110.0}})).unwrap();
    crate::app::tests::cards_done(&mut h);
    h.run_steps(4);
    h
}

fn node(h: &App) -> &nodecraft_graph::Node {
    &h.state().session.document().canvases()[&h.state().canvas].nodes()[&PLACED]
}

fn window(size: Vec2) -> App {
    Harness::builder().with_step_dt(1.0 / 60.0).with_max_steps(120).with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), priced())
}

fn show(h: &mut App) {
    h.state_mut().open_app_mode(PLACED);
    settle(h);
}

/// Frames until the cards that work by themselves have, and all pictures are there.
fn settle(h: &mut App) {
    crate::app::tests::cards_done(h);
    crate::app::tests::pictures(h);
    h.run_steps(6);
}

/// Everything of every kind, in the form.
fn everything(size: Vec2) -> App {
    let mut h = every_kind(window(size), &wav(), &webm());
    assert_eq!(node(&h).history.len(), 1, "the technique ran by itself");
    show(&mut h);
    h
}

#[track_caller]
fn press(h: &mut App, name: &str) {
    let found = h.query_all_by(|node| node.role() == Role::Button && node.label().as_deref() == Some(name)).last();
    found.unwrap_or_else(|| panic!("no button {name}: {:?}", names(h))).scroll_to_me();
    h.run_steps(20);
    let at = one(h, name).center();
    h.hover_at(at);
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        h.step();
    }
    settle(h);
}

fn names(h: &App) -> Vec<String> {
    h.query_all_by(|_| true).filter_map(|node| node.accesskit_node().label().or(node.accesskit_node().value())).collect()
}

fn says(h: &App, words: &str) -> bool {
    names(h).iter().any(|said| said.contains(words))
}

fn value(result: u8, outputs: Vec<Value>) -> Generation {
    Generation::new(GenerationId::from_bytes([result; 16]), outputs)
}

fn record(h: &mut App, made: Generation) {
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("run.record", &json!({"canvas": canvas, "results": [{"node": PLACED, "generation": made}]})).unwrap();
    // A technique that works by itself goes back to its own result, or makes it again.
    crate::app::tests::cards_done(h);
    settle(h);
}

fn image(h: &mut App, bytes: &[u8]) -> Value {
    Value::Media(nodecraft_engine::import::import_media(&mut h.state_mut().session, &Incoming { name: "made.png", bytes }).unwrap())
}

/// The two outputs of the technique in [`super::app_mode_tests`], once more.
fn again(h: &mut App, n: u8) {
    let photo = image(h, &picture(32 + u32::from(n), 20));
    record(h, value(n, vec![Value::Text(format!("Version {n}")), photo]));
}

#[test]
fn every_kind_of_result_is_shown_or_played_or_says_the_way_on() {
    let mut h = everything(Vec2::new(1000.0, 700.0));
    assert!(says(&h, "1 of 6 · Picture"), "{:?}", names(&h));
    let ways = ["Image 320×200", crate::video::UNCONFIGURED, crate::audio::UNCONFIGURED, "3D model, 12 triangles", "Read", "The hills lie still"];
    for (n, ((_, kind), way)) in KINDS.into_iter().zip(ways).enumerate() {
        assert!(says(&h, way), "{kind}: {:?}", names(&h));
        assert!(names(&h).iter().any(|said| said == kind || said.starts_with(&format!("{kind} · "))), "{kind}: {:?}", names(&h));
        let media = matches!(kind, "Video" | "Sound");
        assert_eq!(h.query_by_label("Set up media tools…").is_some(), media, "{kind}");
        assert_eq!(h.query_all_by_label("Export…").count(), usize::from(kind != "Text"), "{kind}: what has a file can be saved");
        assert_eq!(h.query_all_by_label("Copy").count(), usize::from(matches!(kind, "Text" | "Picture")), "{kind}");
        assert!(!says(&h, "/webm") && !says(&h, "audio/") && !says(&h, "model/"), "no file type is read out: {:?}", names(&h));
        assert_eq!(crate::a11y_check::unnamed_controls(&h), Vec::<String>::new(), "{kind}");
        if n + 1 < KINDS.len() {
            press(&mut h, "Next in this result");
        }
    }
    let last = h.query_all_by_role_and_label(Role::Button, "Next in this result").last().unwrap();
    assert!(last.accesskit_node().is_disabled());
    press(&mut h, "2 of 6, video, Clip");
    assert!(says(&h, "2 of 6 · Clip"));
}

#[test]
fn a_picture_opens_in_the_viewer_over_the_form_and_escape_goes_back_one_at_a_time() {
    let mut h = everything(Vec2::new(1000.0, 700.0));
    let revision = h.state().session.revision();
    // By pointer, on the picture itself.
    let at = one(&h, "Image 320×200").center();
    for pressed in [true, false] {
        h.hover_at(at);
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        h.step();
    }
    settle(&mut h);
    assert!(h.state().viewer.is_some() && h.query_by_label("Zoom in").is_some(), "{:?}", names(&h));
    let zoom = one(&h, "Zoom in").center();
    let layer = h.ctx.layer_id_at(zoom).unwrap();
    assert_eq!((layer.order, layer.id), (egui::Order::Foreground, egui::Id::new(viewer::PANEL)), "it lies over the form, and takes the pointer");
    press(&mut h, "Zoom in");
    assert!(h.state().viewing.view.zoom.is_some(), "it can be used");
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(h.state().viewer.is_none() && h.state().app_mode.is_some(), "Escape closes the viewer first");
    // By keyboard, and it gets the keyboard back.
    h.query_all_by_label("View larger").last().unwrap().focus();
    h.run_steps(4);
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert!(h.state().viewer.is_some());
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(h.state().viewer.is_none() && h.query_all_by_label("View larger").last().unwrap().accesskit_node().is_focused());
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(h.state().app_mode.is_none(), "then the form");
    assert_eq!(h.state().session.revision(), revision, "looking changes nothing");
}

#[test]
fn a_pdf_is_read_and_details_and_settings_open_over_the_form() {
    let mut h = everything(Vec2::new(1000.0, 700.0));
    press(&mut h, "5 of 6, PDF, Paper");
    press(&mut h, "Read");
    assert!(says(&h, "page 1 of 2"), "{:?}", names(&h));
    assert!(h.query_by_label_contains("New Text card").is_none(), "a result is only read");
    h.key_press(egui::Key::PageDown);
    settle(&mut h);
    assert!(says(&h, "page 2 of 2"), "{:?}", names(&h));
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(h.state().reader.is_none() && h.state().app_mode.is_some());
    press(&mut h, "Details");
    assert!(
        h.state().details.open && h.ctx.layer_id_at(one(&h, "Result details").center()).is_some_and(|layer| layer.id == egui::Id::new(result_details::PANEL))
    );
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(!h.state().details.open && h.state().app_mode.is_some());
    press(&mut h, "2 of 6, video, Clip");
    press(&mut h, "Set up media tools…");
    assert!(h.state().settings.open);
    // Closing the form takes what is over it along.
    h.state_mut().app_mode = None;
    settle(&mut h);
    assert!(!h.state().settings.open && !h.state().on_form.open);
    assert_eq!(crate::floating::drawn_in(&h.ctx, egui::Id::new(settings_panel::PANEL_ID)).order, egui::Order::Middle);
}

#[test]
fn what_was_open_before_the_form_stays_open_after_it() {
    let mut h = everything(Vec2::new(1440.0, 900.0));
    h.state_mut().app_mode = None;
    h.state_mut().details.open = true;
    settle(&mut h);
    show(&mut h);
    press(&mut h, "Details");
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(h.state().app_mode.is_some() && h.state().details.open, "it is under the form again");
}

/// A worker asks for frames at every moment; see `tool_escape_tests`.
#[test]
fn a_worker_can_ask_for_a_frame_while_something_is_over_the_form() {
    for (piece, open) in [("1 of 6, picture, Picture", "View larger"), ("5 of 6, PDF, Paper", "Read"), ("6 of 6, text, Words", "Details")] {
        let mut h = everything(Vec2::new(1000.0, 700.0));
        press(&mut h, piece);
        press(&mut h, open);
        super::tool_escape_tests::while_workers_ask(&mut h, 12);
        assert!(h.state().app_mode.is_some());
    }
}

#[test]
fn a_long_text_scrolls_by_keyboard_and_words_of_it_are_copied() {
    let mut h = everything(Vec2::new(1000.0, 700.0));
    press(&mut h, "6 of 6, text, Words");
    let text = |h: &App| {
        let all = h.query_all_by(|node| node.value().or(node.label()).is_some_and(|said| said.starts_with("The hills lie still")));
        all.map(|node| node.rect()).max_by(|a, b| a.height().total_cmp(&b.height())).unwrap()
    };
    let before = text(&h);
    assert!(before.height() > 300.0, "it is longer than its place: {before:?} {:?}", names(&h));
    h.get_by_label("Long text, scrolls with the arrow keys").focus();
    h.run_steps(4);
    h.key_press(egui::Key::PageDown);
    h.run_steps(4);
    assert!(text(&h).top() < before.top() - 50.0, "{before:?} {:?}", text(&h));
    h.key_press(egui::Key::Home);
    h.run_steps(4);
    assert_eq!(text(&h).top(), before.top());
    // Several words can be marked and copied by themselves.
    let from = before.left_top() + Vec2::new(2.0, 8.0);
    h.hover_at(from);
    h.event(egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
    h.step();
    h.hover_at(from + Vec2::new(120.0, 0.0));
    h.step();
    h.event(egui::Event::PointerButton {
        pos: from + Vec2::new(120.0, 0.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    h.step();
    h.event(egui::Event::Copy);
    h.step();
    let copied = copied(&h).expect("the words are copied");
    assert!("The hills lie still at noon".starts_with(&copied) && copied.len() > 5, "{copied:?}");
}

/// What was last put on the clipboard as text.
fn copied(h: &App) -> Option<String> {
    let commands = &h.output().platform_output.commands;
    commands.iter().find_map(|command| if let egui::OutputCommand::CopyText(text) = command { Some(text.clone()) } else { None })
}

/// Presses Copy, and says what was copied in the frames after.
fn copy(h: &mut App) -> String {
    h.query_all_by_role_and_label(Role::Button, "Copy").last().unwrap().scroll_to_me();
    settle(h);
    let at = one(h, "Copy").center();
    h.hover_at(at);
    h.step();
    let mut words = None;
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
        h.step();
        words = words.or(copied(h));
    }
    for _ in 0..4 {
        h.step();
        words = words.or(copied(h));
    }
    words.expect("something was copied")
}

/// Copy takes all of a text, of which only the beginning is shown, and only the item looked at.
#[test]
fn copy_takes_all_of_the_text_looked_at_and_nothing_else() {
    let mut h = opened();
    let photo = image(&mut h, &picture(32, 20));
    let long: String = (0..40_000).map(|n| format!("{n} ")).collect();
    record(&mut h, value(1, vec![Value::Text(long.clone()), photo.clone()]));
    press(&mut h, "1 of 2, text, Swapped");
    assert!(says(&h, "only its beginning is shown"));
    assert!(copy(&mut h) == long, "all of it, as it is");

    let words = |words: &str| Value::Text(words.into());
    let mut batch = value(2, vec![Value::List(vec![words("Fox"), words("Owl"), words("Hare")]), Value::List(vec![photo.clone(), photo.clone(), photo])]);
    let key = |n: u8| nodecraft_graph::ItemKey { batch: NodeId::from_bytes([0xb1; 16]), item: nodecraft_types::ItemId::from_bytes([n; 16]) };
    batch.items = (1..4).map(|n| vec![key(n)]).collect();
    record(&mut h, batch);
    for (n, item) in [(1, "Fox"), (2, "Owl"), (3, "Hare")] {
        assert!(says(&h, &format!("{n} of 6 · ")), "{:?}", names(&h));
        assert_eq!(copy(&mut h), item);
        press(&mut h, "Next in this result");
    }
}

/// A run nobody agreed to is not waited for: a result that comes later by itself leaves the form where it is.
#[test]
fn only_an_accepted_run_brings_its_result_into_sight() {
    let mut h = swap(window(Vec2::new(1000.0, 400.0)));
    show(&mut h);
    let brief = |h: &App| one(h, "Brief").top();
    let before = brief(&h);
    press(&mut h, "Run");
    assert!(h.state().run_confirm.is_some());
    press(&mut h, "Cancel");
    assert!(h.state().run_confirm.is_none());
    again(&mut h, 2);
    assert_eq!(brief(&h), before, "the form stays where it was");
    press(&mut h, "Run");
    press(&mut h, "Refresh now");
    assert!(h.state().run_confirm.is_none());
    again(&mut h, 3);
    assert!(h.query_all_by_label("Result").last().is_some_and(|head| head.rect().top() < 120.0), "it goes to the result");
}

#[test]
fn a_text_of_megabytes_and_a_text_read_from_the_right_are_laid_out_within_bounds() {
    let mut h = opened();
    let photo = image(&mut h, &picture(32, 20));
    record(&mut h, value(1, vec![Value::Text("אבגד הוז ".repeat(20_000)), photo.clone()]));
    press(&mut h, "1 of 2, text, Swapped");
    assert!(says(&h, "only its beginning is shown"), "{:?}", names(&h));
    let shown = names(&h).into_iter().filter(|said| said.starts_with("אבגד")).map(|said| said.len()).max().unwrap();
    assert!(shown <= 64 * 1024, "{shown}");
    record(&mut h, value(2, vec![Value::Text("שלום".into()), photo.clone()]));
    let words = h.query_all_by(|node| node.value().or(node.label()).as_deref() == Some("שלום")).last().unwrap().rect();
    assert!(words.center().x > 500.0, "it stands at the right: {words:?}");
    record(&mut h, value(3, vec![Value::Text(String::new()), photo]));
    assert!(says(&h, "The text is empty."));
}

/// Turned by the arrow keys, which egui moves the focus with elsewhere.
#[test]
fn a_model_turns_by_keyboard() {
    let mut h = everything(Vec2::new(1000.0, 700.0));
    press(&mut h, "4 of 6, 3D model, Shape");
    let orbit = |h: &App| h.state().app_mode.as_ref().unwrap().stage_orbit();
    let before = orbit(&h);
    h.get_by_label("3D model, 12 triangles, shaded view").focus();
    h.run_steps(3);
    h.key_press(egui::Key::ArrowLeft);
    h.run_steps(3);
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(3);
    let after = orbit(&h);
    assert!(after.yaw != before.yaw && after.pitch != before.pitch, "{before:?} {after:?}");
    assert!(h.query_by_label("Photo").is_none(), "nothing is added to the canvas from here");
    press(&mut h, "Next in this result");
    press(&mut h, "Previous in this result");
    assert_eq!(orbit(&h), before, "another one starts as it always does");
}

#[test]
fn older_results_are_looked_at_and_only_one_button_changes_which_is_in_use() {
    let mut h = opened();
    let first = node(&h).active.unwrap();
    again(&mut h, 2);
    let revision = h.state().session.revision();
    assert!(says(&h, "Result 2 of 2, in use") && says(&h, "1 of 2 · Swapped"), "{:?}", names(&h));
    assert!(says(&h, "Version 2"));
    press(&mut h, "Result 1 of 2, picture, 2 in all");
    assert!(says(&h, "a dog"), "{:?}", names(&h));
    assert_eq!((h.state().session.revision(), node(&h).active), (revision, Some(GenerationId::from_bytes([2; 16]))), "looking changes nothing");
    press(&mut h, "Use this result");
    assert_eq!(node(&h).active, Some(first));
    assert!(h.query_by_label("Use this result").is_none() && says(&h, "Result 1 of 2, in use"));
    h.get_by_label("Undo").click();
    settle(&mut h);
    assert_eq!(node(&h).active, Some(GenerationId::from_bytes([2; 16])), "and it is one step");
    // A new result is what is looked at next, on the same output.
    press(&mut h, "2 of 2, picture, Flipped");
    again(&mut h, 3);
    assert!(says(&h, "Result 3 of 3, in use") && says(&h, "Image 35×20"), "{:?}", names(&h));
}

/// Continuing makes cards on the canvas, which the form lies over: results are ticked there (#1248).
#[test]
fn the_viewer_over_the_form_chooses_nothing_and_the_canvas_keeps_its_ticks() {
    let mut h = opened();
    again(&mut h, 2);
    let ticked = GenerationId::from_bytes([2; 16]);
    h.state_mut().tick_result(PLACED, ticked);
    press(&mut h, "2 of 2, picture, Flipped");
    press(&mut h, "View larger");
    let choices = |h: &App| {
        let is = |said: &String| ["Choose this one", "Choose A", "Choose B", "Continue with"].iter().any(|words| said.starts_with(words));
        names(h).into_iter().filter(is).collect::<Vec<_>>()
    };
    assert!(h.state().viewer.is_some());
    assert_eq!(choices(&h), Vec::<String>::new());
    let picks = |h: &App| h.state().chosen.shown().picks.clone();
    let before = picks(&h);
    assert_eq!(before.len(), 1);
    // Nor by its key, for the one shown and for one compared with it.
    h.key_press(egui::Key::T);
    settle(&mut h);
    h.key_press(egui::Key::C);
    settle(&mut h);
    assert!(names(&h).iter().any(|said| said.starts_with("A: ")), "two are compared");
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::T);
    settle(&mut h);
    assert_eq!((picks(&h), choices(&h)), (before.clone(), Vec::new()));
    // The same viewer on the canvas has the boxes, with what was ticked there.
    while h.state().app_mode.is_some() {
        h.key_press(egui::Key::Escape);
        settle(&mut h);
    }
    h.state_mut().view_picture(PLACED, None, None);
    settle(&mut h);
    let shown = choices(&h);
    assert!(shown.iter().any(|said| said.starts_with("Choose this one")) && shown.iter().any(|said| said == "Continue with 1"), "{shown:?}");
    assert_eq!(picks(&h), before);
}

#[test]
fn a_piece_goes_to_the_canvas_by_itself() {
    let mut h = opened();
    let before = h.state().session.document().canvases()[&h.state().canvas].nodes().len();
    press(&mut h, "2 of 2, picture, Flipped");
    press(&mut h, "Send to canvas");
    let nodes = h.state().session.document().canvases()[&h.state().canvas].nodes();
    assert_eq!(nodes.len(), before + 1, "{:?}", h.state().notice);
    assert!(h.state().app_mode.is_some());
}

/// Someone who may only look sees everything, and is told why nothing can be changed.
#[test]
fn who_may_only_look_plays_and_reads_everything_and_changes_nothing() {
    for role in [nodecraft_sync::Role::View, nodecraft_sync::Role::Comment] {
        let mut h = opened();
        again(&mut h, 2);
        h.state_mut().session.set_access(nodecraft_engine::access::Access::new(role, Some("Ana".into())).unwrap());
        settle(&mut h);
        press(&mut h, "Result 1 of 2, picture, 2 in all");
        assert!(says(&h, "a dog"));
        for name in ["Use this result", "Send to canvas"] {
            assert!(h.query_all_by_role_and_label(Role::Button, name).last().unwrap().accesskit_node().is_disabled(), "{role:?}: {name}");
        }
        press(&mut h, "2 of 2, picture, Flipped");
        press(&mut h, "View larger");
        assert!(h.state().viewer.is_some());
    }
}

fn mark(kind: Kind, word: &'static str) -> Mark {
    Mark { kind, word: word.into(), said: word.into(), about: "".into(), act: None }
}

fn pose(h: &mut App, status: Status) {
    h.state_mut().card_states.posed = [(PLACED, status)].into();
    settle(h);
}

fn going(share: Option<f32>) -> Status {
    Status {
        marks: vec![mark(Kind::Running(share), "Running 42 %")],
        note: Some("About 0:40 left".into()),
        going: Some(Going { share, stoppable: true, cost: Cost::Said("0.04 USD est.".into()) }),
        ..Status::default()
    }
}

fn failed() -> Status {
    let message =
        failure("rate limited: the provider asked to wait", nodecraft_engine::run_host::VariationsLeft::All, false, Some("Not charged."), Some(Act::Details));
    Status { marks: vec![mark(Kind::Failed, "Failed")], message: Some(message), tells: Some(super::notices::Work::Run), ..Status::default() }
}

/// The form tells how its card failed, so no notice does too. What went wrong elsewhere is still told.
#[test]
fn a_failure_the_form_shows_is_not_told_twice() {
    const HERE: &str = "\u{201c}Restyle\u{201d} failed: rate limited";
    const ELSEWHERE: &str = "\u{201c}Backdrop\u{201d} failed: rate limited";
    let mut h = opened();
    pose(&mut h, failed());
    let app = h.state_mut();
    let canvas = app.canvas;
    let show = |node| super::notices::NoticeAction { label: "Show card", target: super::notices::Target::Card(canvas, node) };
    for (text, node) in [(ELSEWHERE, NodeId::from_bytes([9; 16])), (HERE, PLACED)] {
        app.notice = app.notices.failure(super::notices::NoticeKind::Error, text, [((canvas, node), super::notices::Work::Run)], Some(show(node)));
    }
    settle(&mut h);
    let title = failed().message.unwrap().title;
    assert!(says(&h, title.as_str()), "{:?}", names(&h));
    assert!(h.query_by_label(HERE).is_none() && h.query_by_label(ELSEWHERE).is_some(), "{:?}", names(&h));
    // What the form says is announced instead.
    let live = h.query_all_by_label(&format!("{title}.")).any(|node| node.accesskit_node().live() == egui::accesskit::Live::Assertive);
    assert!(live, "{:?}", names(&h));
}

/// A step that fails as an input or setting is edited has no message in the form: the notice tells it.
#[test]
fn a_failure_the_form_does_not_show_is_told_by_its_notice() {
    fails_as_it_is_edited(false);
}

/// Nor when the form has something else to say, which a video that can't be played is.
#[test]
fn what_the_form_says_of_a_video_is_not_that_failure() {
    fails_as_it_is_edited(true);
}

fn fails_as_it_is_edited(foreign: bool) {
    let mut h = every_kind(window(WINDOWS[0].0), &wav(), &webm());
    let app = h.state_mut();
    let canvas = app.canvas;
    let (words, split, version) = (NodeId::from_bytes([0xa1; 16]), NodeId::from_bytes([0xa2; 16]), CanvasId::from_bytes([0x72; 16]));
    for (id, kind, name, value) in [(words, "source.text", "text", "a, b"), (split, "text.split", "separator", ",")] {
        let node = app.session.kinds().get(kind).unwrap().instantiate_instance(id, Default::default(), &[(name.to_owned(), Value::Text(value.into()))].into());
        app.session.dispatch("canvas.paste", &json!({"canvas": canvas, "nodes": [node.unwrap()]})).unwrap();
    }
    let edge = json!({"id": EdgeId::from_bytes([0xa3; 16]), "from": {"node": words, "port": "out"}, "to": {"node": split, "port": "text"}, "order": 0});
    app.session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": edge})).unwrap();
    let publish = json!({"canvas": canvas, "published": version, "seed": NodeId::from_bytes([41; 16]), "technique": TechniqueId::from_bytes([0x7f; 16]),
        "name": "Pieces", "inputs": [], "outputs": [{"node": NodeId::from_bytes([0x92; 16]), "name": "Clip"}, {"node": split, "name": "Parts"}], "params": [{"node": split, "param": "separator", "name": "Between"}]});
    app.session.dispatch("technique.publish", &publish).unwrap();
    let placed = NodeId::from_bytes([0xa4; 16]);
    app.session.dispatch("technique.place", &json!({"canvas": canvas, "version": version, "id": placed, "pos": {"x": 260.0, "y": 900.0}})).unwrap();
    settle(&mut h);
    h.state_mut().open_app_mode(placed);
    settle(&mut h);
    let failed = |h: &App| h.state().live.failure(canvas, placed).map(str::to_owned);
    assert_eq!(failed(&h), None);
    if foreign {
        let hash = crate::video::video_of(&h.state().session.document().canvases()[&canvas].nodes()[&placed]).unwrap().hash;
        h.state_mut().videos.test_foreign(hash, "10-bit HEVC in HDR (HLG)");
        settle(&mut h);
    }
    assert_eq!(says(&h, "This video needs converting"), foreign, "{:?}", names(&h));
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": canvas, "id": placed, "name": "between", "value": Value::Text(String::new())})).unwrap();
    crate::app::tests::cards_done(&mut h);
    let why = failed(&h).expect("it can't split at nothing");
    h.run_steps(6);
    assert!(h.state().app_mode.is_some());
    assert!(h.query_by_label(&crate::palette::sentence(&why)).is_some(), "{why}: {:?}", names(&h));
}

/// While the form is about a result that waits to be kept, it says nothing of the run after it.
#[test]
fn a_held_result_in_the_form_leaves_a_later_failure_to_its_notice() {
    const LATER: &str = "\u{201c}Restyle\u{201d} failed: rate limited";
    let mut h = opened();
    let waits = Message { title: "A paid result isn't on its card".into(), about: "The disk was full.".into(), main: None, more: None };
    pose(&mut h, Status { marks: vec![mark(Kind::Held, "Needs you"), mark(Kind::Failed, "Failed")], message: Some(waits), ..Status::default() });
    let app = h.state_mut();
    let failed = [((app.canvas, PLACED), super::notices::Work::Run)];
    app.notice = app.notices.failure(super::notices::NoticeKind::Error, LATER, failed, None);
    settle(&mut h);
    assert!(h.query_by_label(LATER).is_some(), "{:?}", names(&h));
}

#[test]
fn a_run_says_what_it_does_and_how_it_ended_where_its_result_will_be() {
    let mut h = opened();
    pose(&mut h, going(Some(0.42)));
    for words in ["Running 42 %", "About 0:40 left · 0.04 USD est.", "The result below is from before this run.", "a dog"] {
        assert!(says(&h, words), "{words}: {:?}", names(&h));
    }
    assert!(h.query_all_by_label("Stop this card").last().is_some());
    pose(&mut h, failed());
    let title = failed().message.unwrap().title;
    for words in [title.as_str(), "Not charged.", "The result below is from an earlier run."] {
        assert!(says(&h, words), "{words}: {:?}", names(&h));
    }
    assert!(h.query_all_by_role_and_label(Role::Button, "Try again").last().is_some());
    // Trying again asks as Run does: the price first.
    press(&mut h, "Try again");
    let held = Message {
        title: "A paid result isn't on its card".into(),
        about: "The card changed while it ran. Keeping it sends and charges nothing.".into(),
        main: Some(("Keep result", "", Act::Keep(1), Some("Wait for its pending request to finish"))),
        more: Some(Act::Queue),
    };
    pose(&mut h, Status { marks: vec![mark(Kind::Held, "Needs you")], message: Some(held), ..Status::default() });
    assert!(h.query_all_by_role_and_label(Role::Button, "Keep result").last().unwrap().accesskit_node().is_disabled());
    // It isn't about the last run, whoever made the result below.
    assert!(says(&h, "The result below is another one."), "{:?}", names(&h));
    assert!(!says(&h, "What it did finish is below.") && !says(&h, "The result below is from an earlier run."));
    press(&mut h, "Show in the queue");
    assert!(h.state().queue_open && h.state().app_mode.is_none(), "the queue is on the canvas");
}

/// The card that makes a photo smaller, or converts a video, is added to the canvas.
#[test]
fn putting_the_input_right_goes_to_the_canvas() {
    for act in [Act::Reduce, Act::Convert] {
        let mut h = opened();
        let message = Message { title: "Too large".into(), about: String::new(), main: Some(("Put it right", "", act, None)), more: None };
        pose(&mut h, Status { marks: vec![mark(Kind::Failed, "Failed")], message: Some(message), ..Status::default() });
        press(&mut h, "Put it right");
        assert!(h.state().app_mode.is_none(), "{act:?}");
    }
}

/// What was stopped, waits for a price or is out of date is said where the result is, with what to do.
#[test]
fn a_stopped_a_waiting_and_an_outdated_result_say_the_way_on() {
    let mut h = opened();
    let stopped = Message { title: "Stopped".into(), about: "Nothing was charged.".into(), main: Some(("Run again", "", Act::Again, None)), more: None };
    let limit = Message {
        title: "The run reached its limit".into(),
        about: "2 of 4 pictures are done.".into(),
        main: Some(("Continue", "", Act::Again, None)),
        more: Some(Act::Details),
    };
    for (kind, message) in [(Kind::Stopped, stopped), (Kind::Failed, limit)] {
        let wanted = [format!("{}.", message.title), message.about.to_string(), message.main.as_ref().unwrap().0.to_owned()];
        pose(&mut h, Status { marks: vec![mark(kind, "Ended")], message: Some(message), ..Status::default() });
        for words in &wanted {
            assert!(says(&h, words), "{words}: {:?}", names(&h));
        }
        assert!(says(&h, "a dog"), "the result from before is still there");
    }
    pose(&mut h, Status { marks: vec![mark(Kind::Stale, "Out of date")], note: Some("Photo changed".into()), ..Status::default() });
    assert!(says(&h, "Out of date. Photo changed. Run it again for a result that fits the form."), "{:?}", names(&h));
}

/// Each item of a batch is gone through, and the ones that failed are said.
#[test]
fn a_batch_is_gone_through_item_by_item_and_says_what_is_missing() {
    let mut h = opened();
    let (first, second) = (image(&mut h, &picture(30, 20)), image(&mut h, &picture(20, 30)));
    let none = Value::List(Vec::new());
    let words = Value::List(vec![Value::Text("Fox".into()), Value::Text("Owl".into()), none.clone()]);
    let mut batch = value(9, vec![words, Value::List(vec![first, second, none])]);
    let key = |n: u8| nodecraft_graph::ItemKey { batch: NodeId::from_bytes([0xb1; 16]), item: nodecraft_types::ItemId::from_bytes([n; 16]) };
    batch.items = (1..4).map(|n| vec![key(n)]).collect();
    batch.incomplete = Some(nodecraft_graph::Incomplete { missing: vec![nodecraft_graph::MissingItem::new(2, nodecraft_graph::Missing::Failed)] });
    record(&mut h, batch);
    // It is local, and has a whole result for what it holds: its card went back to that one.
    press(&mut h, "Result 2 of 2, picture, 4 in all");
    assert!(says(&h, "Not all items have a result: 1 failed. Run again to make what is missing"), "{:?}", names(&h));
    for (n, item) in [(1, "Item 1"), (2, "Item 2"), (3, "Item 1"), (4, "Item 2")] {
        assert!(says(&h, &format!("{n} of 4 · ")) && says(&h, item), "{n}: {:?}", names(&h));
        if n == 2 {
            // Sent on, it is that item alone.
            let before = h.state().session.document().canvases()[&h.state().canvas].nodes().len();
            press(&mut h, "Send to canvas");
            let nodes = h.state().session.document().canvases()[&h.state().canvas].nodes();
            assert_eq!(nodes.len(), before + 1);
            let owl = |node: &nodecraft_graph::Node| node.history.iter().any(|made| made.outputs == [Value::Text("Owl".into())]);
            assert!(nodes.values().any(owl) || nodes.values().any(|node| format!("{:?}", node.params).contains("Owl")));
        }
        if n < 4 {
            press(&mut h, "Next in this result");
        }
    }
}

/// While a question about files is over the form, Escape and undo are not the form's.
#[test]
fn a_question_over_the_form_keeps_its_keys() {
    let mut h = everything(Vec2::new(1000.0, 700.0));
    h.state_mut().saves_as_a_browser();
    press(&mut h, "Export all…");
    let asked = |h: &App| h.query_all_by_label("Save workflow results").last().is_some();
    assert!(asked(&h), "{:?}", names(&h));
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().app_mode.is_some() && asked(&h), "{:?}", names(&h));
    press(&mut h, "Cancel");
    assert!(!asked(&h));
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(h.state().app_mode.is_none());
}

/// Every run ends what plays, not only the first one.
#[test]
fn a_second_run_ends_what_plays_too() {
    let mut h = opened();
    for _ in 0..2 {
        playing(&mut h, app_mode::PLAYER);
        settle(&mut h);
        assert_eq!(players(&h), 1);
        pose(&mut h, going(None));
        assert_eq!(players(&h), 0);
        h.state_mut().card_states.posed.clear();
        settle(&mut h);
    }
}

/// Stands in for the player of a sound, which needs FFmpeg: whoever plays has one.
fn playing(h: &mut App, id: NodeId) {
    let job = nodecraft_engine::run_jobs::JobKey { run: 1, job: nodecraft_exec::scheduler::JobId(0) };
    let take = nodecraft_engine::run_jobs::Take { job, attempt: 1 };
    h.state_mut().audios.test_preview_player(id, nodecraft_types::Blake3::from_bytes([7; 32]), take);
}

fn players(h: &App) -> usize {
    h.state().audios.test_counts().2
}

#[test]
fn what_plays_ends_when_something_else_is_shown_a_run_begins_or_the_form_goes() {
    type Leave = fn(&mut App);
    let ways: [(&str, Leave); 8] = [
        ("another piece", |h| press(h, "Next in this result")),
        ("another result", |h| press(h, "Result 1 of 2, picture, 2 in all")),
        ("a new result", |h| again(h, 3)),
        ("a run", |h| pose(h, going(None))),
        ("done", |h| press(h, "Done")),
        ("the card goes", |h| {
            let canvas = h.state().canvas;
            h.state_mut().session.dispatch("node.remove", &json!({"canvas": canvas, "id": PLACED})).unwrap();
            settle(h);
        }),
        ("another project", |h| {
            h.state_mut().close_editors();
            settle(h);
        }),
        ("another canvas", |h| {
            h.state_mut().canvas = CanvasId::from_bytes([0xcc; 16]);
            h.step();
        }),
    ];
    for (what, leave) in ways {
        let mut h = opened();
        again(&mut h, 2);
        playing(&mut h, app_mode::PLAYER);
        settle(&mut h);
        assert_eq!(players(&h), 1, "{what}: it plays on while nothing happens");
        leave(&mut h);
        assert_eq!(players(&h), 0, "{what}");
    }
}

#[test]
fn a_missing_file_says_so_with_a_way_on() {
    let mut h = opened();
    let gone = nodecraft_types::AssetRef { hash: nodecraft_types::Blake3::from_bytes([9; 32]), mime: "image/png".parse().unwrap(), meta: Default::default() };
    record(&mut h, value(4, vec![Value::Text("x".into()), Value::Media(gone)]));
    press(&mut h, "2 of 2, picture, Flipped");
    assert!(says(&h, "Its file is missing from the project. Run again"), "{:?}", names(&h));
    for name in ["View larger", "Export…", "Copy", "Send to canvas"] {
        assert!(h.query_all_by_role_and_label(Role::Button, name).last().unwrap().accesskit_node().is_disabled(), "{name}");
    }
    assert!(!h.query_all_by_role_and_label(Role::Button, "Run").last().unwrap().accesskit_node().is_disabled());
}

/// A file no part of NodeCraft shows is named as one, and can be saved.
#[test]
fn a_kind_nobody_planned_for_is_a_file_to_export() {
    let mut h = opened();
    let hash = h.state_mut().session.import_asset(b"no picture").unwrap();
    let odd = nodecraft_types::AssetRef { hash, mime: "image/x-odd".parse().unwrap(), meta: Default::default() };
    record(&mut h, value(5, vec![Value::Text("x".into()), Value::Media(odd)]));
    press(&mut h, "2 of 2, file, Flipped");
    assert!(says(&h, "Files of this kind can't be shown here") && !says(&h, "x-odd"), "{:?}", names(&h));
    assert!(!h.query_all_by_role_and_label(Role::Button, "Export…").last().unwrap().accesskit_node().is_disabled());
}

#[test]
fn an_idle_form_with_any_result_asks_for_no_frame() {
    let mut h = everything(Vec2::new(1000.0, 700.0));
    for (n, (_, kind)) in KINDS.into_iter().enumerate() {
        h.hover_at(Pos2::new(1.0, 1.0));
        super::appearance::tests::assert_still(&mut h, kind);
        if n + 1 < KINDS.len() {
            press(&mut h, "Next in this result");
        }
    }
}

/// Whatever is shown keeps within the window, and what can be done with it can be reached.
#[test]
fn every_kind_fits_every_window() {
    let mut h = everything(WINDOWS[0].0);
    for (size, scale) in WINDOWS {
        h.ctx.set_zoom_factor(scale);
        h.set_size(size);
        settle(&mut h);
        for (n, (_, kind)) in KINDS.into_iter().enumerate() {
            let at = format!("{size:?} at {scale}, {:?}: {kind}", h.ctx.content_rect());
            if n > 0 {
                press(&mut h, "Next in this result");
            }
            assert!(says(&h, &format!("{} of 6 · ", n + 1)), "{at}: {:?}", names(&h));
            let window = h.ctx.content_rect();
            let (run, done) = (one(&h, "Run"), one(&h, "Done"));
            assert!(window.contains_rect(run) && window.contains_rect(done), "{at}");
            for name in ["Send to canvas", "Details"] {
                h.query_all_by_label(name).last().unwrap().scroll_to_me();
                h.run_steps(20);
                let rect = one(&h, name);
                assert!(window.contains_rect(rect) && rect.bottom() <= run.top() && rect.top() >= done.bottom(), "{at}: {name} at {rect:?}");
            }
        }
        for _ in 1..KINDS.len() {
            press(&mut h, "Previous in this result");
        }
    }
}

/// What opens over the form is whole in every window, and Escape goes back to it.
#[test]
fn what_opens_over_the_form_fits_every_window() {
    let mut h = everything(WINDOWS[0].0);
    for (size, scale) in WINDOWS {
        h.ctx.set_zoom_factor(scale);
        h.set_size(size);
        settle(&mut h);
        let window = h.ctx.content_rect();
        for (piece, button, over) in [(0, "View larger", app_mode::Over::Viewer), (4, "Read", app_mode::Over::Reader), (4, "Details", app_mode::Over::Details)]
        {
            while h.query_all_by_label("Previous in this result").last().is_some_and(|node| !node.accesskit_node().is_disabled()) {
                press(&mut h, "Previous in this result");
            }
            for _ in 0..piece {
                press(&mut h, "Next in this result");
            }
            press(&mut h, button);
            assert!(h.state().over_form(over), "{size:?} at {scale}: {button}: {:?}", names(&h));
            let layer = h.ctx.memory(|m| m.top_modal_layer()).unwrap();
            let shown = egui::AreaState::load(&h.ctx, layer.id).unwrap().rect();
            assert!(window.expand(0.5).contains_rect(shown), "{size:?} at {scale}: {button} at {shown:?} in {window:?}");
            assert_ne!(layer.id, egui::Id::new("app_mode"), "{button}");
            h.key_press(egui::Key::Escape);
            settle(&mut h);
            assert!(!h.state().over_form(over) && h.state().app_mode.is_some(), "{size:?} at {scale}: {button}");
        }
    }
}

/// The Tab key goes through all of it, and what it is on is in sight.
#[test]
fn the_tab_key_keeps_what_it_is_on_in_sight() {
    let mut h = swap(window(Vec2::new(640.0, 400.0)));
    again(&mut h, 2);
    show(&mut h);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..60 {
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        let Some(on) = h.ctx.memory(|m| m.focused()).and_then(|id| h.ctx.read_response(id)) else { continue };
        assert!(h.ctx.content_rect().contains_rect(on.rect) && on.interact_rect.height() >= on.rect.height() - 1.0, "{:?} {:?}", on.rect, on.interact_rect);
        if let Some(name) = h.query_all_by(|node| node.is_focused()).filter_map(|node| node.accesskit_node().label()).next_back() {
            seen.insert(name);
        }
    }
    for name in ["Run", "Copy", "Send to canvas", "Result 1 of 2, picture, 2 in all", "Next in this result"] {
        assert!(seen.contains(name), "{name}: {seen:?}");
    }
}

/// Pictures of the results, with real players: `NODECRAFT_SHOTS=/abs/folder NODECRAFT_VIDEO_TEST_FFMPEG=/abs/ffmpeg
/// NODECRAFT_VIDEO_TEST_FFPROBE=/abs/ffprobe … nextest run --run-ignored only -E 'test(pictures_of_every_result)'`.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "pictures to look at; needs ffmpeg, NODECRAFT_SHOTS names the folder"]
fn pictures_of_every_result() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    let tools = Tools::from_env();
    let (sound, video) = (tools.sound(), tools.video());
    let save = |h: &mut App, name: &str| {
        settle(h);
        super::appearance::look_tests::save_both(h, &folder, name);
    };
    let wait = |h: &mut App| {
        for _ in 0..400 {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    for (at, size) in
        [("1440", Vec2::new(1440.0, 900.0)), ("1000", Vec2::new(1000.0, 700.0)), ("640", Vec2::new(640.0, 400.0)), ("320", Vec2::new(320.0, 200.0))]
    {
        let mut h = drawn(size);
        tools.install(&mut h);
        let mut h = every_kind(h, &sound, &video);
        h.state_mut().open_app_mode(PLACED);
        wait(&mut h);
        for (n, (name, _)) in KINDS.into_iter().enumerate() {
            if n > 0 {
                press(&mut h, "Next in this result");
                wait(&mut h);
            }
            h.state_mut().app_mode.as_mut().unwrap().reveal();
            h.hover_at(Pos2::new(1.0, 1.0));
            save(&mut h, &format!("{at}-{name}"));
        }
        let mut h = swap(super::appearance::look_tests::shell(priced(), size, crate::theme::ThemeKind::Dark));
        for n in 2..9u8 {
            let photo = image(&mut h, &picture(200 + u32::from(n) * 40, 200));
            record(&mut h, value(n, vec![Value::Text(format!("Version {n}")), photo]));
        }
        h.state_mut().open_app_mode(PLACED);
        settle(&mut h);
        press(&mut h, "Next in this result");
        press(&mut h, "Result 6 of 8, picture, 2 in all");
        h.hover_at(Pos2::new(1.0, 1.0));
        save(&mut h, &format!("{at}-several"));
        for (name, status) in [("running", going(Some(0.42))), ("failed", failed())] {
            pose(&mut h, status);
            h.state_mut().app_mode.as_mut().unwrap().reveal();
            save(&mut h, &format!("{at}-{name}"));
        }
        h.state_mut().card_states.posed.clear();
        settle(&mut h);
        press(&mut h, "View larger");
        assert!(h.state().over_form(app_mode::Over::Viewer), "{at}");
        save(&mut h, &format!("{at}-viewer"));
    }
}

/// A window that draws 3D models too.
#[cfg(not(target_arch = "wasm32"))]
fn drawn(size: Vec2) -> App {
    let render = egui_kittest::wgpu::create_render_state(egui_kittest::wgpu::default_wgpu_setup(), Default::default());
    let mut app = priced();
    app.install_mesh_renderer(&render);
    let mut h = Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(120)
        .with_size(size)
        .with_pixels_per_point(2.0)
        .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(render))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run_steps(8);
    h
}

/// FFmpeg, where a test is told of one.
#[cfg(not(target_arch = "wasm32"))]
struct Tools {
    ffmpeg: std::path::PathBuf,
    ffprobe: std::path::PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl Tools {
    fn from_env() -> Self {
        let tool = |name| std::path::PathBuf::from(std::env::var_os(name).unwrap());
        Self { ffmpeg: tool("NODECRAFT_VIDEO_TEST_FFMPEG"), ffprobe: tool("NODECRAFT_VIDEO_TEST_FFPROBE") }
    }

    fn install(&self, h: &mut App) {
        let mut settings = NodeCraftSettings::default();
        (settings.media.ffmpeg, settings.media.ffprobe) = (Some(self.ffmpeg.clone()), Some(self.ffprobe.clone()));
        let ctx = h.ctx.clone();
        h.state_mut().apply_settings(&ctx, &settings);
    }

    fn make(&self, name: &str, args: &[&str]) -> Vec<u8> {
        let path = std::env::temp_dir().join(format!("nodecraft-app1250-{}-{name}", std::process::id()));
        let made = std::process::Command::new(&self.ffmpeg).args(["-v", "error", "-nostdin", "-y"]).args(args).arg(&path).status().unwrap();
        assert!(made.success());
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        bytes
    }

    /// Four seconds of a quiet tone that comes and goes.
    fn sound(&self) -> Vec<u8> {
        self.make("tone.wav", &["-f", "lavfi", "-i", "aevalsrc=exprs='0.02*sin(2*PI*220*t)*(0.55+0.45*sin(5*t))':d=4:s=44100", "-c:a", "pcm_s16le"])
    }

    /// Four seconds of a test picture with that sound.
    fn video(&self) -> Vec<u8> {
        let sound = "aevalsrc=exprs='0.02*sin(2*PI*220*t)':d=4:s=48000";
        let (picture, rate) = ("testsrc2=size=640x360:rate=12:duration=4", "libvpx-vp9");
        self.make("clip.webm", &["-f", "lavfi", "-i", picture, "-f", "lavfi", "-i", sound, "-c:v", rate, "-b:v", "300k", "-c:a", "libopus", "-shortest"])
    }
}

/// `NODECRAFT_VIDEO_TEST_FFMPEG=/abs/ffmpeg NODECRAFT_VIDEO_TEST_FFPROBE=/abs/ffprobe`: plays quietly through the default
/// sound device, where there is one.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "needs installed ffmpeg and ffprobe"]
fn actual_results_play_in_the_form_one_at_a_time_and_end_with_it() {
    let tools = Tools::from_env();
    let mut h = window(Vec2::new(1000.0, 700.0));
    tools.install(&mut h);
    let mut h = every_kind(h, &tools.sound(), &tools.video());
    h.state_mut().open_app_mode(PLACED);
    settle(&mut h);
    let wait = |h: &mut App, name: &str| {
        for _ in 0..1000 {
            h.step();
            if h.query_all_by_label(name).last().is_some_and(|_| true) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no {name}: {:?}", names(h));
    };
    let step = |h: &mut App, name: &str| {
        let at = h.query_all_by_label(name).last().unwrap().rect().center();
        for pressed in [true, false] {
            h.hover_at(at);
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            h.step();
        }
    };
    step(&mut h, "2 of 6, video, Clip");
    wait(&mut h, "Play video");
    step(&mut h, "Play video");
    wait(&mut h, "Pause video");
    for _ in 0..200 {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(names(&h).iter().any(|said| said.ends_with("/ 0:04") && !said.starts_with("0:00")), "it goes on: {:?}", names(&h));
    step(&mut h, "3 of 6, sound, Tune");
    wait(&mut h, "Play sound");
    assert!(!h.state().audios.test_counts().3, "the video's sound ended with it");
    step(&mut h, "Play sound");
    let heard = h.state().audios.test_counts().3;
    step(&mut h, "Done");
    h.run_steps(3);
    assert!(!h.state().audios.test_counts().3, "closing the form ends it (it was heard: {heard})");
}
