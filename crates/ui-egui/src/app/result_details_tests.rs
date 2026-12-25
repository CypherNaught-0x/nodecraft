//! Result details, driven with real pointer events through every way in. Nothing here runs a model.
use super::*;
use crate::app::appearance::look_tests::{Shell, shell};
use crate::app::shell::dock::Dockable;
use crate::app::tests::pictures;
use crate::app::topbar_tests::open_entry;
use egui::accesskit::Role as Access;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_exec::cost::{Basis, Charge, UsageEntry, UsageLog};
use nodecraft_graph::{Canvas, CatalogEntry, Edge, Endpoint, Generation, ItemKey, JobInput, JobSettings};
use nodecraft_types::{Currency, EdgeId, ItemId, Money, ProviderTarget, Unsigned};

const C: CanvasId = CanvasId::from_bytes([0xb1; 16]);
const FOX: NodeId = NodeId::from_bytes([0xb2; 16]);
const PHOTO: NodeId = NodeId::from_bytes([0xb3; 16]);
const SCENE: NodeId = NodeId::from_bytes([0xc5; 16]);
const CROP: NodeId = NodeId::from_bytes([0xb4; 16]);
const RUN: [u8; 16] = [0xb5; 16];
const OLD: GenerationId = GenerationId::from_bytes([0xb6; 16]);
const BATCH: GenerationId = GenerationId::from_bytes([0xb7; 16]);
const CROPPED: GenerationId = GenerationId::from_bytes([0xb8; 16]);
const MODEL: &str = "fal.qwen-image3-edit";
const PROMPT: &str = "A red fox crossing a frozen lake at dusk, long shadows on the snow, a line of dark firs behind it. Soft rim light on the fur, \
breath visible in the cold air, seen from low on the ice with an 85 mm lens. Keep the horizon level and the palette to dusk blue, amber and white.\n\n\
The fox looks towards the light and leaves a single row of tracks. No people, no buildings, no text. Fine grain, as on film, and a little haze over the far shore.";

fn whole(n: u64) -> Value {
    Value::Unsigned(Unsigned(n))
}
fn text(text: &str) -> Value {
    Value::Text(text.into())
}

/// A lake at dusk, at another hour for each `n`.
fn png(n: u8) -> Vec<u8> {
    let (w, h) = (96u32, 72u32);
    let shift = f32::from(n) * 22.0;
    let pixels: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x as f32, y as f32)))
        .flat_map(|(x, y)| {
            let shore = 40.0 + (x * 0.17).sin() * 3.0 + (x * 0.41).sin() * 1.5;
            let sun = ((x - 62.0).powi(2) + (y - 26.0).powi(2)).sqrt();
            let [r, g, b] = if y > shore + 4.0 {
                [150.0 - y * 0.5, 165.0 - y * 0.6, 200.0 - y * 0.4]
            } else if y > shore - 6.0 - ((x * 1.3).sin() * 4.0).abs() {
                [28.0, 38.0, 52.0]
            } else {
                let glow = (1.0 - sun / 60.0).max(0.0) * 150.0;
                [70.0 + shift + glow, 80.0 + glow * 0.7, 130.0 - shift + glow * 0.2]
            };
            [r as u8, g as u8, b as u8, 255]
        })
        .collect();
    nodecraft_media::encode_png(w, h, &pixels, &Default::default()).unwrap()
}
fn asset(n: u8) -> AssetRef {
    let hash = nodecraft_types::Blake3::from_bytes(*blake3::hash(&png(n)).as_bytes());
    AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta { width: Some(96), height: Some(72), ..Default::default() } }
}

fn settings(prompt: &str, seed: u64) -> JobSettings {
    JobSettings {
        provider: "fal".into(),
        instance: None,
        model: "alibaba/qwen-image-3/edit".into(),
        catalog: Some(CatalogEntry { model: MODEL.into(), version: "0f".repeat(16) }),
        params: [
            ("image_preset".to_owned(), text("2k-square")),
            ("num_images".to_owned(), whole(1)),
            ("output_format".to_owned(), text("webp")),
            ("enable_prompt_expansion".to_owned(), Value::Bool(false)),
            ("turbo".to_owned(), Value::Bool(true)),
            ("seed".to_owned(), whole(seed)),
        ]
        .into(),
        inputs: vec![JobInput { role: "prompt".into(), value: text(prompt) }, JobInput { role: "images".into(), value: Value::Media(asset(0)) }],
        item: None,
        billable_units: Some(serde_json::from_value(json!("1")).unwrap()),
        execution_ms: Some(12_400),
        cut_short: false,
        drawn: Some(Vec::new()),
    }
}

fn made(id: GenerationId, n: u8, settings: Vec<JobSettings>) -> Generation {
    let mut made = Generation::new(id, vec![Value::Media(asset(n))]);
    made.settings = settings;
    made
}
/// The result the charge is for.
fn newest() -> GenerationId {
    nodecraft_exec::run::result_id(&RUN, FOX, 0)
}

/// A photo wired into an image card with three results: one without settings, one of a batch of three
/// and the one in use. Beside it a card that crops without a model.
pub(in crate::app) fn app() -> NodeCraftApp {
    let blank = Project::new(ProjectId::from_bytes([0xb9; 16]), "Winter lake").unwrap();
    let scratch = Session::new(blank.clone()).unwrap();
    let make = |id, kind: &str, values: &[(&str, Value)], title: &str, x: f32, y: f32| {
        let values = values.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
        let mut node = scratch.kinds().get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = nodecraft_graph::Position { x, y };
        node
    };
    let photo = make(PHOTO, "source.image", &[("asset", Value::Media(asset(0)))], "Lake reference", -760.0, -240.0);
    let mut fox = make(FOX, "generation.image", &[("model", text(MODEL)), ("prompt", text("a fox")), ("seed", whole(5))], "Fox on the lake", -340.0, -240.0);
    let item = |n: u8| ItemKey { batch: PHOTO, item: ItemId::from_bytes([n; 16]) };
    let of = |n: u32| JobSettings { item: Some(n), ..settings(&format!("A lake, hour {}", n + 1), 100 + u64::from(n)) };
    let mut batch = made(BATCH, 1, (0..3).map(of).collect());
    batch.outputs = vec![Value::List((1..=3).map(|n| Value::Media(asset(n))).collect())];
    batch.items = (1..=3).map(|n| vec![item(n)]).collect();
    fox.history = vec![made(OLD, 2, Vec::new()), batch, made(newest(), 1, vec![settings(PROMPT, 1_482_094_113)])];
    fox.active = Some(newest());
    let mut crop = make(CROP, "image.resize", &[], "Square crop", 80.0, -240.0);
    crop.history = vec![made(CROPPED, 3, Vec::new())];
    crop.active = Some(CROPPED);
    let wire = Edge {
        id: EdgeId::from_bytes([0xba; 16]),
        from: Endpoint { node: PHOTO, port: photo.outputs[0].name.clone() },
        to: Endpoint { node: FOX, port: "images".into() },
        order: 0,
    };
    let mut project = blank;
    let add = |node| Change::AddNode { canvas: C, node };
    for change in [Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }, add(photo), add(fox), add(crop), Change::Connect { canvas: C, edge: wire }] {
        change.apply(&mut project).unwrap();
    }
    let mut session = Session::new(project).unwrap();
    for n in 0..=3 {
        assert_eq!(session.import_asset(&png(n)).unwrap(), asset(n).hash);
    }
    let mut app = NodeCraftApp::from_session(session, C).unwrap();
    let mut log = UsageLog::default();
    let key = format!("nodecraft:{}:0", RUN.map(|byte| format!("{byte:02x}")).concat());
    let cost = Money::new(Currency::USD, 75_000);
    let entry = UsageEntry {
        at_ms: 1_700_000_000_000,
        session: "now".into(),
        node: FOX,
        provider: "fal".into(),
        instance: None,
        project: None,
        model: MODEL.into(),
        cost,
        idempotency_key: key.clone(),
        status: Charge::Estimate,
        basis: None,
        quoted: None,
    };
    assert!(log.record(entry).unwrap());
    log.settle_target_as(&ProviderTarget::default_instance("fal").unwrap(), &key, cost, Some(Basis::Reported)).unwrap();
    app.session.swap_resource(Some(nodecraft_engine::run_cmds::UsageSnapshot(std::sync::Arc::new(log))));
    app
}

/// [`app`] with a Technique made of the image card, whose result cost what the card inside it did.
fn with_technique() -> NodeCraftApp {
    let mut app = app();
    let id = |n: u8| NodeId::from_bytes([n; 16]);
    let publish = json!({"canvas": C, "published": CanvasId::from_bytes([0xc1; 16]), "seed": id(0xc2), "technique": nodecraft_types::TechniqueId::from_bytes([0xc3; 16]),
        "name": "Winter scene", "inputs": [{"node": PHOTO, "name": "Photo"}], "outputs": [{"node": FOX, "name": "Picture"}]});
    app.session.dispatch("technique.publish", &publish).unwrap();
    let place = json!({"canvas": C, "version": CanvasId::from_bytes([0xc1; 16]), "id": SCENE, "pos": {"x": 80.0, "y": 60.0}});
    app.session.dispatch("technique.place", &place).unwrap();
    let node = app.session.document().canvases()[&C].nodes()[&SCENE].clone();
    let output = if node.outputs[0].port_type.many { Value::List(vec![Value::Media(asset(1))]) } else { Value::Media(asset(1)) };
    let key = format!("nodecraft:{}:0", RUN.map(|byte| format!("{byte:02x}")).concat());
    let made = Generation { job_keys: Some(vec![key]), ..Generation::new(GenerationId::from_bytes([0xc4; 16]), vec![output]) };
    app.session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": SCENE, "generation": made}]})).unwrap();
    app
}

type Window = Harness<'static, NodeCraftApp>;

/// Frames until every picture is read, every card that works by itself has, and nothing moves. What
/// comes to rest may bring another picture into view, which is waited for too.
fn settle(h: &mut Window) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    h.run_steps(8);
    loop {
        pictures(h);
        let rests = h.run_ok().is_some();
        let app = h.state();
        if rests && app.previews.test_pending_and_failed().0 == 0 && !app.live.working() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert!(std::time::Instant::now() < deadline, "the window never came to rest");
    }
}
fn window() -> Window {
    let mut h = Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(160)
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app());
    settle(&mut h);
    h
}
fn press(h: &mut Window, name: &str) {
    // Where it is once the list stands still and nothing comes in between press and release.
    h.get_by_role_and_label(Access::Button, name).scroll_to_me();
    h.run_steps(24);
    settle(h);
    h.get_by_role_and_label(Access::Button, name).click();
    settle(h);
}
fn select(h: &mut Window, card: NodeId) {
    h.state_mut().selection.only(card);
    settle(h);
}
fn open(h: &mut Window, card: NodeId) {
    select(h, card);
    h.state_mut().open_details(None);
    settle(h);
}
fn card(h: &Window, id: NodeId) -> nodecraft_graph::Node {
    h.state().session.document().canvases()[&C].nodes()[&id].clone()
}
fn at(h: &Window) -> (GenerationId, usize) {
    let at = h.state().details.at.unwrap();
    (at.generation, at.call)
}
fn says(h: &Window, words: &str) -> bool {
    h.query_all_by(|node| [node.label(), node.value()].into_iter().flatten().any(|said| said.contains(words))).next().is_some()
}

/// Puts the keyboard into the search field of the Library's History tab.
fn search(h: &mut Window) {
    let dock = h.state().shell_frame().dock.unwrap();
    let field = h.query_all_by_role(Access::TextInput).find(|field| dock.contains_rect(field.rect())).unwrap().rect().center();
    h.hover_at(field);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: field, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    settle(h);
}

#[test]
fn details_show_what_a_result_was_made_with() {
    let mut h = window();
    open(&mut h, FOX);
    for words in [
        "Result 3 of 3 · in use",
        "A red fox crossing a frozen lake",
        "Qwen-Image 3 edit (fal)",
        "2K square · 2048 × 2048",
        "1482094113 · set on the card",
        "From “Lake reference”",
        "12.4 s",
        "0.075 USD",
        "Turbo is no longer a setting of this model.",
    ] {
        assert!(says(&h, words), "{words}");
    }
    crate::app::panel_check::check_open_panels(&h, "Result details");
    // The rest of a long prompt is a click away, and what is copied is all of it.
    press(&mut h, "Show all of it");
    assert!(h.query_by_role_and_label(Access::Button, "Show less").is_some());
    let mut copied = None;
    h.get_by_role_and_label(Access::Button, "Copy prompt").scroll_to_me();
    h.run_steps(24);
    settle(&mut h);
    h.get_by_role_and_label(Access::Button, "Copy prompt").click();
    for _ in 0..6 {
        h.step();
        for command in &h.output().platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text.clone());
            }
        }
    }
    assert_eq!(copied.as_deref(), Some(PROMPT));
}

#[test]
fn old_batch_and_local_results_say_what_is_known() {
    let mut h = window();
    open(&mut h, FOX);
    press(&mut h, "Previous result in details");
    assert_eq!(at(&h), (BATCH, 0));
    assert!(says(&h, "Item 1 of 3") && says(&h, "A lake, hour 1"));
    press(&mut h, "Next item in details");
    press(&mut h, "Next item in details");
    assert!(says(&h, "Item 3 of 3") && says(&h, "A lake, hour 3") && says(&h, "102 · set on the card"));
    assert_eq!(h.state().details.shown.as_ref().unwrap().picture, Some(asset(3)), "the picture that call made");
    assert!(h.get_by_label("Next item in details").accesskit_node().is_disabled(), "it was the last");

    press(&mut h, "Previous result in details");
    assert_eq!(at(&h), (OLD, 0));
    assert!(says(&h, "No settings were recorded with this result") && says(&h, "Not known: no charge here can be tied to this result."));
    assert!(h.query_by_label("Use these settings").is_none() && h.query_by_label("Reuse this seed").is_none(), "there is nothing to put back");
    assert_eq!(card(&h, FOX).active, Some(newest()), "looking changes nothing");

    // Another card with a result brings its own; one without leaves it be.
    select(&mut h, CROP);
    assert_eq!(at(&h).0, CROPPED);
    assert!(says(&h, "without a model") && !says(&h, "No charge recorded"));
    select(&mut h, PHOTO);
    assert_eq!(at(&h).0, CROPPED);
}

/// A Technique's result has no settings of its own, and says that rather than that it is old. What
/// the cards inside it were charged is its cost.
#[test]
fn a_techniques_result_says_who_made_it_and_what_that_cost() {
    let mut h = Harness::builder()
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(160)
        .with_size(Vec2::new(1400.0, 1000.0))
        .build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), with_technique());
    settle(&mut h);
    open(&mut h, SCENE);
    for words in ["Made by the cards inside this Technique.", "Time and cost", "0.075 USD"] {
        assert!(says(&h, words), "{words}");
    }
    let dock = h.state().shell_frame().dock.unwrap();
    let edge = dock.right() - h.get_by_label("0.075 USD").rect().right();
    assert!(edge >= h.state().theme.tokens().space_m, "the cost keeps the panel's margin: {edge}");
    assert!(!says(&h, "older") && !says(&h, "No charge recorded") && h.query_by_label("Use these settings").is_none());
    crate::app::panel_check::check_open_panels(&h, "Result details of a Technique's result");
}

#[test]
fn settings_go_back_in_one_undo_step_and_what_is_gone_is_named() {
    let mut h = window();
    open(&mut h, FOX);
    let before = h.state().session.document().clone();
    press(&mut h, "Use these settings");
    let now = card(&h, FOX);
    assert_eq!((&now.params["prompt"], &now.params["seed"], &now.params["image_preset"]), (&text(PROMPT), &whole(1_482_094_113), &text("2k-square")));
    assert!(says(&h, "Put back: "), "{:?}", h.state().details.error);
    assert!(says(&h, "Turbo was left out: Qwen-Image 3 edit (fal) no longer has this setting."));
    assert!(says(&h, "Nothing has run. Undo takes this back."));
    crate::app::panel_check::check_open_panels(&h, "Result details after putting settings back");
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    settle(&mut h);
    assert_eq!(h.state().session.document(), &before, "one undo step");
    assert!(!says(&h, "Put back: "), "what was undone isn't claimed");

    press(&mut h, "Reuse this seed");
    let now = card(&h, FOX);
    assert_eq!((&now.params["prompt"], &now.params["seed"]), (&text("a fox"), &whole(1_482_094_113)));
}

#[test]
fn a_new_card_gets_the_settings_and_a_free_place() {
    let mut h = window();
    open(&mut h, FOX);
    let before = h.state().session.document().canvases()[&C].nodes().clone();
    press(&mut h, "New card with these settings");
    let nodes = h.state().session.document().canvases()[&C].nodes().clone();
    let new: Vec<_> = nodes.values().filter(|node| !before.contains_key(&node.id)).collect();
    let [new] = new.as_slice() else { panic!("{:?}", h.state().details.error) };
    assert_eq!((&new.params["prompt"], new.history.len()), (&text(PROMPT), 0));
    assert_eq!(nodes[&FOX], before[&FOX], "the card stays as it is");
    let t = h.state().theme.tokens();
    let rect = |node: &nodecraft_graph::Node| payload_rect(&h.state().session, C, node, t);
    assert!(before.values().all(|node| !rect(node).intersects(rect(new))), "it covers no other card");
    let wires = h.state().session.document().canvases()[&C].edges().values().filter(|edge| edge.to.node == new.id && edge.from.node == PHOTO).count();
    assert_eq!((wires, at(&h).0), (1, newest()), "wired to the same picture");
    assert!(says(&h, "Added a card with these settings."));
}

/// The results chip, the card's menu, the image viewer, the Library and the palette all lead to it.
#[test]
fn details_open_from_everywhere_a_result_is() {
    let mut h = window();
    select(&mut h, FOX);
    let close = |h: &mut Window| {
        h.state_mut().details.open = false;
        settle(h);
    };
    h.get_by_label_contains("Results:").click();
    settle(&mut h);
    press(&mut h, "Result details");
    assert!(h.state().details.open);
    assert_eq!(at(&h).0, newest());
    close(&mut h);
    h.key_press(egui::Key::Escape);
    settle(&mut h);

    select(&mut h, CROP);
    let grip = crate::app::tests::card_grip(h.state(), CROP);
    h.hover_at(grip);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: grip, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE });
        h.run_steps(2);
    }
    settle(&mut h);
    press(&mut h, "Result details");
    assert!(h.state().details.open);
    assert_eq!(at(&h).0, CROPPED);
    close(&mut h);

    h.state_mut().viewer = Some(FOX);
    settle(&mut h);
    press(&mut h, "Details");
    assert!(h.state().details.open);
    assert_eq!(at(&h).0, newest());
    close(&mut h);
    h.state_mut().viewer = None;

    h.state_mut().session.dispatch("view.details", &json!({})).unwrap();
    settle(&mut h);
    assert!(h.state().details.open);
    close(&mut h);

    open_entry(&mut h, "Techniques");
    settle(&mut h);
    h.get_by_label("History").click();
    settle(&mut h);
    search(&mut h);
    h.event(egui::Event::Text("HOUR 2".into()));
    settle(&mut h);
    assert!(says(&h, "A lake, hour 2") && h.query_by_label("Details of Fox on the lake · 3/3").is_none(), "only the result whose prompt has it");
    assert!(says(&h, "Qwen-Image 3 edit (fal)") && !says(&h, "alibaba/"), "its model goes by its name");
    press(&mut h, "Details of Fox on the lake · 2/3");
    assert_eq!(at(&h).0, BATCH);
}

/// It goes on to what the card made next, but not away from a result someone is looking at.
#[test]
fn it_follows_the_card_only_from_the_result_in_use() {
    let mut h = window();
    open(&mut h, FOX);
    let use_ = |h: &mut Window, result: GenerationId| {
        h.state_mut().session.dispatch("history.select", &json!({"canvas": C, "id": FOX, "generation": result})).unwrap();
        settle(h);
    };
    use_(&mut h, BATCH);
    assert_eq!(at(&h).0, BATCH);
    press(&mut h, "Previous result in details");
    use_(&mut h, newest());
    assert_eq!(at(&h).0, OLD);
    // Deleted meanwhile: what the card uses is there instead.
    h.state_mut().session.dispatch("history.delete", &json!({"canvas": C, "id": FOX, "generation": OLD})).unwrap();
    settle(&mut h);
    assert_eq!(at(&h).0, newest());
    h.state_mut().session.dispatch("history.clear", &json!({"canvas": C, "id": FOX})).unwrap();
    settle(&mut h);
    assert!(says(&h, "No result to show"));
}

/// Details, Settings and Canvases stand in the one dock: each takes the place of the one before, and
/// the keyboard goes back to where it was when the last of them closes.
#[test]
fn it_shares_the_dock_with_settings_and_canvases() {
    let mut h = window();
    select(&mut h, FOX);
    let holds = |h: &Window, panel: Dockable| {
        assert_eq!(h.state().shell.dock.holder(), Some(panel));
        let open = |of: Dockable| h.state().dockable_open(of);
        let all = [Dockable::Details, Dockable::Settings, Dockable::Sheets];
        assert_eq!(all.map(open), all.map(|of| of == panel), "only {panel:?}");
    };
    for (command, panel) in [
        ("view.details", Dockable::Details),
        ("view.settings", Dockable::Settings),
        ("view.details", Dockable::Details),
        ("view.sheets", Dockable::Sheets),
        ("view.details", Dockable::Details),
    ] {
        h.state_mut().session.dispatch(command, &json!({})).unwrap();
        settle(&mut h);
        holds(&h, panel);
    }
    assert_eq!(at(&h).0, newest(), "it still shows the selected card's result");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Comma);
    settle(&mut h);
    holds(&h, Dockable::Settings);
    press(&mut h, "Close window");
    assert_eq!(h.state().shell.dock.holder(), None, "closing it doesn't bring the one before back");
}

/// Its result can go with its canvas, or with the project: it then shows what the selected card has, or
/// that there is nothing. A copied canvas's result is made the same way, and was never charged.
#[test]
fn it_lets_go_of_a_result_whose_canvas_or_project_is_gone() {
    const COPY: CanvasId = CanvasId::from_bytes([0xc7; 16]);
    let mut h = window();
    h.state_mut().session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
    open(&mut h, FOX);
    assert!(says(&h, "0.075 USD"));
    h.state_mut().session.dispatch("file.save_as", &json!({"location": "lake"})).unwrap();
    h.state_mut().session.dispatch("canvas.duplicate", &json!({"canvas": C, "copy": COPY})).unwrap();
    h.state_mut().open_canvas(COPY);
    settle(&mut h);
    assert!(says(&h, "No result to show"));
    let twin = h.state().session.document().canvases()[&COPY].nodes().values().find(|node| node.title == "Fox on the lake").unwrap().id;
    select(&mut h, twin);
    assert_eq!(h.state().details.at.map(|at| (at.canvas, at.id)), Some((COPY, twin)));
    assert!(says(&h, "A red fox crossing a frozen lake") && says(&h, "Not known: no charge here can be tied to this result."));
    assert!(!says(&h, "0.075 USD") && !says(&h, "12.4 s"), "the charge and the time are the original's");

    h.state_mut().session.dispatch("canvas.remove", &json!({"canvas": COPY})).unwrap();
    settle(&mut h);
    assert_eq!(h.state().canvas, C);
    assert!(says(&h, "No result to show"));
    for _ in 0..2 {
        // The canvas back, and then the copy taken back.
        h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
        settle(&mut h);
        assert!(h.state().details.open && says(&h, "No result to show"));
    }
    select(&mut h, FOX);
    assert!(says(&h, "0.075 USD"));

    assert!(h.state_mut().start_new_project(true), "{:?}", h.state().notice);
    settle(&mut h);
    assert!(h.state().details.open && h.state().details.shown.is_none() && says(&h, "No result to show"));
    // The project opened again has the same ids, and nothing from before is left on them.
    h.state_mut().session.dispatch("file.open", &json!({"location": "lake", "discard_dirty": true})).unwrap();
    h.state_mut().after_file_open();
    settle(&mut h);
    open(&mut h, FOX);
    assert_eq!(at(&h).0, newest());
    assert!(says(&h, "A red fox crossing a frozen lake"));
}

#[test]
fn how_long_it_took_and_lists_are_words() {
    assert_eq!([took(840), took(12_400), took(125_000), took(3_780_000)], ["0.8 s", "12.4 s", "2 min 5 s", "1 h 3 min"]);
    let names: Vec<String> = ["Model", "Prompt", "Steps"].map(str::to_owned).into();
    assert_eq!([list(&names[..1]), list(&names[..2]), list(&names)], ["Model", "Model and Prompt", "Model, Prompt and Steps"]);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_result_details() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let save = |h: &mut Shell, name: &str| {
        settle(h);
        crate::app::appearance::look_tests::save_both(h, std::path::Path::new(&folder), name);
    };
    let big = Vec2::new(1280.0, 860.0);
    let scene = |size: Vec2| {
        let mut h = shell(app(), size, crate::theme::ThemeKind::Dark);
        settle(&mut h);
        h
    };
    let mut h = scene(big);
    open(&mut h, FOX);
    save(&mut h, "details");
    press(&mut h, "Use these settings");
    save(&mut h, "after-use-these-settings");
    let mut h = scene(big);
    open(&mut h, FOX);
    press(&mut h, "Previous result in details");
    press(&mut h, "Next item in details");
    save(&mut h, "details-of-a-batch-item");
    press(&mut h, "Previous result in details");
    save(&mut h, "details-without-settings");
    let mut h = scene(big);
    open(&mut h, FOX);
    press(&mut h, "New card with these settings");
    save(&mut h, "after-new-card");
    let mut h = shell(with_technique(), big, crate::theme::ThemeKind::Dark);
    settle(&mut h);
    open(&mut h, SCENE);
    save(&mut h, "details-of-a-technique");
    let mut h = scene(big);
    open_entry(&mut h, "Techniques");
    settle(&mut h);
    h.get_by_label("History").click();
    settle(&mut h);
    search(&mut h);
    h.event(egui::Event::Text("lake".into()));
    save(&mut h, "history-search");
    let mut h = scene(big);
    select(&mut h, FOX);
    h.get_by_label_contains("Results:").click();
    save(&mut h, "results-popover");
    let mut h = scene(big);
    h.state_mut().viewer = Some(FOX);
    save(&mut h, "viewer");
    let mut h = scene(Vec2::new(640.0, 400.0));
    open(&mut h, FOX);
    save(&mut h, "details-small");
    press(&mut h, "Use these settings");
    save(&mut h, "after-use-these-settings-small");
    let mut h = scene(Vec2::new(1280.0, 1500.0));
    open(&mut h, FOX);
    save(&mut h, "details-tall");
}
