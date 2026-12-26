//! The viewer, driven with real pointer and key events: looking close, going through a card's results,
//! and comparing two pictures. Nothing here runs a model.
use super::*;
use crate::app::appearance::look_tests::{Shell, save_both, shell};
use crate::app::tests::{card_grip, pictures};
use egui::accesskit::Role as Access;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_graph::{Canvas, CatalogEntry, Generation, ItemKey, JobInput, JobSettings};
use nodecraft_types::{Blake3, ItemId, MediaMeta, Unsigned};

const C: CanvasId = CanvasId::from_bytes([0xd1; 16]);
/// An image card with a picture, a video, three pictures of a batch, and the picture in use.
pub(in crate::app) const LAKE: NodeId = NodeId::from_bytes([0xd2; 16]);
/// A card with one picture, of another shape.
const TALL: NodeId = NodeId::from_bytes([0xd3; 16]);
/// A picture of its own, and no result.
const PHOTO: NodeId = NodeId::from_bytes([0xd4; 16]);
/// A card with a video only.
const FILM: NodeId = NodeId::from_bytes([0xd5; 16]);
const FIRST: GenerationId = GenerationId::from_bytes([0xe1; 16]);
const VIDEO: GenerationId = GenerationId::from_bytes([0xe2; 16]);
const SERIES: GenerationId = GenerationId::from_bytes([0xe3; 16]);
const LAST: GenerationId = GenerationId::from_bytes([0xe4; 16]);
const UPRIGHT: GenerationId = GenerationId::from_bytes([0xe6; 16]);
const PASSING: GenerationId = GenerationId::from_bytes([0xe7; 16]);
const MODEL: &str = "fal.qwen-image3-edit";

type Window = Harness<'static, NodeCraftApp>;

/// A lake between hills, with a boat that is somewhere else for each `n`. Worked out for every other
/// pixel unless it is `fine`.
pub(in crate::app) fn scene([w, h]: [u32; 2], n: u8, fine: bool) -> Vec<u8> {
    let step = if fine { 1 } else { 2 };
    let (wide, high) = (w as f32, h as f32);
    let hour = f32::from(n) * 0.12;
    let spark = |x: u32, y: u32| (x.wrapping_mul(7_919) ^ y.wrapping_mul(104_729)).wrapping_mul(2_654_435_761) >> 20;
    let color = |x: u32, y: u32| {
        let (fx, fy) = (x as f32 / wide, y as f32 / high);
        let hill =
            |base: f32, tall: f32, rate: f32| base - tall * ((fx * rate).sin() + 0.4 * (fx * rate * 2.7 + 1.0).sin() + 0.1 * (fx * rate * 9.0).sin()).abs();
        let sun = ((fx - 0.3 - hour * 0.6) * wide / high).hypot(fy - 0.34 + hour * 0.1);
        let ripple = ((fy * 260.0 + (fx * 14.0).sin() * 2.0).sin() * 9.0).max(0.0);
        let boat = 0.62 - hour * 0.45;
        let sail = fy > 0.52 && fy < 0.7 && (fx - boat).abs() < (fy - 0.52) * 0.28;
        let hull = (0.7..0.725).contains(&fy) && (fx - boat).abs() < 0.075 - (fy - 0.7);
        let mut color = if hull {
            [96.0, 44.0, 38.0]
        } else if sail {
            [244.0, 238.0 - 40.0 * (fx - boat).abs(), 222.0]
        } else if fy > 0.64 {
            [38.0 + 60.0 * (0.9 - fy) + ripple, 74.0 + 60.0 * (0.9 - fy) + ripple, 112.0 + ripple * 1.5]
        } else if fy > hill(0.62, 0.09, 9.0) {
            [30.0, 52.0, 56.0]
        } else if fy > hill(0.56, 0.17, 5.0) {
            [62.0, 78.0, 104.0]
        } else {
            let glow = (1.0 - sun * 1.4).max(0.0);
            [74.0 + 150.0 * glow + 60.0 * fy, 80.0 + 100.0 * glow + 40.0 * fy, 142.0 + 20.0 * glow]
        };
        if sun < 0.055 && fy < 0.45 {
            color = [255.0, 236.0, 190.0];
        }
        let grain = (spark(x, y) % 7) as f32 - 3.0;
        let [r, g, b] = color.map(|part: f32| (part + grain).clamp(0.0, 255.0) as u8);
        [r, g, b, 255]
    };
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in (0..h).step_by(step) {
        let row: Vec<u8> = (0..w).step_by(step).map(|x| color(x, y)).flat_map(|color| std::iter::repeat_n(color, step)).flatten().collect();
        (0..step).for_each(|_| pixels.extend_from_slice(&row));
    }
    nodecraft_media::encode_png(w, h, &pixels, &Default::default()).unwrap()
}

pub(in crate::app) fn asset(bytes: &[u8], mime: &str, [w, h]: [u32; 2]) -> AssetRef {
    let hash = Blake3::from_bytes(*blake3::hash(bytes).as_bytes());
    AssetRef { hash, mime: mime.parse().unwrap(), meta: MediaMeta { width: Some(w), height: Some(h), ..Default::default() } }
}

fn text(text: &str) -> Value {
    Value::Text(text.into())
}

fn settings(prompt: &str, seed: u64, turbo: bool) -> JobSettings {
    JobSettings {
        provider: "fal".into(),
        instance: None,
        model: "alibaba/qwen-image-3/edit".into(),
        catalog: Some(CatalogEntry { model: MODEL.into(), version: "0f".repeat(16) }),
        params: [
            ("image_preset".to_owned(), text("2k-square")),
            ("turbo".to_owned(), Value::Bool(turbo)),
            ("seed".to_owned(), Value::Unsigned(Unsigned(seed))),
        ]
        .into(),
        inputs: vec![JobInput { role: "prompt".into(), value: text(prompt) }],
        item: None,
        billable_units: None,
        execution_ms: None,
        cut_short: false,
        drawn: Some(Vec::new()),
    }
}

/// The project all of this is tried in, its landscape pictures `size` large.
fn project(size: [u32; 2], fine: bool) -> NodeCraftApp {
    project_of(size, fine, true)
}

/// The same, whose pictures have their size recorded or, as those a model made, not.
fn project_of(size: [u32; 2], fine: bool, recorded: bool) -> NodeCraftApp {
    let blank = Project::new(ProjectId::from_bytes([0xd9; 16]), "Lake study").unwrap();
    let scratch = Session::new(blank.clone()).unwrap();
    let make = |id, kind: &str, values: &[(&str, Value)], title: &str, x: f32| {
        let values = values.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
        let mut node = scratch.kinds().get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = nodecraft_graph::Position { x, y: -240.0 };
        node
    };
    let tall = [size[1] / 2, size[1] * 3 / 4];
    let small = [size[0] / 4, size[1] / 4];
    let files: Vec<_> = (0..5).map(|n| scene(size, n, fine)).chain([scene(tall, 2, fine), scene(small, 1, fine)]).collect();
    let picture = |n: usize, size| {
        let mut picture = asset(&files[n], "image/png", size);
        if !recorded {
            picture.meta = MediaMeta::default();
        }
        Value::Media(picture)
    };
    let film = Value::Media(asset(b"a film", "video/mp4", [640, 360]));
    let result = |id, value, settings| {
        let mut made = Generation::new(id, vec![value]);
        made.settings = settings;
        made
    };
    let prompt = "A small sailing boat on a mountain lake at dusk, the first stars out, soft light behind the hills";
    let values = [("model", text(MODEL)), ("prompt", text(prompt))];
    let mut lake = make(LAKE, "generation.image", &values, "Boat on the lake", -760.0);
    let mut series = result(SERIES, Value::List((1..4).map(|n| picture(n, size)).collect()), Vec::new());
    series.settings = (0..3).map(|n| JobSettings { item: Some(n), ..settings(prompt, 40 + u64::from(n), true) }).collect();
    series.items = (1..4).map(|n: u8| vec![ItemKey { batch: PHOTO, item: ItemId::from_bytes([n; 16]) }]).collect();
    lake.history = vec![
        result(FIRST, picture(0, size), vec![settings("A small sailing boat on a mountain lake at noon", 7, true)]),
        result(VIDEO, film.clone(), Vec::new()),
        series,
        result(LAST, picture(4, size), vec![settings(prompt, 1_482_094_113, false)]),
    ];
    lake.active = Some(LAST);
    let mut upright = make(TALL, "image.resize", &[], "Upright crop", -340.0);
    upright.history = vec![result(UPRIGHT, picture(5, tall), Vec::new())];
    upright.active = Some(UPRIGHT);
    let photo = make(PHOTO, "source.image", &[("asset", picture(6, small))], "Reference", 80.0);
    let mut clip = make(FILM, "generation.video", &[], "Boat passing by", 500.0);
    clip.history = vec![result(PASSING, film, Vec::new())];
    clip.active = Some(PASSING);
    let mut project = blank;
    let add = |node| Change::AddNode { canvas: C, node };
    for change in [Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }, add(lake), add(upright), add(photo), add(clip)] {
        change.apply(&mut project).unwrap();
    }
    let mut session = Session::new(project).unwrap();
    for file in &files {
        session.import_asset(file).unwrap();
    }
    NodeCraftApp::from_session(session, C).unwrap()
}

pub(in crate::app) fn app() -> NodeCraftApp {
    project([1200, 800], false)
}

/// Frames until every picture is there and nothing moves.
fn settle(h: &mut Window) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    h.run_steps(6);
    loop {
        pictures(h);
        let rests = h.run_ok().is_some();
        let app = h.state();
        if rests && app.previews.test_pending_and_failed().0 == 0 && app.viewing.loupe.settled() && !app.live.working() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert!(std::time::Instant::now() < deadline, "the window never came to rest");
    }
}

fn sized(size: Vec2) -> Window {
    let mut h =
        Harness::builder().with_step_dt(1.0 / 60.0).with_max_steps(160).with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
    settle(&mut h);
    h
}

/// The viewer open on the lake card, in a window of a usual size.
pub(in crate::app) fn window() -> Harness<'static, NodeCraftApp> {
    let mut h = sized(Vec2::new(1280.0, 860.0));
    h.state_mut().selection.only(LAKE);
    h.state_mut().viewer = Some(LAKE);
    settle(&mut h);
    h
}

fn comparing(way: Way) -> Window {
    let mut h = window();
    h.state_mut().viewing.way = way;
    tick(&mut h);
    assert!(h.state().viewing.compares().is_some());
    h
}

/// Presses what is called `name`, with the pointer.
fn press(h: &mut Window, name: &str) {
    let at = h.get_by_label(name).rect().center();
    click(h, at, egui::PointerButton::Primary);
}

/// Turns comparing on or off.
fn tick(h: &mut Window) {
    let at = h.get_by_role_and_label(Access::CheckBox, COMPARE).rect().center();
    click(h, at, egui::PointerButton::Primary);
}

/// It lies in the window, and none of its controls on another.
fn check(h: &Window, what: &str) {
    let (id, rect) = crate::floating::shown(&h.ctx).into_iter().find(|(id, _)| *id == Id::new(PANEL)).unwrap();
    let area = crate::app::panel_check::place_of(h, id);
    assert!(area.expand(1.0).contains_rect(rect), "{what}: {rect:?} leaves {area:?}");
    let crossing = crate::app::panel_check::overlaps(h, id, rect);
    assert!(crossing.is_empty(), "{what}:\n{}", crossing.join("\n"));
}

fn click(h: &mut Window, pos: Pos2, button: egui::PointerButton) {
    h.hover_at(pos);
    h.run_steps(2);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    settle(h);
}

fn key(h: &mut Window, key: Key) {
    h.key_press(key);
    settle(h);
}

fn says(h: &Window, words: &str) -> bool {
    h.query_all_by(|node| [node.label(), node.value()].into_iter().flatten().any(|said| said.contains(words))).next().is_some()
}

fn place(h: &Window, second: bool) -> Rect {
    h.ctx.read_response(pane(second)).unwrap().rect
}

fn zoom(h: &Window) -> Option<f32> {
    h.state().viewing.view.zoom
}

/// Where the picture in the first place stands on the screen.
fn rect(h: &Window) -> Rect {
    let scale = h.ctx.pixels_per_point();
    h.state().viewing.view.rect(&Stage { place: place(h, false), frame: [1200, 800], scale })
}

fn used(h: &Window) -> Option<GenerationId> {
    h.state().session.document().canvases()[&C].nodes()[&LAKE].active
}

fn shot(h: &Window) -> [Option<GenerationId>; 2] {
    let [a, b] = h.state().viewing.compares().unwrap();
    [a.and_then(|spot| spot.result), b.and_then(|spot| spot.result)]
}

/// The wheel, two fingers and a pinch go to the picture under the pointer, and to nothing else.
#[test]
fn it_zooms_to_the_pointer_and_pans_with_everything_that_does_so_on_the_canvas() {
    let mut h = window();
    let (view, document) = (h.state().view, h.state().session.document().clone());
    assert!(says(&h, "Result 4 of 4") && says(&h, "1200 × 800 · in use"));
    assert_eq!(zoom(&h), None);
    let at = place(&h, false).min + Vec2::new(150.0, 120.0);
    let under = |h: &Window| (at - rect(h).min) / rect(h).size();
    let before = under(&h);
    h.hover_at(at);
    h.event(egui::Event::Zoom(4.0));
    settle(&mut h);
    let close = zoom(&h).unwrap();
    assert!((under(&h) - before).length() < 0.002, "what was under the pointer still is: {before:?} {:?}", under(&h));
    // Two fingers pan, as they do on the canvas with the same setting.
    let from = rect(&h).min;
    let wheel = |h: &mut Window, delta| {
        for phase in [egui::TouchPhase::Start, egui::TouchPhase::Move, egui::TouchPhase::End] {
            let delta = if phase == egui::TouchPhase::Move { delta } else { Vec2::ZERO };
            h.event(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, phase, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        settle(h);
    };
    wheel(&mut h, Vec2::new(-40.0, -30.0));
    assert!((rect(&h).min - from - Vec2::new(-40.0, -30.0)).length() < 1.5, "{from:?} {:?}", rect(&h).min);
    // So does a drag, also past the window's edge and back.
    let from = rect(&h).min;
    h.drag_at(at);
    h.step();
    for pos in [at + Vec2::new(30.0, 10.0), Pos2::new(-400.0, -300.0), at + Vec2::new(25.0, 20.0)] {
        h.hover_at(pos);
        h.step();
    }
    h.drop_at(at + Vec2::new(25.0, 20.0));
    settle(&mut h);
    assert!(rect(&h).contains_rect(place(&h, false).shrink(1.0)), "no blank strip beside it: {from:?} {:?}", rect(&h));
    // With the wheel set to zoom it does that here as well.
    h.hover_at(at);
    h.state_mut().canvas_prefs.scroll = nodecraft_engine::settings::ScrollAction::Zoom;
    wheel(&mut h, Vec2::new(0.0, 60.0));
    assert!(zoom(&h).unwrap() > close);
    assert_eq!((h.state().view, h.state().session.document()), (view, &document), "the canvas stays where it is");
}

#[test]
fn its_buttons_zoom_to_fit_to_one_to_one_and_in_steps() {
    let mut h = window();
    press(&mut h, "1:1");
    assert_eq!(zoom(&h), Some(1.0));
    assert!(says(&h, "100 %"));
    press(&mut h, "Zoom in");
    assert!(says(&h, "125 %"));
    press(&mut h, "Zoom out");
    press(&mut h, "Fit");
    assert_eq!(zoom(&h), None);
    assert!(place(&h, false).expand(0.5).contains_rect(rect(&h)));
    // A double click goes to the picture's own size where it was clicked, and back.
    let at = place(&h, false).min + Vec2::new(200.0, 150.0);
    h.run_steps(40);
    for wanted in [Some(1.0), None] {
        h.hover_at(at);
        for pressed in [true, false, true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        }
        settle(&mut h);
        assert_eq!(zoom(&h), wanted);
        h.run_steps(40);
    }
    check(&h, "Image viewer");
}

/// The keys are the viewer's while it has the keyboard: the canvas behind it hears none of them.
#[test]
fn the_keyboard_alone_goes_through_the_results_zooms_and_leaves() {
    let mut h = window();
    let document = h.state().session.document().clone();
    let view = h.state().view;
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(pane(false)));
    key(&mut h, Key::ArrowLeft);
    assert!(says(&h, "Result 3 of 4, picture 3 of 3"));
    for _ in 0..2 {
        key(&mut h, Key::ArrowLeft);
    }
    assert!(says(&h, "Result 3 of 4, picture 1 of 3"));
    key(&mut h, Key::ArrowLeft);
    assert!(says(&h, "Result 2 of 4 is a video. Only pictures can be viewed and compared here."));
    for (role, name) in [(Access::Button, "Zoom in"), (Access::CheckBox, COMPARE)] {
        assert!(h.get_by_role_and_label(role, name).accesskit_node().is_disabled(), "{name}");
    }
    assert!(h.get_by_label("1:1").accesskit_node().is_disabled());
    key(&mut h, Key::Num1);
    assert_eq!(zoom(&h), None, "there is nothing to zoom");
    key(&mut h, Key::ArrowLeft);
    key(&mut h, Key::ArrowLeft);
    assert!(says(&h, "Result 1 of 4") && !says(&h, "in use"), "and it ends there");
    for (press, wanted) in [(Key::Num1, Some(1.0)), (Key::Plus, Some(1.25)), (Key::Minus, Some(1.0)), (Key::Num0, None)] {
        key(&mut h, press);
        assert_eq!(zoom(&h), wanted, "{press:?}");
    }
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::Equals);
    settle(&mut h);
    assert!(zoom(&h).is_some() && h.state().view == view, "the shortcut of the canvas zooms the picture here");
    let from = rect(&h).min;
    key(&mut h, Key::ArrowDown);
    assert!(rect(&h).min.y < from.y);
    for press in [Key::Delete, Key::Backspace, Key::N, Key::T] {
        key(&mut h, press);
    }
    assert_eq!(h.state().session.document(), &document, "nothing was deleted, added or chosen");
    key(&mut h, Key::Escape);
    assert_eq!(h.state().viewer, None);
    assert_eq!(h.state().viewing.loupe.texture_bytes(), 0, "its pictures are let go of");
    // Opened by a key it gives the keyboard back to where it was.
    let expand = h.get_by_role_and_label(Access::Button, "Expand").accesskit_node().id();
    h.get_by_role_and_label(Access::Button, "Expand").focus();
    settle(&mut h);
    key(&mut h, Key::Enter);
    assert_eq!(h.state().viewer, Some(LAKE));
    key(&mut h, Key::Escape);
    assert_eq!(h.state().viewer, None);
    assert_eq!(h.get_by_role_and_label(Access::Button, "Expand").accesskit_node().id(), expand);
    assert!(h.get_by_role_and_label(Access::Button, "Expand").is_focused());
    // So does its Close button, pressed with a key; a click on it puts no ring anywhere.
    for by_key in [true, false] {
        h.get_by_role_and_label(Access::Button, "Expand").focus();
        settle(&mut h);
        key(&mut h, Key::Enter);
        assert_eq!(h.state().viewer, Some(LAKE));
        if by_key {
            h.get_by_label("Close window").focus();
            settle(&mut h);
            key(&mut h, Key::Enter);
        } else {
            press(&mut h, "Close window");
        }
        assert_eq!(h.state().viewer, None);
        assert_eq!(h.get_by_role_and_label(Access::Button, "Expand").is_focused(), by_key);
    }
}

#[test]
fn compare_is_turned_on_and_off_and_changes_nothing() {
    let mut h = window();
    let document = h.state().session.document().clone();
    tick(&mut h);
    assert_eq!(shot(&h), [Some(LAST), Some(SERIES)], "the one before it");
    assert!(says(&h, "A: Result 4 of 4") && says(&h, "B: Result 3 of 4, picture 3 of 3"));
    key(&mut h, Key::ArrowLeft);
    assert!(says(&h, "B: Result 3 of 4, picture 2 of 3"), "the arrow keys change what it is compared with");
    press(&mut h, "Older result for A");
    assert!(says(&h, "A: Result 3 of 4, picture 3 of 3"));
    for (_, name) in WAYS {
        press(&mut h, name);
        check(&h, name);
    }
    key(&mut h, Key::C);
    assert!(h.state().viewing.compares().is_none());
    assert!(says(&h, "Result 3 of 4, picture 3 of 3"), "A stays");
    // From another result the one in use is what it is compared with first.
    key(&mut h, Key::C);
    assert_eq!(shot(&h), [Some(SERIES), Some(LAST)]);
    assert_eq!(h.state().viewing.way, Way::Difference, "the way of comparing stays");
    assert_eq!(h.state().session.document(), &document);
    assert!(!h.state().session.can_undo());
}

#[test]
fn use_this_result_is_one_step_on_either_side() {
    let mut h = comparing(Way::Wipe);
    let before = h.state().session.document().clone();
    assert!(h.query_by_label("Use this result, A").is_none(), "its card uses it");
    press(&mut h, "Use this result, B");
    assert_eq!(used(&h), Some(SERIES));
    assert_eq!(shot(&h), [Some(LAST), Some(SERIES)], "both stay where they are");
    press(&mut h, "Use this result, A");
    assert_eq!(used(&h), Some(LAST));
    for wanted in [SERIES, LAST] {
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        settle(&mut h);
        assert_eq!(used(&h), Some(wanted));
    }
    assert_eq!((h.state().session.document(), h.state().session.can_undo()), (&before, false));
    // The same from a single picture.
    tick(&mut h);
    key(&mut h, Key::ArrowLeft);
    press(&mut h, "Use this result");
    assert_eq!(used(&h), Some(SERIES));
    assert!(h.query_by_label("Use this result").is_none() && says(&h, "in use"));
}

/// Someone who may only look or comment can compare, and isn't offered what the project refuses.
#[test]
fn who_may_not_edit_is_offered_no_use_of_a_result() {
    for role in [nodecraft_sync::Role::View, nodecraft_sync::Role::Comment] {
        let mut h = window();
        h.state_mut().session.set_access(nodecraft_engine::access::Access::new(role, Some("Ana".into())).unwrap());
        key(&mut h, Key::ArrowLeft);
        assert!(h.query_by_label("Use this result").is_none(), "{role:?}");
        tick(&mut h);
        assert!(says(&h, "A: Result 3 of 4") && !h.query_all_by(|node| node.label().is_some_and(|name| name.starts_with("Use this"))).any(|_| true));
        // A click from before the change is refused by the project and says so.
        let mut viewing = std::mem::take(&mut h.state_mut().viewing);
        h.state_mut().go_on(&mut viewing, LAKE, Act::Use { second: false });
        h.state_mut().viewing = viewing;
        assert!(h.state().notice.is_some() && used(&h) == Some(LAST));
    }
}

#[test]
fn the_wipe_follows_the_pointer_and_the_arrow_keys() {
    let mut h = comparing(Way::Wipe);
    assert_eq!(h.state().viewing.wipe, 0.5);
    let grip = |h: &Window| h.get_by_label("Wipe between A and B").rect().center();
    let from = grip(&h);
    h.drag_at(from);
    h.step();
    let quarter = rect(&h).left() + rect(&h).width() * 0.25;
    h.hover_at(Pos2::new(quarter, from.y));
    h.step();
    h.step();
    assert!((h.state().viewing.wipe - 0.25).abs() < 0.02, "{}", h.state().viewing.wipe);
    // Out of the window it stays at the end, and the button is let go of out there.
    h.hover_at(Pos2::new(-900.0, from.y));
    h.step();
    h.event(egui::Event::PointerGone);
    h.step();
    h.event(egui::Event::PointerButton {
        pos: Pos2::new(-900.0, from.y),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    settle(&mut h);
    assert_eq!(h.state().viewing.wipe, 0.0);
    h.hover_at(place(&h, false).center());
    settle(&mut h);
    assert_eq!(h.state().viewing.wipe, 0.0, "the pointer moves nothing once it is let go of");
    h.get_by_label("Wipe between A and B").focus();
    settle(&mut h);
    key(&mut h, Key::ArrowRight);
    assert!((h.state().viewing.wipe - 0.02).abs() < 1e-6);
    h.key_press_modifiers(egui::Modifiers::SHIFT, Key::ArrowRight);
    settle(&mut h);
    assert!((h.state().viewing.wipe - 0.12).abs() < 1e-6);
    key(&mut h, Key::End);
    assert_eq!(h.state().viewing.wipe, 1.0);
    key(&mut h, Key::Home);
    assert_eq!(h.state().viewing.wipe, 0.0);
    assert_eq!(shot(&h), [Some(LAST), Some(SERIES)], "the arrows were the wipe's");
}

#[test]
fn side_by_side_shows_the_same_part_of_both() {
    let mut h = comparing(Way::Beside);
    let (a, b) = (place(&h, false), place(&h, true));
    assert!(a.size() == b.size() && !a.intersects(b), "{a:?} {b:?}");
    let at = b.min + b.size() * 0.3;
    h.hover_at(at);
    h.event(egui::Event::Zoom(6.0));
    settle(&mut h);
    let zoomed = zoom(&h).unwrap();
    let left = rect(&h).min - a.min;
    let from = a.min + (at - b.min);
    // The same point of the first picture is still at the same place in its half.
    h.hover_at(from);
    h.event(egui::Event::Zoom(1.5));
    settle(&mut h);
    let grown = (from - a.min) - ((from - a.min) - left) * 1.5;
    assert!((zoom(&h).unwrap() - zoomed * 1.5).abs() < 0.01 && (rect(&h).min - a.min - grown).length() < 1.5);
    assert!(says(&h, "A: Result 4 of 4") && says(&h, "B: Result 3 of 4"));
}

#[test]
fn the_difference_says_how_much_and_can_be_brightened() {
    let mut h = comparing(Way::Difference);
    assert!(says(&h, "The lighter, the more they differ:"));
    assert!(says(&h, "Difference between A: Result 4 of 4"));
    press(&mut h, "Show small differences brighter");
    assert!(h.state().viewing.bright);
    press(&mut h, "Newer result for B");
    assert_eq!(shot(&h), [Some(LAST), Some(LAST)]);
    assert!(says(&h, "Both are the same picture.") && !says(&h, "brighter"));
}

/// Two cards, or a card and a photo of the person's own: the sizes and the shapes are told.
#[test]
fn two_selected_cards_are_compared_whatever_their_size() {
    let mut h = sized(Vec2::new(1280.0, 860.0));
    for (other, words) in [(TALL, "They differ in shape"), (PHOTO, "They differ in size")] {
        h.state_mut().viewer = None;
        h.state_mut().selection.replace([LAKE, other].into_iter().collect());
        settle(&mut h);
        press(&mut h, COMPARE);
        assert_eq!(h.state().viewing.compares().unwrap().map(|spot| spot.unwrap().node), [LAKE, other], "from left to right");
        assert!(says(&h, words) && says(&h, "A: Boat on the lake · Result 4 of 4"), "{words}");
        for way in [Way::Wipe, Way::Beside, Way::Difference] {
            h.state_mut().viewing.way = way;
            settle(&mut h);
            check(&h, "Two cards compared");
        }
    }
    assert!(says(&h, "B: Reference · Imported picture") && says(&h, "An imported picture has no recorded settings."));
}

#[test]
fn it_lists_which_settings_differ() {
    let mut h = comparing(Way::Wipe);
    assert!(says(&h, "Settings that differ"));
    assert!(says(&h, "Turbo, A: Off, B: On") || says(&h, "Turbo, A: No, B: Yes"), "{:?}", h.state().viewing.told.as_ref().map(|told| &told.differences));
    press(&mut h, "Older result for A");
    assert!(says(&h, "None: both were made with the same settings."));
    // One without: that says nothing about whether they differ.
    h.state_mut().view_picture(LAKE, None, None);
    h.state_mut().selection.replace([LAKE, TALL].into_iter().collect());
    settle(&mut h);
    key(&mut h, Key::C);
    let told = h.state().viewing.told.as_ref().unwrap();
    let why = told.differences.as_ref().unwrap_err().clone();
    assert!(says(&h, &why), "{why}");
}

#[test]
fn texts_are_shown_from_where_they_differ() {
    let long = "a wide view of the lake, ".repeat(40);
    let [a, b] = apart(Some(&format!("{long}at noon")), Some(&format!("{long}at dusk{}", ", still".repeat(80))), 240);
    assert!(a.starts_with('…') && a.ends_with("at noon") && b.contains("at dusk") && b.ends_with('…'));
    assert_eq!(apart(Some("12"), None, 240), ["12", "Not set"].map(str::to_owned));
}

/// What is looked at can go at any time: deleted here, undone, or by someone else in a shared project.
#[test]
fn a_picture_that_goes_leaves_the_other_or_the_one_in_use() {
    let delete = |h: &mut Window, result: GenerationId| {
        h.state_mut().session.dispatch("history.delete", &json!({"canvas": C, "id": LAKE, "generation": result})).unwrap();
        settle(h);
    };
    let remove = |h: &mut Window, card: NodeId| {
        h.state_mut().session.dispatch("node.remove", &json!({"canvas": C, "id": card})).unwrap();
        settle(h);
    };
    let mut h = window();
    key(&mut h, Key::ArrowLeft);
    delete(&mut h, SERIES);
    assert!(says(&h, "That result is gone. This is the one its card uses now.") && says(&h, "Result 3 of 3"));
    let mut h = comparing(Way::Beside);
    delete(&mut h, SERIES);
    assert!(h.state().viewing.compares().is_none() && says(&h, "The picture it was compared with is gone."));
    let mut h = comparing(Way::Difference);
    delete(&mut h, LAST);
    assert!(says(&h, "The other picture is gone.") && says(&h, "Result 3 of 3, picture 3 of 3"));
    // Undone, nothing of the comparison comes back by itself.
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    settle(&mut h);
    assert!(h.state().viewing.compares().is_none() && h.state().viewer == Some(LAKE));
    let two = |h: &mut Window| {
        h.state_mut().selection.replace([LAKE, TALL].into_iter().collect());
        h.state_mut().compare_selected();
        settle(h);
        assert!(h.state().viewing.compares().is_some());
    };
    two(&mut h);
    remove(&mut h, LAKE);
    assert_eq!(h.state().viewer, Some(TALL));
    remove(&mut h, TALL);
    assert_eq!(h.state().viewer, None);
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    settle(&mut h);
    two(&mut h);
    // Another canvas has other cards.
    let other = CanvasId::from_bytes([0xdd; 16]);
    h.state_mut().session.dispatch("canvas.create", &json!({"canvas": other, "title": "Second"})).unwrap();
    h.state_mut().open_canvas(other);
    settle(&mut h);
    assert_eq!((h.state().viewer, h.state().viewing.loupe.texture_bytes()), (None, 0));
}

#[test]
fn a_missing_picture_is_said_and_shown_once_it_is_back() {
    let mut h = window();
    let bytes = scene([300, 200], 3, false);
    let lost = asset(&bytes, "image/png", [300, 200]);
    let mut made = Generation::new(GenerationId::from_bytes([0xe5; 16]), vec![Value::Media(lost)]);
    made.settings = Vec::new();
    h.state_mut().session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": LAKE, "generation": made}]})).unwrap();
    settle(&mut h);
    assert!(says(&h, "Result 5 of 5") && says(&h, "300 × 200"), "it goes on to what the card uses");
    let shown = |h: &Window| h.state().viewing.loupe.texture_bytes() > 0;
    assert!(!shown(&h));
    h.state_mut().session.import_asset(&bytes).unwrap();
    // It looks again after a second.
    h.run_steps(90);
    settle(&mut h);
    assert!(shown(&h));
}

/// A window on pictures without a recorded size, whose small copies come from `previews`.
fn unrecorded(previews: crate::preview::Previews) -> Window {
    let mut app = project_of([1200, 800], true, false);
    app.previews = previews;
    app.selection.only(LAKE);
    app.viewer = Some(LAKE);
    Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(160)
        .with_size(Vec2::new(1280.0, 860.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app)
}

/// What a model made has no size recorded. Neither while its small copy is on the way nor where there
/// won't be one, as for a larger file in a browser, is it shown or compared at a size it hasn't.
#[test]
fn a_picture_without_a_recorded_size_is_shown_at_its_own_once_that_is_read() {
    use crate::preview::{MAX_INLINE_BYTES, Preview, Previews};
    let last = scene([1200, 800], 4, true);
    assert!(last.len() > MAX_INLINE_BYTES, "{}", last.len());
    let last = asset(&last, "image/png", [1200, 800]).hash;
    for (previews, comes) in [(Previews::never_ready(), true), (Previews::without_worker(), false)] {
        let mut h = unrecorded(previews);
        // Every frame until it is there: the size is the right one or none.
        let rest = |h: &mut Window, looks: usize| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            let mut quiet = 0;
            while quiet < 6 {
                let frame = h.state().viewing.frame;
                assert!(frame.is_none_or(|frame| frame == [1200, 800]), "{frame:?}");
                if h.state().viewing.loupe.texture_bytes() == 0 {
                    let said: Vec<_> = h.query_all_by(|node| node.role() == Access::Image).filter_map(|node| node.accesskit_node().label()).collect();
                    assert!(said.iter().any(|said| ["Loading the picture…", "Comparing…"].iter().any(|words| said.contains(words))), "{said:?} {frame:?}");
                }
                assert!(!says(h, "No difference"));
                let there = h.state().viewing.loupe.settled() && h.state().viewing.loupe.texture_bytes() >= looks * 1200 * 800 * 4;
                quiet = if there { quiet + 1 } else { 0 };
                assert!(std::time::Instant::now() < until, "the picture never came");
                std::thread::sleep(std::time::Duration::from_millis(1));
                h.step();
            }
        };
        rest(&mut h, 1);
        let ctx = h.ctx.clone();
        let small = h.state_mut().previews.request(&ctx, last, 512.0, || None);
        assert!(if comes { matches!(small, Preview::Pending) } else { matches!(small, Preview::Unavailable(_)) });
        assert!(says(&h, "1200 × 800 · in use"));
        h.key_press(Key::Num1);
        rest(&mut h, 1);
        assert_eq!((zoom(&h), rect(&h).size()), (Some(1.0), Vec2::new(1200.0, 800.0) / h.ctx.pixels_per_point()));
        h.key_press(Key::ArrowLeft);
        h.step();
        assert_eq!(h.state().viewing.frame, Some([1200, 800]), "the window doesn't jump on the way to the next one");
        rest(&mut h, 1);
        h.state_mut().viewing.way = Way::Difference;
        h.key_press(Key::C);
        h.step();
        rest(&mut h, 1);
        assert!(says(&h, "The lighter, the more they differ:"));
        h.state_mut().viewing.way = Way::Beside;
        h.step();
        rest(&mut h, 2);
    }
}

#[test]
fn a_picture_whose_size_cannot_be_read_says_why_and_the_other_is_still_shown() {
    let mut h = window();
    let lost = AssetRef { meta: MediaMeta::default(), ..asset(b"lost", "image/png", [1, 1]) };
    let made = Generation::new(GenerationId::from_bytes([0xe8; 16]), vec![Value::Media(lost)]);
    h.state_mut().session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": LAKE, "generation": made}]})).unwrap();
    settle(&mut h);
    assert!(says(&h, "This picture's data is missing") && says(&h, "– %"));
    assert!(h.get_by_label("1:1").accesskit_node().is_disabled(), "there is nothing to zoom");
    tick(&mut h);
    for way in [Way::Wipe, Way::Beside, Way::Difference] {
        h.state_mut().viewing.way = way;
        settle(&mut h);
        assert!(says(&h, "This picture's data is missing") && !says(&h, "No difference"), "{way:?}");
        assert_eq!(h.state().viewing.loupe.texture_bytes() > 0, way != Way::Difference, "{way:?}");
    }
}

/// Neither is made smaller for the other: the place they share is as wide and as high as either.
#[test]
fn a_standing_picture_beside_a_lying_one_keeps_its_own_size() {
    let mut h = window();
    let bytes = scene([700, 1000], 3, false);
    h.state_mut().session.import_asset(&bytes).unwrap();
    let made = Generation::new(GenerationId::from_bytes([0xe9; 16]), vec![Value::Media(asset(&bytes, "image/png", [700, 1000]))]);
    h.state_mut().session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": LAKE, "generation": made}]})).unwrap();
    settle(&mut h);
    tick(&mut h);
    assert_eq!(h.state().viewing.frame, Some([1200, 1000]));
    assert!(says(&h, "They differ in shape"));
}

#[test]
fn a_video_is_refused_where_two_cards_are_compared() {
    let mut h = sized(Vec2::new(1280.0, 860.0));
    h.state_mut().selection.replace([LAKE, FILM].into_iter().collect());
    settle(&mut h);
    assert!(h.query_by_label(COMPARE).is_none(), "the bar offers no way to do it");
    h.state_mut().session.dispatch("view.viewer", &json!({})).unwrap();
    settle(&mut h);
    assert_eq!(h.state().viewer, None);
    assert!(says(&h, "Both selected cards have to show a picture"));
    let entry = h.state().palette_entries().into_iter().find(|entry| entry.label == "View or compare pictures").unwrap();
    assert!(!entry.available());
}

/// The result's menu, the menu of two cards, the bar for several, a batch's items and the palette.
#[test]
fn every_way_in_opens_it_on_what_it_was_asked_for() {
    let mut h = sized(Vec2::new(1280.0, 860.0));
    let only = |h: &mut Window| {
        h.state_mut().viewer = None;
        h.state_mut().selection.only(LAKE);
        settle(h);
    };
    only(&mut h);
    h.get_by_label_contains("Results:").click();
    settle(&mut h);
    for (row, wanted) in [("Compare with the one in use", Some([Some(LAST), Some(FIRST)])), ("View larger", None)] {
        let first = h.get_by_label("Result 1 of 4").rect().center();
        click(&mut h, first, egui::PointerButton::Secondary);
        press(&mut h, row);
        assert_eq!(h.state().viewer, Some(LAKE), "{row}");
        assert_eq!(h.state().viewing.compares().map(|pair| pair.map(|spot| spot.and_then(|spot| spot.result))), wanted);
        h.state_mut().viewer = None;
        settle(&mut h);
        if h.query_by_label("Result 1 of 4").is_none() {
            h.get_by_label_contains("Results:").click();
            settle(&mut h);
        }
    }
    key(&mut h, Key::Escape);
    only(&mut h);
    h.state_mut().session.dispatch("view.viewer", &json!({})).unwrap();
    settle(&mut h);
    assert_eq!((h.state().viewer, h.state().viewing.compares()), (Some(LAKE), None));
    h.state_mut().viewer = None;
    h.state_mut().selection.replace([LAKE, TALL].into_iter().collect());
    settle(&mut h);
    let grip = card_grip(h.state(), TALL);
    click(&mut h, grip, egui::PointerButton::Secondary);
    press(&mut h, "Compare the two pictures");
    assert!(h.state().viewing.compares().is_some());
    only(&mut h);
    h.state_mut().session.dispatch("history.select", &json!({"canvas": C, "id": LAKE, "generation": SERIES})).unwrap();
    h.state_mut().batch_review = Some(batch_review::BatchReview::new(LAKE));
    settle(&mut h);
    press(&mut h, "Next");
    press(&mut h, "View larger");
    assert!(says(&h, "Result 3 of 4, picture 2 of 3"));
    tick(&mut h);
    assert!(says(&h, "B: Result 3 of 4, picture 1 of 3"), "with another of the batch");
}

/// Everything can be reached down to the smallest window and at twice the size.
#[test]
fn small_windows_and_a_large_interface_keep_all_of_it() {
    for (size, scale) in [(Vec2::new(320.0, 240.0), 1.0), (Vec2::new(640.0, 400.0), 1.0), (Vec2::new(1280.0, 800.0), 2.0)] {
        let mut h = sized(size);
        h.ctx.set_pixels_per_point(scale);
        h.state_mut().viewer = Some(LAKE);
        settle(&mut h);
        for way in [None, Some(Way::Wipe), Some(Way::Beside), Some(Way::Difference)] {
            if let Some(way) = way {
                h.state_mut().viewing.way = way;
                if h.state().viewing.compares().is_none() {
                    key(&mut h, Key::C);
                }
                settle(&mut h);
                assert!(h.state().viewing.compares().is_some());
            }
            let what = format!("{way:?} in {size:?} at {scale}");
            check(&h, &what);
            let place = place(&h, false);
            assert!(place.width() >= 80.0 && place.height() >= 40.0, "{what}: {place:?}");
            for name in ["Fit", "1:1", "Zoom in", "Zoom out"] {
                let room = crate::floating::shown(&h.ctx).iter().find(|(id, _)| *id == Id::new(PANEL)).unwrap().1;
                let rect = h.get_by_label(name).rect();
                assert!(rect.left() >= room.left() && rect.right() <= room.right(), "{what}: {name} at {rect:?} in {room:?}");
            }
        }
        key(&mut h, Key::Num1);
        assert_eq!(zoom(&h), Some(1.0));
        key(&mut h, Key::Escape);
        assert_eq!(h.state().viewer, None);
    }
}

/// Pictures of it, for a person to look at: `NODECRAFT_SHOTS` says where to.
#[test]
#[ignore = "saves pictures"]
fn pictures_of_the_viewer() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    let open = |size: Vec2, way: Option<Way>| -> Shell {
        let mut h = shell(project([2400, 1600], true), size, crate::theme::ThemeKind::Dark);
        h.state_mut().selection.only(LAKE);
        h.state_mut().viewer = Some(LAKE);
        settle(&mut h);
        if let Some(way) = way {
            h.state_mut().viewing.way = way;
            key(&mut h, Key::C);
        }
        h
    };
    let save = |h: &mut Shell, name: &str| {
        settle(h);
        save_both(h, &folder, name);
    };
    let big = Vec2::new(1280.0, 860.0);
    let mut h = open(big, None);
    save(&mut h, "single");
    let at = place(&h, false).min + place(&h, false).size() * Vec2::new(0.3, 0.6);
    h.hover_at(at);
    h.event(egui::Event::Zoom(5.0));
    save(&mut h, "zoomed-in");
    key(&mut h, Key::Num0);
    for _ in 0..4 {
        key(&mut h, Key::ArrowLeft);
    }
    save(&mut h, "a-video");
    for (way, name) in [(Way::Wipe, "wipe"), (Way::Beside, "side-by-side"), (Way::Difference, "difference")] {
        let mut h = open(big, Some(way));
        save(&mut h, name);
    }
    let mut h = open(Vec2::new(1280.0, 1300.0), Some(Way::Wipe));
    for _ in 0..4 {
        key(&mut h, Key::ArrowLeft);
    }
    save(&mut h, "differing-settings");
    let mut h = open(big, None);
    h.state_mut().selection.replace([LAKE, TALL].into_iter().collect());
    h.state_mut().viewer = None;
    save(&mut h, "two-selected");
    h.state_mut().viewing.way = Way::Beside;
    h.state_mut().compare_selected();
    save(&mut h, "two-cards");
    // Two of about as many pixels in other shapes, as a model makes them: no size recorded, no small copy.
    let mut app = project_of([1344, 768], true, false);
    app.previews = crate::preview::Previews::without_worker();
    let bytes = scene([832, 1216], 2, true);
    app.session.import_asset(&bytes).unwrap();
    let standing = AssetRef { meta: MediaMeta::default(), ..asset(&bytes, "image/png", [832, 1216]) };
    let made = Generation::new(GenerationId::from_bytes([0xe9; 16]), vec![Value::Media(standing)]);
    app.session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": LAKE, "generation": made}]})).unwrap();
    app.viewer = Some(LAKE);
    let mut h = shell(app, big, crate::theme::ThemeKind::Dark);
    settle(&mut h);
    save(&mut h, "no-recorded-size");
    for (way, name) in [(Way::Beside, "other-shapes"), (Way::Difference, "other-shapes-difference")] {
        h.state_mut().viewing.way = way;
        if h.state().viewing.compares().is_none() {
            key(&mut h, Key::C);
            key(&mut h, Key::ArrowLeft);
        }
        save(&mut h, name);
    }
    for (size, name) in [(Vec2::new(320.0, 240.0), "small-320"), (Vec2::new(640.0, 400.0), "small-640")] {
        let mut h = open(size, Some(Way::Wipe));
        save(&mut h, name);
        let mut h = open(size, None);
        save(&mut h, &format!("{name}-single"));
    }
}

#[test]
fn a_worker_that_asks_for_a_frame_never_stops_it() {
    for way in [Way::Wipe, Way::Beside, Way::Difference] {
        let mut h = comparing(way);
        let at = place(&h, false).center();
        h.hover_at(at);
        h.event(egui::Event::Zoom(2.0));
        key(&mut h, Key::ArrowLeft);
        crate::app::tool_escape_tests::while_workers_ask(&mut h, 60);
    }
}
