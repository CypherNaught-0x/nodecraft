//! A running image job's picture shows under its card as view state: the card keeps its size and
//! its result, nothing is recorded, and the picture goes when the job ends. The mock provider
//! sends the pictures; nothing here reads the keychain or calls a real provider.
use super::run_pictures::LABEL;
use super::runs::{Make, Runs};
use super::*;
use egui::accesskit::Role;
use egui_kittest::{
    Harness, HarnessBuilder,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::{
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    provider_setup::Readiness,
    run_cmds::RunCatalog,
    run_jobs::{JobState, Made},
};
use nodecraft_provider_testkit::mock::{MockModel, MockOutput, MockProvider};
use nodecraft_providers::Output;
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([97; 16]);
const N: NodeId = NodeId::from_bytes([98; 16]);

const IMAGE: &str = r#"
[[model]]
id = "mock-picture"
provider = "mock"
provider_model = "mock-image"
label = "Mock picture"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.01 USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
"#;

/// A rough landscape 96 by 64, blurrier the smaller `step` is, as a sampler's previews are.
fn sketch(step: u32) -> Output {
    let block = 16 / step.clamp(1, 16);
    let mut pixels = Vec::new();
    for y in 0..64u32 {
        for x in 0..96u32 {
            let (x, y) = (x / block * block, y / block * block);
            let hill = 40 + x.abs_diff(60) / 3;
            pixels.extend(if y > hill { [60, 110, 70, 255] } else { [90 + (y * 2) as u8, 140, 200, 255] });
        }
    }
    let bytes = nodecraft_media::encode_png(96, 64, &pixels, &Default::default()).unwrap();
    Output::Bytes { mime: "image/png".into(), bytes: bytes.into() }
}

/// An image card on a model that sends `pictures` and then takes `polls`.
fn scene(builder: HarnessBuilder<NodeCraftApp>, pictures: Vec<Output>, polls: u32) -> Harness<'static, NodeCraftApp> {
    let mut model = MockModel::new(MockOutput::Image);
    model.polls = polls;
    let mock = MockProvider::new("mock", [("mock-image".to_owned(), model)]).with_previews("mock-image", pictures);
    let make: Make =
        Box::new(move |adapter, _| if adapter == "mock" { Ok(Arc::new(mock.clone())) } else { Err(Readiness::NotSetUp("not in this test".into())) });
    let snapshot = GenerationCatalog::new(RunCatalog::new(nodecraft_catalog::Catalog::from_toml(IMAGE).unwrap()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([99; 16]), "Pictures").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let values = [("model".into(), Value::Text("mock-picture".into())), ("prompt".into(), Value::Text("Hills at noon".into()))].into();
    let mut node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(N, Default::default(), &values).unwrap();
    node.pos = nodecraft_graph::Position { x: 400.0, y: 80.0 };
    Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let mut services = Services::default();
    let runs = Runs::with_maker(&mut services, make).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    runs.install(&mut session);
    let mut app = NodeCraftApp::from_session(session, C).unwrap();
    app.runs = Some(runs);
    let mut h = builder.with_size(Vec2::new(1200.0, 900.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h
}

fn press(h: &mut Harness<'static, NodeCraftApp>, role: Role, label: &str) {
    let pos = h.get_by_role_and_label(role, label).rect().center();
    h.hover_at(pos);
    h.run();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run();
    }
}

fn frames_until(h: &mut Harness<'static, NodeCraftApp>, done: impl Fn(&Harness<'static, NodeCraftApp>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        h.run();
        if done(h) {
            return;
        }
        assert!(Instant::now() < deadline, "never got there; notice: {:?}", h.state().notice);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn node(app: &NodeCraftApp) -> &nodecraft_graph::Node {
    app.session.document().canvases().get(&C).unwrap().nodes().get(&N).unwrap()
}

fn generate(h: &mut Harness<'static, NodeCraftApp>) {
    press(h, Role::Button, "Generate");
    frames_until(h, |h| h.state().run_confirm.is_some());
    let label = h.get_by_label_contains("Generate for").accesskit_node().label().unwrap_or_default();
    press(h, Role::Button, &label);
}

fn is_shown(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.query_by_role_and_label(Role::Image, LABEL).is_some()
}

#[test]
fn a_running_jobs_picture_shows_where_the_result_will_be_and_changes_nothing_else() {
    let mut h = scene(Harness::builder(), vec![sketch(1), sketch(4)], u32::MAX);
    let t = *h.state().theme.tokens();
    let size = card::world_size(node(h.state()), None, &t);
    assert!(!is_shown(&h));
    generate(&mut h);
    let (revision, undo) = (h.state().session.revision(), h.state().session.can_undo());
    frames_until(&mut h, is_shown);
    let app = h.state();
    assert_eq!(card::world_size(node(app), None, &t), size, "the card keeps its size, so its ports and wires stay put");
    let card = app.view.rect_to_screen(app.viewport.min, *app.painted.get(&N).unwrap());
    let tile = h.get_by_role_and_label(Role::Image, LABEL).rect();
    let stop = h.get_by_role_and_label(Role::Button, crate::card::states::STOP).rect();
    assert!(card.contains_rect(tile) && tile.bottom() <= stop.top(), "{tile:?} in {card:?}, over {stop:?}");
    assert!((tile.width() / tile.height() - 1.5).abs() < 0.05, "in its own shape: {tile:?}");
    assert!(node(app).history.is_empty(), "it isn't a result");
    assert_eq!((app.session.revision(), app.session.can_undo()), (revision, undo), "and nothing is recorded");

    let key = app.runs.as_ref().unwrap().jobs().iter().find(|view| view.node == N).unwrap().key;
    h.state_mut().runs.as_mut().unwrap().cancel(key).unwrap();
    frames_until(&mut h, |h| !is_shown(h) && !h.state().runs.as_ref().unwrap().is_busy());
    assert!(node(h.state()).history.is_empty(), "a cancelled job leaves the card as it was");
}

/// The run button stops the card, clear of the picture over it.
#[test]
fn a_card_with_a_picture_can_still_be_stopped() {
    let mut h = scene(Harness::builder(), vec![sketch(1)], u32::MAX);
    generate(&mut h);
    frames_until(&mut h, is_shown);
    let tile = h.get_by_role_and_label(Role::Image, LABEL).rect();
    let stop = h.get_by_role_and_label(Role::Button, crate::card::states::STOP).rect();
    assert!(!tile.contains(stop.center()), "{stop:?} over {tile:?}");
    press(&mut h, Role::Button, crate::card::states::STOP);
    frames_until(&mut h, |h| !is_shown(h) && !h.state().runs.as_ref().unwrap().is_busy());
    assert_eq!(h.state().runs.as_ref().unwrap().stopped(C, N), Some(false), "stopped after it was sent");
}

#[test]
fn the_picture_gives_way_to_the_result() {
    let mut h = scene(Harness::builder(), vec![sketch(2)], 200);
    generate(&mut h);
    frames_until(&mut h, is_shown);
    frames_until(&mut h, |h| node(h.state()).history.len() == 1);
    h.run();
    assert!(!is_shown(&h), "the card shows the result now");
}

#[test]
fn a_picture_that_cant_be_drawn_shows_nothing() {
    let broken = Output::Bytes { mime: "image/png".into(), bytes: b"\x89PNG\r\n\x1a\nnot really a picture".as_slice().into() };
    let mut h = scene(Harness::builder(), vec![broken], u32::MAX);
    generate(&mut h);
    frames_until(&mut h, |h| h.state().runs.as_ref().unwrap().picture(C, N).is_some());
    for _ in 0..20 {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!is_shown(&h));
}

/// A card at work, in a window whose frames are short enough to watch something settle.
fn at_work(builder: HarnessBuilder<NodeCraftApp>) -> Harness<'static, NodeCraftApp> {
    let mut h = scene(builder.with_step_dt(1.0 / 60.0), vec![], u32::MAX);
    generate(&mut h);
    frames_until(&mut h, |h| h.state().runs.as_ref().unwrap().jobs().iter().any(|job| job.sent));
    h.run_steps(4);
    h
}

/// Records `png` as a result of the card.
fn record(h: &mut Harness<'static, NodeCraftApp>, n: u8, png: &[u8]) -> nodecraft_types::Blake3 {
    let hash = h.state_mut().session.import_asset(png).unwrap();
    let image = Value::Media(nodecraft_types::AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() });
    let made = nodecraft_graph::Generation::new(nodecraft_types::GenerationId::from_bytes([n; 16]), vec![image]);
    h.state_mut().session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": N, "generation": made}]})).unwrap();
    hash
}

/// The card's job ends well, having made `made`; `None` where it doesn't say.
fn done(h: &mut Harness<'static, NodeCraftApp>, made: Option<nodecraft_types::Blake3>) {
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| {
        for job in jobs {
            job.state = JobState::Done;
            job.made = made.map(|made| Made { attempt: 1, assets: vec![made] });
        }
    });
}

/// How much of the card's picture covers its average colour in this frame: 1 is all of it. `None` while
/// there is no picture.
fn covers(h: &Harness<'static, NodeCraftApp>) -> Option<f32> {
    fn find(shape: &egui::Shape) -> Option<f32> {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
            egui::Shape::Rect(rect) if rect.brush.is_some() => Some(f32::from(rect.fill.a()) / 255.0),
            _ => None,
        }
    }
    h.output().shapes.iter().find_map(|shape| find(&shape.shape))
}

/// What [`covers`] says in each frame of the next half second, from the first with a picture.
fn settling(h: &mut Harness<'static, NodeCraftApp>) -> Vec<f32> {
    let mut seen = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while seen.len() < 30 {
        h.step();
        seen.extend(covers(h));
        if seen.is_empty() {
            assert!(Instant::now() < deadline, "no picture came");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    seen
}

#[track_caller]
fn assert_there(h: &mut Harness<'static, NodeCraftApp>, what: &str) {
    let seen = settling(h);
    assert!(seen.iter().all(|share| *share == 1.0), "{what}: {seen:?}");
}

#[test]
fn a_result_settles_out_of_its_average_colour_once_and_never_again() {
    for says in [true, false] {
        let mut h = at_work(Harness::builder());
        let old = super::card_surface_tests::picture();
        let Output::Bytes { bytes: new, .. } = sketch(8) else { panic!("a picture") };
        let made = record(&mut h, 1, &new);
        done(&mut h, says.then_some(made));
        let seen = settling(&mut h);
        assert!(seen[0] < 0.1 && seen.is_sorted() && seen.last() == Some(&1.0), "{seen:?}");
        let frames = seen.iter().filter(|share| **share < 1.0).count();
        assert!((14..=17).contains(&frames), "260 ms of 60 frames a second: {frames}");
        let still = |h: &Harness<'static, NodeCraftApp>| h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay > Duration::from_millis(30);
        h.run_steps(8);
        assert!(still(&h), "then nothing asks for the next frame at once");

        let pan = h.state().view.pan;
        h.state_mut().view.pan = pan + Vec2::new(9000.0, 0.0);
        h.run_steps(5);
        assert_eq!(covers(&h), None, "out of sight");
        h.state_mut().view.pan = pan;
        assert_there(&mut h, "back in sight");
        let zoom = h.state().view.zoom;
        h.state_mut().view.zoom = 0.3;
        assert_there(&mut h, "as a poster");
        h.state_mut().view.zoom = zoom;
        assert_there(&mut h, "close again");

        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        h.run_steps(3);
        assert_eq!(covers(&h), None, "undone");
        h.state_mut().session.dispatch("edit.redo", &json!({})).unwrap();
        assert_there(&mut h, "brought back");

        record(&mut h, 2, &old);
        assert_there(&mut h, "recorded without a run in this window");
        h.state_mut().session.dispatch("history.previous", &json!({"canvas": C, "id": N})).unwrap();
        assert_there(&mut h, "an older one, chosen");

        // The same project in a window that opens.
        let again = Session::with_registries(h.state().session.document().clone(), Registry::builtins().unwrap(), h.state().session.kinds().clone()).unwrap();
        let mut app = NodeCraftApp::from_session(again, C).unwrap();
        app.session.import_asset(&new).unwrap();
        let mut h =
            Harness::builder().with_step_dt(1.0 / 60.0).with_size(Vec2::new(1200.0, 900.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        assert_there(&mut h, "in a project that opens");
    }
}

#[test]
fn a_result_that_comes_while_nobody_looks_is_simply_there() {
    let Output::Bytes { bytes: new, .. } = sketch(8) else { panic!("a picture") };
    // Out of sight.
    let mut h = at_work(Harness::builder());
    let pan = h.state().view.pan;
    h.state_mut().view.pan = pan + Vec2::new(9000.0, 0.0);
    h.run_steps(2);
    let made = record(&mut h, 1, &new);
    done(&mut h, Some(made));
    h.run_steps(5);
    h.state_mut().view.pan = pan;
    assert_there(&mut h, "it came out of sight");

    // With less motion.
    let mut h = at_work(Harness::builder());
    h.state_mut().session.dispatch("view.motion.set", &json!({"motion": "less"})).unwrap();
    h.run_steps(2);
    let made = record(&mut h, 1, &new);
    done(&mut h, Some(made));
    assert_there(&mut h, "with less motion");

    // The file the card showed all along.
    let mut h = at_work(Harness::builder());
    record(&mut h, 1, &new);
    assert_there(&mut h, "from before");
    let made = record(&mut h, 2, &new);
    done(&mut h, Some(made));
    assert_there(&mut h, "the same picture made again");
}

/// The picture a run made, a third of the way in, half and all of it.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_result_that_settles() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&folder).unwrap();
    for theme in [ThemeKind::Dark, ThemeKind::Light] {
        let mut h = at_work(Harness::builder().with_pixels_per_point(2.0).wgpu());
        h.state_mut().theme = theme;
        let made = record(&mut h, 1, &super::card_surface_tests::picture());
        done(&mut h, Some(made));
        while covers(&h).is_none() {
            h.step();
            std::thread::sleep(Duration::from_millis(1));
        }
        for at in 0..=17 {
            if [0, 3, 7, 17].contains(&at) {
                h.render().unwrap().save(folder.join(format!("settle-{at:02}-{}.png", if theme == ThemeKind::Dark { "dark" } else { "light" }))).unwrap();
            }
            h.step();
        }
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_running_card() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let mut h = scene(Harness::builder().with_pixels_per_point(2.0).wgpu(), vec![sketch(1), sketch(8)], u32::MAX);
    generate(&mut h);
    frames_until(&mut h, is_shown);
    appearance::look_tests::save_both(&mut h, std::path::Path::new(&folder), "run-picture");
}
