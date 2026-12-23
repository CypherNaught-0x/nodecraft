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
fn a_running_jobs_picture_shows_under_its_card_and_changes_nothing_else() {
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
    assert!(tile.top() >= card.bottom() && tile.left() >= card.left() - 1.0 && tile.right() <= card.right() + 1.0, "{tile:?} under {card:?}");
    assert!((tile.width() / tile.height() - 1.5).abs() < 0.05, "in its own shape: {tile:?}");
    assert!(node(app).history.is_empty(), "it isn't a result");
    assert_eq!((app.session.revision(), app.session.can_undo()), (revision, undo), "and nothing is recorded");

    let key = app.runs.as_ref().unwrap().jobs().iter().find(|view| view.node == N).unwrap().key;
    h.state_mut().runs.as_mut().unwrap().cancel(key).unwrap();
    frames_until(&mut h, |h| !is_shown(h) && !h.state().runs.as_ref().unwrap().is_busy());
    assert!(node(h.state()).history.is_empty(), "a cancelled job leaves the card as it was");
}

/// The status line's stop button stays clear of the picture under it, and stops the card.
#[test]
fn a_card_with_a_picture_can_still_be_stopped() {
    let mut h = scene(Harness::builder(), vec![sketch(1)], u32::MAX);
    generate(&mut h);
    frames_until(&mut h, is_shown);
    let tile = h.get_by_role_and_label(Role::Image, LABEL).rect();
    let stop = h.get_by_role_and_label(Role::Button, super::queue_panel::STOP).rect();
    assert!(!tile.contains(stop.center()), "{stop:?} over {tile:?}");
    press(&mut h, Role::Button, super::queue_panel::STOP);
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

/// The running card with its picture, dark and light: `NODECRAFT_REVIEW_EVIDENCE=/abs/folder`.
#[test]
#[ignore = "renders review evidence"]
fn render_run_picture_review_evidence() {
    let folder = std::path::PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let mut h = scene(Harness::builder().wgpu(), vec![sketch(1), sketch(8)], u32::MAX);
    generate(&mut h);
    frames_until(&mut h, is_shown);
    for (kind, name) in [(crate::theme::ThemeKind::Dark, "run-picture-dark.png"), (crate::theme::ThemeKind::Light, "run-picture-light.png")] {
        crate::theme::apply(&h.ctx, kind);
        h.state_mut().theme = kind;
        for _ in 0..10 {
            h.step();
            std::thread::sleep(Duration::from_millis(5));
        }
        h.render().unwrap().save(folder.join(name)).unwrap();
    }
}
