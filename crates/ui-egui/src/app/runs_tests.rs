//! The app's runs (#409): Generate waits for the card's provider to be set up, quotes, and the
//! run host drives the accepted run against the mock provider, shown on the card. The adapter
//! maker is a test one; nothing here reads the keychain or calls a real provider.
use super::runs::{Make, Runs};
use super::*;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::secrets::{Account, KeyWorker, MemoryStore, Secret, SecretError, SecretStore, register_key_service, register_key_worker};
use nodecraft_engine::{
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    provider_setup::Readiness,
    run_cmds::RunCatalog,
};
use nodecraft_provider_testkit::mock::{MockFailure, MockModel, MockOutput, MockProvider};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([91; 16]);
const N: NodeId = NodeId::from_bytes([92; 16]);

const MOCK_IMAGE: &str = r#"
[[model]]
id = "mock-square"
provider = "mock"
provider_model = "mock-image"
label = "Mock image"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.04 USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]

[[model]]
id = "mock-round"
provider = "mock"
provider_model = "mock-image"
label = "Mock round image"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.04 USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]

[[model]]
id = "mock-metered"
provider = "mock"
provider_model = "mock-image"
label = "Mock metered image"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "by_usage", currency = "USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]

[[model]]
id = "other-writer"
provider = "other"
provider_model = "other-text"
label = "Other writer"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.01 USD" }
[[model.modes]]
id = "text-to-text"
output = "text"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
"#;

/// A maker that builds `mock` for the `mock` adapter.
fn making(mock: MockProvider) -> Make {
    Box::new(move |adapter, _| if adapter == "mock" { Ok(Arc::new(mock.clone())) } else { Err(Readiness::NotSetUp("not in this test".into())) })
}

fn image(model: MockModel) -> MockProvider {
    MockProvider::new("mock", [("mock-image".to_owned(), model)])
}

fn scene(make: Make) -> Harness<'static, NodeCraftApp> {
    scene_with(make, |_, _| {})
}

/// The scene with the Queue panel open on a finished job.
pub(super) fn queue() -> Harness<'static, NodeCraftApp> {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    generated(&mut h);
    h.state_mut().queue_open = true;
    h.run_steps(12);
    h
}

/// The scene, with `edit` applied to the project before the session opens it.
fn scene_with(make: Make, edit: impl FnOnce(&mut Project, &nodecraft_nodes::Registry)) -> Harness<'static, NodeCraftApp> {
    scene_in(MOCK_IMAGE, "mock-square", make, edit)
}

/// The card on `model`, from the `catalog` given.
fn scene_in(catalog: &str, model: &str, make: Make, edit: impl FnOnce(&mut Project, &nodecraft_nodes::Registry)) -> Harness<'static, NodeCraftApp> {
    scene_on(catalog, model, Runs::with_maker, make, edit)
}

/// [`scene_in`], its runs built by `build`.
fn scene_on(
    catalog: &str,
    model: &str,
    build: fn(&mut Services, Make) -> Result<Runs, nodecraft_types::Error>,
    make: Make,
    edit: impl FnOnce(&mut Project, &nodecraft_nodes::Registry),
) -> Harness<'static, NodeCraftApp> {
    scene_on_with_keys(catalog, model, |services| build(services, make), edit, |_| (None, None))
}

fn scene_on_with_keys(
    catalog: &str,
    model: &str,
    build: impl FnOnce(&mut Services) -> Result<Runs, nodecraft_types::Error>,
    edit: impl FnOnce(&mut Project, &nodecraft_nodes::Registry),
    keys: impl FnOnce(&mut Services) -> (Option<nodecraft_engine::secrets::KeyResults>, Option<Arc<key_changes::KeyChanges>>),
) -> Harness<'static, NodeCraftApp> {
    let catalog = nodecraft_catalog::Catalog::from_toml(catalog).unwrap();
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([93; 16]), "Runs").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut node = kinds
        .get(nodecraft_nodes::generation::KIND)
        .unwrap()
        .instantiate_instance(
            N,
            Default::default(),
            &[("model".into(), Value::Text(model.into())), ("prompt".into(), Value::Text("A red square".into()))].into(),
        )
        .unwrap();
    node.pos = nodecraft_graph::Position { x: 150.0, y: 120.0 };
    Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    edit(&mut project, &kinds);
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let mut services = Services::default();
    let runs = build(&mut services).unwrap();
    let (key_results, key_changes) = keys(&mut services);
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    runs.install(&mut session);
    let mut app = NodeCraftApp::from_session(session, C).unwrap();
    app.runs = Some(runs);
    app.key_results = key_results;
    app.key_changes = key_changes;
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).with_max_steps(120).build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            app.tick_keys(ui.ctx());
            app.show(ui);
        },
        app,
    );
    h.run();
    h
}

/// The response returned by the card's real `submit` interaction this frame. Clearing it
/// before every probe avoids mistaking an earlier response for a freshly laid-out button.
fn generate_response(h: &Harness<'static, NodeCraftApp>) -> Option<egui::Response> {
    h.ctx.data(|data| data.get_temp(egui::Id::new("nodecraft-test-generate-response")))
}

fn clear_generate_response(h: &Harness<'static, NodeCraftApp>) {
    h.ctx.data_mut(|data| data.remove::<egui::Response>(egui::Id::new("nodecraft-test-generate-response")));
}

/// A key-result frame can settle the adapter before the next card frame is hittable.
/// Test the pointer at exactly the position `press` will use, against the actual egui
/// Response: AccessKit bounds alone do not account for clipping or covering layers.
fn wait_for_generate(h: &mut Harness<'static, NodeCraftApp>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut reason = "absent";
    for _ in 0..120 {
        clear_generate_response(h);
        h.step();
        if let Some(button) = h.query_by_role_and_label(Role::Button, "Generate") {
            let pos = button.rect().center();
            clear_generate_response(h);
            h.hover_at(pos);
            h.run();
            if let Some(response) = generate_response(h) {
                let hit_rect =
                    h.ctx.layer_transform_to_global(response.layer_id).map_or(response.interact_rect, |transform| transform * response.interact_rect);
                if response.enabled() && hit_rect.contains(pos) && response.contains_pointer() && response.hovered() {
                    return;
                }
                reason = "disabled, clipped, or covered at the pointer center";
            } else {
                reason = "not laid out after hover";
            }
        }
        assert!(Instant::now() < deadline, "Generate hit target never became ready ({reason}); notice: {:?}", h.state().notice);
    }
    panic!("Generate hit target never became ready ({reason}); notice: {:?}", h.state().notice);
}

fn press(h: &mut Harness<'static, NodeCraftApp>, role: Role, label: &str) {
    // Not for what isn't a button: that would open the project menu over it.
    if role == Role::Button {
        crate::app::topbar_tests::reveal(h, label);
    }
    super::tests::pictures(h);
    let pos = h.get_by_role_and_label(role, label).rect().center();
    h.hover_at(pos);
    h.run();
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    if label == "Generate" {
        clear_generate_response(h);
        h.ctx.data_mut(|data| data.remove::<bool>(egui::Id::new("nodecraft-test-generate-clicked")));
    }
    // One frame: held for as long as something moves, a notice that leaves say, it isn't a click any more.
    h.step();
    let clicked_on_down = label == "Generate" && h.ctx.data(|data| data.get_temp::<bool>(egui::Id::new("nodecraft-test-generate-clicked"))).unwrap_or(false);
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    if label == "Generate" {
        clear_generate_response(h);
        h.ctx.data_mut(|data| data.remove::<bool>(egui::Id::new("nodecraft-test-generate-clicked")));
    }
    h.run();
    if label == "Generate" {
        let clicked_on_up = h.ctx.data(|data| data.get_temp::<bool>(egui::Id::new("nodecraft-test-generate-clicked"))).unwrap_or(false);
        assert!(clicked_on_down || clicked_on_up, "Generate pointer press was not delivered to the actual button; notice: {:?}", h.state().notice);
    }
}

/// Clicks a button in a window or dialog. A pointer held down on a window repaints every frame,
/// so [`press`]'s frame between press and release would never settle there.
fn click(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    super::tests::pictures(h);
    h.get_by_role_and_label(Role::Button, label).click();
    h.run();
}

/// Frames, as the window's loop runs them, until `done`.
fn frames_until(h: &mut Harness<'static, NodeCraftApp>, done: impl Fn(&NodeCraftApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        h.run();
        if done(h.state()) {
            return;
        }
        assert!(Instant::now() < deadline, "never got there; notice: {:?}", h.state().notice);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn accept(h: &mut Harness<'static, NodeCraftApp>) {
    let label = h.get_by_label_contains("Generate for").accesskit_node().label().unwrap_or_default();
    press(h, Role::Button, &label);
}

fn node(app: &NodeCraftApp) -> &nodecraft_graph::Node {
    app.session.document().canvases().get(&C).unwrap().nodes().get(&N).unwrap()
}

fn idle(app: &NodeCraftApp) -> bool {
    app.runs.as_ref().is_some_and(|runs| !runs.is_busy())
}

#[test]
fn generate_sets_up_the_provider_first_then_quotes_and_records_the_run() {
    let mock = image(MockModel::new(MockOutput::Image));
    // The keychain may prompt: the maker answers only once the gate opens, and frames go on.
    let (open, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let inner = making(mock.clone());
    let mut h = scene(Box::new(move |adapter, settings| {
        let _ = gate.lock().unwrap().recv();
        inner(adapter, settings)
    }));
    press(&mut h, Role::Button, "Generate");
    assert!(h.state().run_confirm.is_none(), "no quote before the provider is set up");
    assert_eq!(h.state().notice.as_deref(), Some(super::runs::SETTING_UP));
    frames_until(&mut h, |_| true);
    assert!(h.state().run_confirm.is_none());
    open.send(()).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(h.state().notice, None);
    assert!(mock.requests().is_empty(), "the quote alone sends nothing");
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    assert_eq!(mock.requests().len(), 1, "one accepted run, one request");
    assert!(h.query_by_label("Run failed").is_none(), "notice: {:?}", h.state().notice);
}

#[test]
fn the_browsers_inline_maker_hands_the_provider_over_on_the_next_tick() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene_on(MOCK_IMAGE, "mock-square", Runs::with_inline_maker, making(mock.clone()), |_, _| {});
    press(&mut h, Role::Button, "Generate");
    assert!(h.state().run_confirm.is_none(), "the adapter is handed over on a tick, not inside the click");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(h.state().notice, None);
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    assert_eq!(mock.requests().len(), 1);
}

/// The scene, its card on the by-usage model, which its provider quotes at 0.3 USD.
fn metered() -> (Harness<'static, NodeCraftApp>, MockProvider) {
    let price = nodecraft_types::Money { currency: nodecraft_types::Currency::USD, micros: 300_000 };
    let mock = image(MockModel::new(MockOutput::Image)).with_quote("mock-image", Ok(price));
    let mut h = scene(making(mock.clone()));
    let session = &mut h.state_mut().session;
    let preview = session.dispatch("node.model_preview", &json!({"canvas": C, "nodes": [N], "model": "mock-metered"})).unwrap();
    let revision = session.revision();
    let set = json!({"canvas": C, "nodes": [N], "model": "mock-metered", "expected_revision": revision, "preview_binding": preview["binding"]});
    session.dispatch("node.set_model", &set).unwrap();
    h.run();
    (h, mock)
}

#[test]
fn a_by_usage_card_is_priced_by_its_providers_quote_before_it_runs() {
    let (mut h, mock) = metered();
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.as_ref().is_some_and(|confirm| !confirm.estimating()));
    assert_eq!(mock.quoted().len(), 1, "the provider was asked once");
    assert!(mock.requests().is_empty(), "asking for a price sends nothing");
    // The dialog grew with the provider's price: let it settle where it is shown.
    h.run();
    h.run();
    h.get_by_label_contains("1 step is priced by its provider's quote");
    let label = h.get_by_label_contains("Generate for").accesskit_node().label().unwrap_or_default();
    assert!(label.ends_with("for 0.30 USD"), "the quoted price is the whole price: {label}");
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    assert_eq!(mock.requests().len(), 1);
}

/// A catalogue price needs no provider: it is there before the first run has set one up.
#[test]
fn a_card_says_its_price_before_its_provider_is_set_up() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene(making(mock.clone()));
    (0..12).for_each(|_| h.step());
    assert_eq!(h.get_by_role_and_label(Role::Button, "Generate").accesskit_node().value().as_deref(), Some("0.04 USD est."));
    assert!(!h.state().runs.as_ref().unwrap().has_cached_adapters(), "and none was set up for it");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.run();
    h.get_by_role_and_label(Role::Button, "Generate for 0.04 USD");
    assert!(mock.requests().is_empty());
}

/// The card says that its price isn't known rather than asking for it: asking sends the inputs.
#[test]
fn a_price_on_a_card_never_asks_a_provider() {
    let (mut h, mock) = metered();
    let key = |h: &Harness<'static, NodeCraftApp>| h.get_by_role_and_label(Role::Button, "Generate").accesskit_node().value();
    let settle = |h: &mut Harness<'static, NodeCraftApp>| (0..12).for_each(|_| h.step());
    settle(&mut h);
    assert_eq!(key(&h).as_deref(), Some("Price not known"));
    assert!(mock.quoted().is_empty() && mock.requests().is_empty(), "nothing left this computer");
    // Once the question has asked, the card knows too.
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.as_ref().is_some_and(|confirm| !confirm.estimating()));
    assert_eq!(mock.quoted().len(), 1);
    h.run();
    h.run();
    click(&mut h, "Cancel");
    settle(&mut h);
    assert_eq!(key(&h).as_deref(), Some("0.30 USD est."));
    assert_eq!(mock.quoted().len(), 1, "and didn't ask again");
}

#[test]
fn a_budget_refusing_an_unknown_price_is_checked_again_with_the_providers_quote() {
    let (mut h, mock) = metered();
    let usd = |micros| nodecraft_types::Money { currency: nodecraft_types::Currency::USD, micros };
    let budgets = nodecraft_exec::cost::Budgets { session: Some(usd(1_000_000)), ..Default::default() };
    h.state_mut().session.swap_resource(Some(nodecraft_engine::run_cmds::BudgetState { budgets, spent: Default::default() }));
    let request = json!({"canvas": C, "mode": "selected", "nodes": [N]});
    assert_eq!(h.state_mut().session.dispatch("run.quote", &request).unwrap()["allowed"], false, "a capped session refuses an unknown price");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.as_ref().is_some_and(|confirm| !confirm.estimating()));
    assert_eq!(mock.quoted().len(), 1, "the provider is asked even though the run couldn't start yet");
    h.run();
    h.run();
    let label = h.get_by_label_contains("Generate for").accesskit_node().label().unwrap_or_default();
    assert!(label.ends_with("for 0.30 USD"), "the quoted price is within the cap: {label}");
}

/// A stand-in for Higgsfield's Soul ID trainer, by its catalog id, and a model that picks from
/// the account's Soul IDs, so the lists can be refreshed.
const SOUL_TRAINING: &str = r#"
[[model]]
id = "higgsfield.soul-id-trainer"
provider = "mock"
provider_model = "mock-image"
label = "Mock Soul ID trainer"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.04 USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
[[model.params.params]]
name = "custom_reference_id"
label = "Soul ID"
control = { type = "text", multiline = false, max_bytes = 64 }
[model.parameter_contract]
version = { major = 1, minor = 0 }
namespace = "higgsfield.soul-id-trainer"
owner = "model"
[[model.parameter_contract.rules]]
param = "custom_reference_id"
options = { id = "higgsfield.soul_ids" }
[[model.parameter_contract.schema.params]]
name = "custom_reference_id"
label = "Soul ID"
control = { type = "text", multiline = false, max_bytes = 64 }
"#;

#[test]
fn a_recorded_soul_id_training_fetches_the_option_lists_again() {
    let mut h = scene_in(SOUL_TRAINING, "higgsfield.soul-id-trainer", making(image(MockModel::new(MockOutput::Image))), |_, _| {});
    let asked = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let seen = asked.clone();
    h.state_mut()
        .session
        .register_host_service(nodecraft_engine::option_fetch::OPTION_SERVICE, move |request| {
            seen.lock().unwrap().push(request.clone());
            Ok(serde_json::json!({"pending": 1}))
        })
        .unwrap();
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    assert!(asked.lock().unwrap().is_empty(), "nothing is fetched before the training ends");
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1, "one fetch for the recorded training: {asked:?}");
    assert!(asked[0]["sources"].as_array().unwrap().iter().any(|source| source == "higgsfield.soul_ids"), "{asked:?}");
}

#[test]
fn a_running_card_says_so_until_its_run_ends() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = scene(making(image(slow)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.card_status(C, N).is_some_and(|s| s.starts_with("Generating "))));
    // The mock reports its progress: the card shows it.
    h.get_by_label_contains("Generating ");
}

/// A provider that reports no progress: the card and the queue say how long the job has taken
/// and what is usual for its model, so a normal wait doesn't look like a stuck one.
#[test]
fn a_silent_job_shows_its_time_against_the_usual() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    slow.silent = true;
    let mut h = scene_in(&MOCK_IMAGE.replacen("latency_s = 0", "latency_s = 120", 1), "mock-square", making(image(slow)), |_, _| {});
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    let status = |app: &NodeCraftApp| app.runs.as_ref().and_then(|runs| runs.card_status(C, N)).unwrap_or_default();
    frames_until(&mut h, |app| status(app) == "Generating…");
    let later = |h: &mut Harness<'static, NodeCraftApp>, ms| {
        super::runs::LATER_MS.set(ms);
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        // The queue fits its longer text over the next frames.
        h.run();
    };
    later(&mut h, 100_000);
    assert!(status(h.state()).starts_with("Generating 1:4") && status(h.state()).ends_with(", usually about 2 min"), "{}", status(h.state()));
    h.get_by_label_contains("usually about 2 min");
    open_queue(&mut h);
    assert_eq!(h.get_all_by_label_contains("usually about 2 min").count(), 2, "on the card and in the queue");
    shot(&mut h, "job-time-usual");
    later(&mut h, 400_000);
    assert!(status(h.state()).ends_with(", longer than the usual 2 min"), "{}", status(h.state()));
    assert!(h.ctx.content_rect().contains_rect(h.get_by_role_and_label(Role::Button, "Cancel").rect()), "the queue stays in the window");
    shot(&mut h, "job-time-longer");
    super::runs::LATER_MS.set(0);
}

/// Saves what the window shows when `NODECRAFT_SHOTS` names a folder, to look at.
fn shot(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    if let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") {
        h.render().unwrap().save(std::path::Path::new(&folder).join(format!("{name}.png"))).unwrap();
    }
}

#[test]
fn a_failed_run_is_shown_on_its_card_with_the_reason() {
    let mut refusing = MockModel::new(MockOutput::Image);
    refusing.fail = Some(MockFailure::Submit(nodecraft_providers::ErrorKind::UnsupportedInput));
    let mut h = scene(making(image(refusing)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    h.get_by_label("Run failed: input not supported");
    let title = crate::card::title(node(h.state()), None);
    assert!(h.state().notice.as_deref().is_some_and(|n| n.starts_with(&format!("“{title}” failed: "))), "{:?}", h.state().notice);
    assert!(node(h.state()).history.is_empty());
    // The notice leads back to the card, wherever the canvas has gone meanwhile.
    h.state_mut().view.pan = Vec2::splat(-9_000.0);
    h.state_mut().view.zoom = 0.3;
    h.run();
    click(&mut h, "Show card");
    h.run();
    let app = h.state();
    assert_eq!(app.selection.nodes(), &[N].into_iter().collect());
    // It is centred by its place, below which it is drawn a little taller for what it says.
    let place = payload_rect(&app.session, app.canvas, node(app), app.theme.tokens());
    let at = app.view.rect_to_screen(app.viewport.min, place);
    assert!((at.center() - app.viewport.center()).length() < 1.0, "{at:?}");
    assert!(app.view.zoom >= crate::card::edit_min_zoom(app.theme.tokens()), "close enough to read");
}

/// A card that fails stops the ones after it: the queue runs them all again as one quote.
#[test]
fn retry_and_continue_quotes_the_failed_card_with_what_was_waiting_for_it() {
    const LAYERS: NodeId = NodeId::from_bytes([97; 16]);
    const FLIP: NodeId = NodeId::from_bytes([98; 16]);
    const APART: NodeId = NodeId::from_bytes([99; 16]);
    let mut refusing = MockModel::new(MockOutput::Image);
    refusing.fail = Some(MockFailure::Submit(nodecraft_providers::ErrorKind::Auth));
    let mock = image(refusing);
    let mut h = scene(making(mock.clone()));
    let session = &mut h.state_mut().session;
    // An image run can make several, which the Layer Editor takes.
    let (layers, port) = (nodecraft_nodes::layers::ID, nodecraft_nodes::layers::INPUT);
    for (id, kind, from, y) in
        [(LAYERS, layers, Some((N, port)), 120.0), (FLIP, "image.flip", Some((LAYERS, "image")), 500.0), (APART, "image.flip", None, 900.0)]
    {
        session.dispatch("node.create", &json!({"canvas": C, "id": id, "kind": kind, "pos": {"x": 600.0, "y": y}})).unwrap();
        if let Some((from, input)) = from {
            let port = session.document().canvases()[&C].nodes()[&from].outputs[0].name.clone();
            let mut bytes = *id.as_bytes();
            bytes[0] ^= 1;
            let edge = json!({"id": EdgeId::from_bytes(bytes), "from": {"node": from, "port": port}, "to": {"node": id, "port": input}, "order": 0});
            session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
        }
    }
    h.run();
    h.state_mut().request_runs(vec![N, LAYERS, FLIP], super::generate::RunKind::Generate).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, FLIP).is_some()));
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.contains("” failed: ") && !notice.contains("skipped")), "{:?}", h.state().notice);
    open_queue(&mut h);
    click(&mut h, super::generate::CONTINUE);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(h.state().run_confirm.as_ref().unwrap().nodes(), [N, LAYERS, FLIP], "exactly the cards that failed or waited");
    assert_eq!(mock.requests().len(), 1, "nothing is sent until the price is accepted");
    // The one between has a result again, whoever made it: it still runs between the other two.
    click(&mut h, "Cancel");
    h.state_mut().runs.as_mut().unwrap().made_live(C, LAYERS);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.failure(C, LAYERS).is_none()));
    click(&mut h, super::generate::CONTINUE);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(h.state().run_confirm.as_ref().unwrap().nodes(), [N, LAYERS, FLIP]);
}

#[test]
fn the_queue_cancels_every_job_and_says_what_may_still_be_billed() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mock = image(slow);
    let mut h = scene(making(mock.clone()));
    press(&mut h, Role::Button, "More variations");
    press(&mut h, Role::Button, "More variations");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().filter(|view| view.sent).count() == 3));
    open_queue(&mut h);
    h.get_by_label("3 are already running and may still be billed.");
    shoot(&mut h, "queue-cancel-all.png");
    click(&mut h, "Cancel all 3 jobs");
    frames_until(&mut h, idle);
    assert_eq!(mock.cancelled().len(), 3, "each was asked to stop at the provider");
    assert_eq!(h.query_all_by_label("Cancelled after it was sent (cost unresolved)").count(), 3);
}

/// A job already asked to stop may still be billed: leaving it out of the count read as if nothing
/// could be.
#[test]
fn the_queue_still_counts_a_sent_job_that_is_already_stopping() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    slow.fail = Some(MockFailure::Cancel(nodecraft_providers::ErrorKind::UnsupportedInput));
    let mut h = scene(making(image(slow)));
    press(&mut h, Role::Button, "More variations");
    press(&mut h, Role::Button, "More variations");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().filter(|view| view.sent).count() == 3));
    let first = h.state().runs.as_ref().unwrap().jobs()[0].key;
    h.state_mut().runs.as_mut().unwrap().cancel(first).unwrap();
    open_queue(&mut h);
    h.get_by_label("Cancel all 2 jobs");
    h.get_by_label("2 are already running and may still be billed. 1 more is already stopping and may still be billed.");
    shoot(&mut h, "queue-one-stopping.png");

    // The others not sent yet: what is said is about them, and the one stopping is still named.
    let mut jobs = h.state().runs.as_ref().unwrap().jobs().to_vec();
    for view in jobs.iter_mut().filter(|view| view.key != first) {
        view.state = nodecraft_engine::run_jobs::JobState::Queued;
        view.sent = false;
    }
    let (text, billed) = super::queue_panel::may_be_billed(&jobs);
    assert_eq!(text, "None of these has been sent yet. 1 more is already stopping and may still be billed");
    assert!(billed);
    // One that ended was charged or not; only its row says so.
    for view in jobs.iter_mut().filter(|view| view.key == first) {
        view.state = nodecraft_engine::run_jobs::JobState::Done;
    }
    assert_eq!(super::queue_panel::may_be_billed(&jobs), ("None of these has been sent yet".to_owned(), false));
    // Every form of the note under "Cancel all" is whole sentences.
    for (behind, unsent) in [
        ((0, false), ""),
        ((0, true), " Their next steps won't be sent."),
        ((1, true), " 1 waiting card won't be sent."),
        ((3, true), " 3 waiting cards won't be sent."),
    ] {
        assert_eq!(super::queue_panel::cancel_note(&jobs, behind), (format!("None of these has been sent yet.{unsent}"), false));
    }
    // Nothing left to ask: "none" would read as if nothing could be billed.
    jobs.retain(|view| view.key == first);
    jobs.iter_mut().for_each(|view| view.state = nodecraft_engine::run_jobs::JobState::Queued);
    assert_eq!(super::queue_panel::may_be_billed(&jobs), ("1 is already stopping and may still be billed".to_owned(), true));
}

/// A provider that refuses every cancel and keeps its jobs running until it is let go.
#[derive(Clone)]
struct Stubborn {
    /// Takes every cancel instead, but its jobs go on, and it fails to say so when asked next.
    agrees: bool,
    mock: MockProvider,
    go: Arc<std::sync::atomic::AtomicBool>,
    /// Refuses whatever is sent from now on.
    fails: Arc<std::sync::atomic::AtomicBool>,
    asked: Arc<AtomicUsize>,
}
impl nodecraft_providers::Provider for Stubborn {
    fn id(&self) -> &str {
        "mock"
    }
    fn submit<'a>(
        &'a self,
        job: &'a nodecraft_providers::ProviderJob,
    ) -> nodecraft_providers::BoxFuture<'a, Result<nodecraft_providers::Submission, nodecraft_providers::ProviderError>> {
        if self.fails.load(Ordering::SeqCst) {
            return Box::pin(async { Err(nodecraft_providers::ProviderError::new(nodecraft_providers::ErrorKind::UnsupportedInput, "not this one")) });
        }
        self.mock.submit(job)
    }
    fn poll<'a>(
        &'a self,
        handle: &'a nodecraft_providers::JobHandle,
    ) -> nodecraft_providers::BoxFuture<'a, Result<nodecraft_providers::JobProgress, nodecraft_providers::ProviderError>> {
        if self.go.load(Ordering::SeqCst) {
            return self.mock.poll(handle);
        }
        if self.agrees && self.asked.swap(0, Ordering::SeqCst) > 0 {
            return Box::pin(async { Err(nodecraft_providers::ProviderError::new(nodecraft_providers::ErrorKind::Network, "no answer")) });
        }
        Box::pin(async { Ok(nodecraft_providers::JobProgress::Running { fraction: None, message: None, partial: None }) })
    }
    fn cancel<'a>(&'a self, _: &'a nodecraft_providers::JobHandle) -> nodecraft_providers::BoxFuture<'a, Result<(), nodecraft_providers::ProviderError>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.agrees {
            return Box::pin(async { Ok(()) });
        }
        Box::pin(async { Err(nodecraft_providers::ProviderError::new(nodecraft_providers::ErrorKind::UnsupportedInput, "it can't be stopped")) })
    }
    fn poll_interval_ms(&self, _: &nodecraft_providers::JobProgress) -> u64 {
        2
    }
}

/// The paid card that takes N's image.
const EDITED: NodeId = NodeId::from_bytes([96; 16]);

/// N running at the provider `make` builds, with the paid card EDITED waiting for its image.
fn chain_asked(make: Make) -> Harness<'static, NodeCraftApp> {
    let catalog = format!(
        "{MOCK_IMAGE}{}",
        r#"
[[model]]
id = "mock-edit"
provider = "mock"
provider_model = "mock-image"
label = "Mock edit"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.04 USD" }
[[model.modes]]
id = "image-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }, { role = "image", modality = "image", min = 1, max = 1 }]
"#
    );
    let mut h = scene_in(&catalog, "mock-square", make, |project, kinds| {
        let values = [("model".into(), Value::Text("mock-edit".into())), ("prompt".into(), Value::Text("Make it blue".into()))].into();
        let mut node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(EDITED, Default::default(), &values).unwrap();
        node.pos = nodecraft_graph::Position { x: 620.0, y: 120.0 };
        let image = |port: &&nodecraft_graph::Port| port.port_type.modality == nodecraft_types::Modality::Image;
        let to = node.inputs.iter().find(image).unwrap().name.clone();
        let from = project.canvases()[&C].nodes()[&N].outputs[0].name.clone();
        Change::AddNode { canvas: C, node }.apply(project).unwrap();
        let edge = nodecraft_graph::Edge {
            id: EdgeId::from_bytes([95; 16]),
            from: nodecraft_graph::Endpoint { node: N, port: from },
            to: nodecraft_graph::Endpoint { node: EDITED, port: to },
            order: 0,
        };
        Change::Connect { canvas: C, edge }.apply(project).unwrap();
    });
    h.state_mut().request_runs(vec![N, EDITED], super::generate::RunKind::Generate).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h
}

/// [`chain_asked`], started.
fn chain_running(make: Make) -> Harness<'static, NodeCraftApp> {
    let mut h = chain_asked(make);
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|view| view.sent)));
    h
}

fn stubborn() -> Stubborn {
    let mut model = MockModel::new(MockOutput::Image);
    // Not done as soon as it is sent.
    model.polls = 1;
    Stubborn { agrees: false, mock: image(model), go: Arc::default(), fails: Arc::default(), asked: Arc::default() }
}

/// Only one job is live, but a paid card waits behind it: Cancel all is there, also once the job's
/// own cancel was refused, and keeps the waiting card from being sent.
#[test]
fn cancel_all_is_offered_while_a_paid_card_waits_behind_one_job() {
    let provider = stubborn();
    let made = provider.clone();
    let mut h = chain_running(Box::new(move |_, _| Ok(Arc::new(made.clone()))));
    open_queue(&mut h);
    shoot(&mut h, "queue-one-live-one-waiting.png");
    h.get_by_label("1 is already running and may still be billed. 1 waiting card won't be sent.");
    click(&mut h, "Cancel all");
    frames_until(&mut h, |app| {
        provider.asked.load(Ordering::SeqCst) == 1 && app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|view| view.cancel_refused))
    });
    assert!(h.query_by_label("Cancel all").is_none(), "nothing is left to stop");
    provider.go.store(true, Ordering::SeqCst);
    frames_until(&mut h, idle);
    assert_eq!(provider.mock.requests().len(), 1, "the waiting card was never sent");
    assert_eq!(node(h.state()).history.len(), 1, "the result that couldn't be stopped is kept");
    // The queue and the card say what became of the other one, and nothing calls it a failure.
    h.get_by_label("Stopped before it was sent");
    h.get_by_label("Not charged");
    assert!(h.query_by_label_contains("ailed").is_none() && h.query_by_label("Local").is_none());
    h.get_by_label("Stopped");
    // Running it again works, and the card stops saying so.
    h.state_mut().queue_open = false;
    h.state_mut().request_runs(vec![EDITED], super::generate::RunKind::Generate).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !app.session.document().canvases()[&C].nodes()[&EDITED].history.is_empty());
    h.run();
    assert_eq!(provider.mock.requests().len(), 2);
    assert!(h.query_by_label("Stopped").is_none());
}

/// The provider took the cancel and the job goes on for now: neither the queue nor the card says
/// that it was refused.
#[test]
fn a_job_that_is_slow_to_stop_says_it_was_asked_to() {
    let provider = Stubborn { agrees: true, ..stubborn() };
    let made = provider.clone();
    let mut h = chain_running(Box::new(move |_, _| Ok(Arc::new(made.clone()))));
    open_queue(&mut h);
    click(&mut h, "Cancel all");
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|view| view.stopping)));
    assert_eq!(h.query_all_by_label("Asked to stop; still running (may be billed)").count(), 2, "in the queue and on its card");
    let status = h.state().runs.as_ref().and_then(|runs| runs.card_status(C, N));
    assert_eq!(status.as_deref(), Some("Cancelling…"));
    assert!(h.query_by_label_contains("efused").is_none());
    shoot(&mut h, "queue-slow-to-stop.png");
    provider.go.store(true, Ordering::SeqCst);
    frames_until(&mut h, idle);
    h.get_by_label("Finished before it could be cancelled");
    assert_eq!(node(h.state()).history.len(), 1, "the result it was billed for is kept");
}

/// Stopping the first card stops the one behind it; the queue offers both again as one run.
#[test]
fn a_stopped_card_can_be_continued_with_what_waited_for_it() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mock = image(slow);
    let mut h = chain_running(making(mock.clone()));
    press(&mut h, Role::Button, crate::card::states::STOP);
    frames_until(&mut h, idle);
    assert_eq!((mock.requests().len(), mock.cancelled().len()), (1, 1));
    assert_eq!(h.query_all_by_label("Stopped").count(), 2, "both cards say so");
    assert!(h.state().notice.is_none(), "a stop is no failure: {:?}", h.state().notice);
    open_queue(&mut h);
    shoot(&mut h, "queue-stopped-cards.png");
    // The longest row, in a small window: the panel stays in it and its rows scroll.
    h.set_size(Vec2::new(640.0, 400.0));
    h.run();
    h.run();
    super::panel_check::check_open_panels(&h, "the queue with a stopped card at 640x400");
    shoot(&mut h, "queue-stopped-cards-640x400.png");
    h.get_by_label("Stopped before it was sent");
    let panel = h.state().shell_frame().dock.unwrap();
    h.hover_at(panel.center());
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -600.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(30);
    let last = h.get_by_role_and_label(Role::Button, super::generate::CONTINUE).rect();
    assert!(Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 400.0)).contains_rect(last), "the last button can be reached: {last:?}");
    // The rows scroll above the panel's own button, which stays in sight.
    let clear = h.get_by_role_and_label(Role::Button, "Clear finished").rect();
    assert!(last.bottom() <= clear.top() && clear.bottom() <= 400.0, "{last:?} {clear:?}");
    shoot(&mut h, "queue-stopped-cards-640x400-scrolled.png");
    click(&mut h, super::generate::CONTINUE);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(h.state().run_confirm.as_ref().unwrap().nodes(), [N, EDITED]);
}

/// A result its provider cut short is paid for and held. Going on with the cards behind it must not
/// quietly pay for it again: not while it waits for a decision, nor once it was kept.
#[test]
fn a_held_result_is_not_paid_for_again_to_continue() {
    let short = || MockModel { cut_short: Some("the mock stopped before the end"), ..MockModel::new(MockOutput::Image) };
    let failed = |app: &NodeCraftApp| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, EDITED).is_some() && runs.held().len() == 1);
    let decide = |h: &mut Harness<'static, NodeCraftApp>, command: &str| {
        let id = h.state().runs.as_ref().unwrap().held()[0].id;
        h.state_mut().session.dispatch(command, &json!({"id": id})).unwrap();
        frames_until(h, |app| app.runs.as_ref().is_some_and(|runs| runs.held().is_empty()));
        h.run();
    };
    for (command, offered) in [("run.held_retry", false), ("run.held_discard", true)] {
        let mock = image(short());
        let mut h = chain_running(making(mock.clone()));
        frames_until(&mut h, failed);
        open_queue(&mut h);
        h.get_by_label("1 result isn't on its card");
        assert!(h.query_by_label(super::generate::CONTINUE).is_none(), "it waits for a decision");
        shoot(&mut h, "queue-held-cut-short.png");
        decide(&mut h, command);
        assert_eq!(node(h.state()).history.len(), usize::from(!offered), "{command}");
        assert_eq!(h.query_by_label(super::generate::CONTINUE).is_some(), offered, "{command}");
        assert_eq!(mock.requests().len(), 1, "nothing was sent again");
    }
}

/// Two paid cards failed and a third waits for both. One was refused, the other was taken and may
/// have been charged: that one is only sent again from its own row.
#[test]
fn continuing_never_sends_another_card_that_may_have_been_charged() {
    const OTHER: NodeId = NodeId::from_bytes([97; 16]);
    const LAYERS: NodeId = NodeId::from_bytes([98; 16]);
    let model = |fail| MockModel { polls: 1, fail: Some(fail), ..MockModel::new(MockOutput::Image) };
    let mock = MockProvider::new(
        "mock",
        [
            ("mock-image".to_owned(), model(MockFailure::Job(nodecraft_providers::ErrorKind::JobFailed))),
            ("mock-other".to_owned(), model(MockFailure::Submit(nodecraft_providers::ErrorKind::Auth))),
        ],
    );
    let first = MOCK_IMAGE.trim_start().split("\n[[model]]").next().unwrap();
    let catalog = format!("{MOCK_IMAGE}\n{}", first.replace("mock-image", "mock-other").replace("mock-square", "mock-other"));
    let mut h = scene_in(&catalog, "mock-square", making(mock.clone()), |project, kinds| {
        let values = [("model".into(), Value::Text("mock-other".into())), ("prompt".into(), Value::Text("An owl".into()))].into();
        let mut other = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(OTHER, Default::default(), &values).unwrap();
        other.pos = nodecraft_graph::Position { x: 120.0, y: 900.0 };
        Change::AddNode { canvas: C, node: other }.apply(project).unwrap();
        let mut layers = kinds.get(nodecraft_nodes::layers::ID).unwrap().instantiate_instance(LAYERS, Default::default(), &Default::default()).unwrap();
        layers.pos = nodecraft_graph::Position { x: 620.0, y: 120.0 };
        Change::AddNode { canvas: C, node: layers }.apply(project).unwrap();
        for (order, from) in [N, OTHER].into_iter().enumerate() {
            let port = project.canvases()[&C].nodes()[&from].outputs[0].name.clone();
            let edge = nodecraft_graph::Edge {
                id: EdgeId::from_bytes([80 + order as u8; 16]),
                from: nodecraft_graph::Endpoint { node: from, port },
                to: nodecraft_graph::Endpoint { node: LAYERS, port: nodecraft_nodes::layers::INPUT.into() },
                order: order as u32,
            };
            Change::Connect { canvas: C, edge }.apply(project).unwrap();
        }
    });
    h.state_mut().request_runs(vec![N, OTHER, LAYERS], super::generate::RunKind::Generate).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    let failed = |app: &NodeCraftApp, node| app.runs.as_ref().is_some_and(|runs| runs.failure(C, node).is_some());
    frames_until(&mut h, |app| idle(app) && [N, OTHER, LAYERS].into_iter().all(|node| failed(app, node)));
    let runs = h.state().runs.as_ref().unwrap();
    assert!(runs.card(C, N).maybe_charged && !runs.card(C, OTHER).maybe_charged);
    open_queue(&mut h);
    assert_eq!(h.query_all_by_label(super::generate::CONTINUE).count(), 1, "from the charged card's own row only");
    click(&mut h, super::generate::CONTINUE);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(h.state().run_confirm.as_ref().unwrap().nodes(), [N, OTHER, LAYERS]);
    assert_eq!(mock.requests().len(), 2, "nothing is sent until the price is accepted");
}

/// Three jobs, one already stopping, in the smallest window the desktop app has: the panel and all
/// it says fit, whatever has to wrap or scroll.
#[test]
fn the_queue_fits_the_smallest_window() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    slow.fail = Some(MockFailure::Cancel(nodecraft_providers::ErrorKind::UnsupportedInput));
    let mut h = scene(making(image(slow)));
    press(&mut h, Role::Button, "More variations");
    press(&mut h, Role::Button, "More variations");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().filter(|view| view.sent).count() == 3));
    let first = h.state().runs.as_ref().unwrap().jobs()[0].key;
    h.state_mut().runs.as_mut().unwrap().cancel(first).unwrap();
    let screen = Vec2::new(640.0, 400.0);
    h.set_size(screen);
    h.state_mut().queue_open = true;
    for _ in 0..4 {
        h.step();
    }
    super::panel_check::check_open_panels(&h, "the queue at 640x400");
    let window = Rect::from_min_size(Pos2::ZERO, screen);
    let billed = h.get_by_label("2 are already running and may still be billed. 1 more is already stopping and may still be billed.").rect();
    let cancel = h.get_by_label("Cancel all 2 jobs").rect();
    let close = h.get_by_label("Close window").rect();
    for (what, rect) in [("the billing line", billed), ("Cancel all", cancel), ("the close button", close)] {
        assert!(window.contains_rect(rect), "{what} leaves the window: {rect:?}");
    }
    shoot(&mut h, "queue-640x400.png");
}

/// Saves what is drawn, for a person to look at, when `NODECRAFT_RUNS_TEST_SHOTS` names a folder.
fn shoot(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    if let Some(dir) = std::env::var_os("NODECRAFT_RUNS_TEST_SHOTS").map(std::path::PathBuf::from) {
        h.render().unwrap().save(dir.join(name)).unwrap();
    }
}

/// Zoomed out, that a card failed and that its old result is out of date are two signs side by side,
/// each big enough to press.
#[test]
fn a_failure_stands_beside_the_badge_of_a_zoomed_out_card() {
    let provider = stubborn();
    provider.go.store(true, Ordering::SeqCst);
    let made = provider.clone();
    let mut h = scene(Box::new(move |_, _| Ok(Arc::new(made.clone()))));
    generated(&mut h);
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text("A blue square".into())})).unwrap();
    provider.fails.store(true, Ordering::SeqCst);
    h.state_mut().request_runs(vec![N], super::generate::RunKind::Generate).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    for badge in ["Stale result: refresh", "Inputs can't be checked"] {
        for zoom in [0.3, 0.35, 0.4, 0.45, 0.5, 0.54] {
            h.state_mut().view.zoom = zoom;
            h.run();
            if badge != "Stale result: refresh" {
                let badges = h.state_mut().stale_badges.as_mut().unwrap();
                badges.nodes.clear();
                badges.unchecked = Some((N, "It can't be checked".into()));
                h.run();
            }
            let card = h.state().view.rect_to_screen(h.state().viewport.min, *h.state().painted.get(&N).unwrap());
            let failed = h.get_by_role_and_label(Role::Link, "Show details").rect();
            let other = h.get_by_label(badge).rect();
            for place in [failed, other] {
                assert!(place.width() >= 23.9 && place.height() >= 23.9, "{place:?} at {zoom}");
                assert!(card.expand(1.0).contains_rect(place), "{place:?} leaves {card:?} at {zoom}");
            }
            assert!(!failed.shrink(0.1).intersects(other), "{failed:?} runs under {badge} at {zoom}: {other:?}");
        }
    }
    shoot(&mut h, "failed-and-stale-zoomed-out.png");
}

#[test]
fn a_running_card_has_a_button_that_stops_it() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mock = image(slow);
    let mut h = scene(making(mock.clone()));
    assert!(h.query_by_label(crate::card::states::STOP).is_none(), "nothing runs yet");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.card_status(C, N).is_some_and(|s| s.starts_with("Generating "))));
    press(&mut h, Role::Button, crate::card::states::STOP);
    frames_until(&mut h, idle);
    assert_eq!(mock.cancelled().len(), 1);
    assert!(h.query_by_label(crate::card::states::STOP).is_none());
    h.get_by_label("Stopped");
    assert!(h.query_by_label_contains("failed").is_none());
}

#[test]
fn a_result_cut_short_waits_in_the_queue_and_says_why() {
    // As long as the real reason, which must not push the buttons out of the window.
    let reason = "the speech stops before the text ends: OpenAI reached the most it speaks in one go; split the text into shorter ones";
    let mut h = scene(making(image(MockModel { cut_short: Some(reason), ..MockModel::new(MockOutput::Image) })));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.held().len() == 1));
    assert!(node(h.state()).history.is_empty(), "half a result doesn't pass for a whole one");
    open_queue(&mut h);
    h.get_by_label("1 result isn't on its card");
    h.run();
    h.get_by_label(&crate::palette::sentence(reason));
    h.get_by_label("Paid for, not on its card yet");
    // "Retry", on the failed job below, runs the card again and pays again: keeping what was made is
    // called something else. The card behind the panel offers the first one too.
    let panel = egui::AreaState::load(&h.ctx, egui::Id::new("nodecraft.queue")).unwrap().rect();
    for button in ["Keep result", "Put on canvas", "Discard"] {
        let there: Vec<_> = h.get_all_by_role_and_label(Role::Button, button).map(|button| button.rect()).filter(|rect| panel.contains_rect(*rect)).collect();
        let [rect] = there.as_slice() else { panic!("one {button} in the queue: {there:?}") };
        assert!(h.ctx.content_rect().contains_rect(*rect), "{button} stays in the window");
    }
    shot(&mut h, "speech-cut-short-held");
    // It is the result that says so, not another job of its card that happens to be listed.
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| jobs.iter_mut().for_each(|job| job.priced = false));
    h.run();
    h.get_by_label("Paid for, not on its card yet");
    // A free one isn't said to be paid for.
    let paid = |h: &mut Harness<'static, NodeCraftApp>, paid| {
        h.state_mut().runs.as_mut().unwrap().test_edit_held(|held| held.iter_mut().for_each(|view| view.paid = paid));
        h.run();
    };
    paid(&mut h, false);
    h.get_by_label("Made, not on its card yet");
    assert!(h.query_by_label("Paid for, not on its card yet").is_none());
    // So many that nothing more runs: said of what is really held back, and only paid ones are called that.
    for (free, heading) in [
        (0, "16 paid results need a decision before anything else that costs something runs"),
        (1, "16 results need a decision before anything else that costs something runs"),
        (16, "16 results need a decision before anything else runs"),
    ] {
        h.state_mut().runs.as_mut().unwrap().test_edit_held(|held| {
            let one = held[0].clone();
            *held = (0..16).map(|at| nodecraft_engine::run_host::HeldView { id: u64::MAX - at, paid: at >= free, ..one.clone() }).collect();
        });
        h.run();
        h.get_by_label(heading);
    }
    h.state_mut().runs.as_mut().unwrap().refresh_held();
    h.run();
    // The result still knows that it cost something once its job has left the list.
    press(&mut h, Role::Button, "Clear finished");
    h.get_by_label("Paid for, not on its card yet");
}

#[test]
fn a_provider_without_its_key_says_what_to_do_and_asks_again_next_time() {
    let asked = Arc::new(Mutex::new(0u32));
    let count = asked.clone();
    let mut h = scene(Box::new(move |_, _| {
        *count.lock().unwrap() += 1;
        Err(Readiness::NeedsKey { account: "mock".into() })
    }));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("mock needs an API key before this can run");
    assert!(h.state().notice.is_none(), "{:?}", h.state().notice);
    assert!(h.query_by_role_and_label(Role::Button, "Generate now").is_none(), "nothing is started for a provider that can't run");
    click(&mut h, "Cancel");
    // The person adds the key; the next Generate reads it again rather than remembering the miss.
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(*asked.lock().unwrap(), 2);
    // The question opens the panel on the account that needs the key.
    click(&mut h, "Add a key for mock");
    assert!(h.state().keys.open && h.state().run_confirm.is_none());
    assert_eq!(h.state().keys.typed_account(), "mock");
}

/// What isn't put right by a key or a server is said in a notice, with nowhere to go.
#[test]
fn a_provider_that_fails_for_another_reason_says_so_in_a_notice() {
    let mut h = scene(Box::new(|_, _| Err(Readiness::Failed("the keychain is locked".into()))));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.notice.as_deref().is_some_and(|text| text != super::runs::SETTING_UP));
    h.run_steps(2);
    assert_eq!(h.state().notice.as_deref(), Some("mock can't be used: the keychain is locked"));
    assert!(h.state().run_confirm.is_none());
    assert!(h.query_by_label("Open API keys").is_none() && h.query_by_label("Open ComfyUI").is_none(), "nowhere useful to go");
}

/// A maker that answers once per message on the returned gate, counting what it built.
fn gated(mock: MockProvider) -> (Make, std::sync::mpsc::Sender<()>, Arc<Mutex<u32>>) {
    let (open, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let built = Arc::new(Mutex::new(0u32));
    let count = built.clone();
    let inner = making(mock);
    let make: Make = Box::new(move |adapter, settings| {
        let _ = gate.lock().unwrap().recv();
        *count.lock().unwrap() += 1;
        inner(adapter, settings)
    });
    (make, open, built)
}

const OLD_KEY: &str = "fixture-old-not-a-real-key";
const NEW_KEY: &str = "fixture-new-not-a-real-key";

type KeyReads = Arc<Mutex<Vec<Option<bool>>>>;

/// A refusing keychain/origin store: reads still work and rejected writes never change the key.
struct RejectWrites {
    inner: Arc<MemoryStore>,
    attempts: Arc<AtomicUsize>,
}

impl SecretStore for RejectWrites {
    fn get(&self, account: &Account) -> Result<Option<Secret>, SecretError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        self.inner.get(account)
    }

    fn set(&self, _: &Account, _: &Secret) -> Result<(), SecretError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        Err(SecretError::Denied("allow NodeCraft access to the key store".into()))
    }

    fn delete(&self, _: &Account) -> Result<bool, SecretError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        Err(SecretError::Denied("allow NodeCraft access to the key store".into()))
    }
}

fn key_scene() -> (Harness<'static, NodeCraftApp>, KeyReads) {
    key_scene_with_store(false).0
}

fn key_scene_with_store(reject: bool) -> ((Harness<'static, NodeCraftApp>, KeyReads), Arc<AtomicUsize>) {
    let store = Arc::new(MemoryStore::default());
    store.set(&Account::new("mock").unwrap(), &Secret::new(OLD_KEY).unwrap()).unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let worker_store: Arc<dyn SecretStore> =
        if reject { Arc::new(RejectWrites { inner: Arc::clone(&store), attempts: Arc::clone(&attempts) }) } else { store.clone() };
    let reads = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&reads);
    let maker_store = Arc::clone(&store);
    let make: Make = Box::new(move |_, _| {
        let key = maker_store.get(&Account::new("mock").unwrap()).map_err(|e| Readiness::NotSetUp(e.to_string()))?;
        observed.lock().unwrap().push(key.as_ref().map(|key| key.expose() == NEW_KEY));
        match key {
            Some(_) => Ok(Arc::new(image(MockModel::new(MockOutput::Image)))),
            None => Err(Readiness::NeedsKey { account: "mock".into() }),
        }
    });
    let h = scene_on_with_keys(
        MOCK_IMAGE,
        "mock-square",
        |services| Runs::with_maker(services, make),
        |_, _| {},
        move |services| {
            let (worker, results) = KeyWorker::spawn(worker_store).unwrap();
            register_key_worker(services, worker).unwrap();
            (Some(results), None)
        },
    );
    ((h, reads), attempts)
}

#[test]
fn a_session_dispatched_key_set_rebuilds_the_next_run_with_the_new_key() {
    let (mut h, reads) = key_scene();
    generated(&mut h);
    assert_eq!(*reads.lock().unwrap(), [Some(false)]);
    let response = h.state_mut().session.dispatch("keys.set", &json!({"account": "mock", "key": NEW_KEY})).unwrap();
    assert!(response.get("pending").is_some());
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| !runs.has_cached_adapters()));
    wait_for_generate(&mut h);
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(*reads.lock().unwrap(), [Some(false), Some(true)]);
}

#[test]
fn a_session_dispatched_key_remove_cannot_reuse_the_old_adapter() {
    let (mut h, reads) = key_scene();
    generated(&mut h);
    let response = h.state_mut().session.dispatch("keys.remove", &json!({"account": "mock"})).unwrap();
    assert!(response.get("pending").is_some());
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| !runs.has_cached_adapters()));
    wait_for_generate(&mut h);
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(*reads.lock().unwrap(), [Some(false), None]);
    h.get_by_label("mock needs an API key before this can run");
    assert!(h.query_by_label_contains("Generate for").is_none(), "nothing to accept");
}

fn failed_native_write_preserves_adapter(command: &str, params: serde_json::Value) {
    let ((mut h, reads), attempts) = key_scene_with_store(true);
    generated(&mut h);
    assert_eq!(*reads.lock().unwrap(), [Some(false)]);
    assert!(h.state_mut().session.dispatch(command, &params).unwrap().get("pending").is_some());
    // FIFO status completes after the failed write; observing its store read guarantees the
    // prior outcome has reached tick_keys without relying on thread scheduling or a delay.
    h.state_mut().session.dispatch("keys.status", &json!({"account": "mock"})).unwrap();
    frames_until(&mut h, |_| attempts.load(Ordering::SeqCst) >= 2);
    h.run();
    assert!(h.state().runs.as_ref().unwrap().has_cached_adapters(), "{command} failed");
    wait_for_generate(&mut h);
    press(&mut h, Role::Button, "Generate");
    assert!(
        h.state().run_confirm.is_some() || h.state().notice.as_deref() == Some(super::runs::SETTING_UP),
        "{command}: Generate press was not delivered; notice: {:?}",
        h.state().notice
    );
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(*reads.lock().unwrap(), [Some(false)], "{command} must reuse the old adapter");
}

#[test]
fn failed_native_key_set_preserves_the_cached_adapter() {
    failed_native_write_preserves_adapter("keys.set", json!({"account": "mock", "key": NEW_KEY}));
}

#[test]
fn failed_native_key_remove_preserves_the_cached_adapter() {
    failed_native_write_preserves_adapter("keys.remove", json!({"account": "mock"}));
}

fn browser_key_scene(reject: bool) -> ((Harness<'static, NodeCraftApp>, KeyReads), Arc<AtomicUsize>) {
    let store = Arc::new(MemoryStore::default());
    store.set(&Account::new("mock").unwrap(), &Secret::new(OLD_KEY).unwrap()).unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let service_store: Arc<dyn SecretStore> =
        if reject { Arc::new(RejectWrites { inner: Arc::clone(&store), attempts: Arc::clone(&attempts) }) } else { store.clone() };
    let reads = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&reads);
    let maker_store = Arc::clone(&store);
    let make: Make = Box::new(move |_, _| {
        let key = maker_store.get(&Account::new("mock").unwrap()).unwrap();
        observed.lock().unwrap().push(key.as_ref().map(|key| key.expose() == NEW_KEY));
        match key {
            Some(_) => Ok(Arc::new(image(MockModel::new(MockOutput::Image)))),
            None => Err(Readiness::NeedsKey { account: "mock".into() }),
        }
    });
    let changed = Arc::new(key_changes::KeyChanges::default());
    let observed_changes = Arc::clone(&changed);
    let h = scene_on_with_keys(
        MOCK_IMAGE,
        "mock-square",
        |services| Runs::with_inline_maker(services, make),
        |_, _| {},
        move |services| {
            register_key_service(services, Arc::new(key_changes::ObservedStore::new(service_store, Arc::clone(&observed_changes)))).unwrap();
            (None, Some(observed_changes))
        },
    );
    ((h, reads), attempts)
}

#[test]
fn a_synchronous_key_service_change_outside_the_panel_forgets_browser_adapters() {
    let ((mut h, reads), _) = browser_key_scene(false);
    generated(&mut h);
    assert_eq!(*reads.lock().unwrap(), [Some(false)]);
    h.state_mut().session.dispatch("keys.status", &json!({"account": "mock"})).unwrap();
    h.run();
    assert!(h.state().runs.as_ref().unwrap().has_cached_adapters(), "checking a key changes no adapter");
    h.state_mut().session.dispatch("keys.set", &json!({"account": "mock", "key": NEW_KEY})).unwrap();
    h.run();
    assert!(!h.state().runs.as_ref().unwrap().has_cached_adapters());
    wait_for_generate(&mut h);
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(*reads.lock().unwrap(), [Some(false), Some(true)]);
    h.state_mut().run_confirm = None;
    h.state_mut().session.dispatch("keys.remove", &json!({"account": "mock"})).unwrap();
    h.run();
    wait_for_generate(&mut h);
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("mock needs an API key before this can run");
    assert_eq!(*reads.lock().unwrap(), [Some(false), Some(true), None]);
}

fn failed_browser_style_write_preserves_adapter(command: &str, params: serde_json::Value, delayed_hit: bool) {
    let ((mut h, reads), attempts) = browser_key_scene(true);
    generated(&mut h);
    assert_eq!(*reads.lock().unwrap(), [Some(false)]);
    // Test-only mutation fixture: for several frames after the failed key result, cover
    // precisely the real pointer target with an egui foreground layer. AccessKit still
    // reports the same enabled button bounds, but a pointer press cannot reach it.
    if delayed_hit {
        let cover = h.get_by_role_and_label(Role::Button, "Generate").rect();
        let remaining = Arc::new(AtomicUsize::new(0));
        let draw_cover = Arc::clone(&remaining);
        h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).with_max_steps(120).build_ui_state(
            move |ui, app: &mut NodeCraftApp| {
                app.tick_keys(ui.ctx());
                app.show(ui);
                if draw_cover.load(Ordering::SeqCst) > 0 {
                    draw_cover.fetch_sub(1, Ordering::SeqCst);
                    egui::Area::new(egui::Id::new("test-only-block-generate-hit")).order(egui::Order::Foreground).fixed_pos(cover.min - Vec2::splat(5.0)).show(
                        ui.ctx(),
                        |ui| {
                            ui.allocate_exact_size(cover.size() + Vec2::splat(10.0), egui::Sense::click());
                        },
                    );
                }
            },
            h.into_state(),
        );
        remaining.store(12, Ordering::SeqCst);
    }
    assert!(h.state_mut().session.dispatch(command, &params).is_err(), "{command} must fail");
    assert_eq!(attempts.load(Ordering::SeqCst), 1, "{command} reached the rejecting browser store");
    h.run();
    assert!(h.state().runs.as_ref().unwrap().has_cached_adapters(), "{command} failed");
    wait_for_generate(&mut h);
    press(&mut h, Role::Button, "Generate");
    assert!(
        h.state().run_confirm.is_some() || h.state().notice.as_deref() == Some(super::runs::SETTING_UP),
        "{command}: Generate press was not delivered; notice: {:?}",
        h.state().notice
    );
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(*reads.lock().unwrap(), [Some(false)], "{command} must reuse the old adapter");
}

#[test]
fn failed_key_set_waits_for_a_covered_generate_hit_target() {
    failed_browser_style_write_preserves_adapter("keys.set", json!({"account": "mock", "key": NEW_KEY}), true);
}

#[test]
fn failed_key_remove_waits_for_a_covered_generate_hit_target() {
    failed_browser_style_write_preserves_adapter("keys.remove", json!({"account": "mock"}), true);
}

#[test]
fn failed_browser_style_key_set_preserves_the_cached_adapter() {
    failed_browser_style_write_preserves_adapter("keys.set", json!({"account": "mock", "key": NEW_KEY}), false);
}

#[test]
fn failed_browser_style_key_remove_preserves_the_cached_adapter() {
    failed_browser_style_write_preserves_adapter("keys.remove", json!({"account": "mock"}), false);
}

#[test]
fn a_key_change_while_the_provider_is_set_up_builds_it_again_with_the_new_key() {
    let (make, open, built) = gated(image(MockModel::new(MockOutput::Image)));
    let mut h = scene(make);
    press(&mut h, Role::Button, "Generate");
    assert_eq!(h.state().notice.as_deref(), Some(super::runs::SETTING_UP));
    // The key is replaced while the first build is still reading the old one.
    let app = h.state_mut();
    app.runs.as_mut().unwrap().forget_adapters(&mut app.session).unwrap();
    open.send(()).unwrap();
    frames_until(&mut h, |_| *built.lock().unwrap() == 1);
    // Time for the stale answer to arrive and be dropped.
    std::thread::sleep(Duration::from_millis(200));
    frames_until(&mut h, |_| true);
    assert!(h.state().run_confirm.is_none(), "an adapter built with the old key is not used");
    open.send(()).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(*built.lock().unwrap(), 2);
    assert_eq!(h.state().notice, None);
}

#[test]
fn a_server_change_while_the_provider_is_set_up_builds_it_for_the_new_server() {
    let (open, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let servers = Arc::new(Mutex::new(Vec::new()));
    let seen = servers.clone();
    let inner = making(image(MockModel::new(MockOutput::Image)));
    let mut h = scene(Box::new(move |adapter, settings| {
        let _ = gate.lock().unwrap().recv();
        seen.lock().unwrap().push(settings.default_comfy().map(|server| server.url.clone()));
        inner(adapter, settings)
    }));
    press(&mut h, Role::Button, "Generate");
    let app = h.state_mut();
    let settings = nodecraft_engine::settings::ProviderSettings::with_comfyui("http://other:8188", "salt");
    app.runs.as_mut().unwrap().forget_comfy_server(&mut app.session, "other:8188", &settings).unwrap();
    open.send(()).unwrap();
    open.send(()).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(servers.lock().unwrap().last().cloned().flatten().as_deref(), Some("http://other:8188"), "the waiting card is built for the new server");
}

#[test]
fn leaving_the_canvas_while_its_provider_is_set_up_clears_the_waiting_notice() {
    let (make, open, _) = gated(image(MockModel::new(MockOutput::Image)));
    let mut h = scene(make);
    press(&mut h, Role::Button, "Generate");
    assert_eq!(h.state().notice.as_deref(), Some(super::runs::SETTING_UP));
    h.state_mut().canvas = CanvasId::from_bytes([94; 16]);
    open.send(()).unwrap();
    frames_until(&mut h, |app| app.notice.is_none());
    assert!(h.state().run_confirm.is_none(), "nothing is quoted for a card on another canvas");
}

const BADGE: &str = "Stale result: refresh";

fn refresh_accept(h: &mut Harness<'static, NodeCraftApp>) {
    let label = h.get_by_label_contains("Refresh for").accesskit_node().label().unwrap_or_default();
    press(h, Role::Button, &label);
}

/// Generates the card once and waits for its result.
fn generated(h: &mut Harness<'static, NodeCraftApp>) {
    wait_for_generate(h);
    press(h, Role::Button, "Generate");
    frames_until(h, |app| app.run_confirm.is_some());
    accept(h);
    frames_until(h, |app| idle(app) && !node(app).history.is_empty());
}

#[test]
fn an_edited_card_shows_a_stale_badge_and_refreshing_runs_it_again() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene(making(mock.clone()));
    generated(&mut h);
    assert!(h.query_by_label(BADGE).is_none(), "a fresh result has no badge");
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text("A blue square".into())})).unwrap();
    h.run();
    press(&mut h, Role::Button, BADGE);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert!(mock.requests().len() == 1, "the badge quotes; it starts nothing");
    h.get_by_role_and_label(Role::Dialog, "Refresh");
    refresh_accept(&mut h);
    frames_until(&mut h, |app| idle(app) && node(app).history.len() == 2);
    h.run();
    assert_eq!(mock.requests().len(), 2);
    assert!(h.query_by_label(BADGE).is_none(), "the refreshed result matches its inputs");
}

#[test]
fn a_model_change_marks_the_result_stale() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene(making(mock.clone()));
    generated(&mut h);
    h.run();
    assert!(h.query_by_label(BADGE).is_none());
    let session = &mut h.state_mut().session;
    let preview = session.dispatch("node.model_preview", &json!({"canvas": C, "nodes": [N], "model": "mock-round"})).unwrap();
    let revision = session.revision();
    session
        .dispatch(
            "node.set_model",
            &json!({"canvas": C, "nodes": [N], "model": "mock-round", "expected_revision": revision, "preview_binding": preview["binding"]}),
        )
        .unwrap();
    for _ in 0..3 {
        h.run();
    }
    assert!(h.query_by_label(BADGE).is_some(), "the result was made by the other model");
    assert_eq!(mock.requests().len(), 1, "marking stale runs nothing");
}

/// Wait for the actual clickable geometry, not for the viewer after a possibly missed press.
fn wait_for_expand(h: &mut Harness<'static, NodeCraftApp>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut previous = None;
    let mut rect_settled = false;
    let mut toolbar_live = false;
    for _ in 0..120 {
        h.step();
        let button = h.query_by_role_and_label(Role::Button, "Expand");
        let rect = button.as_ref().map(|button| button.rect());
        toolbar_live = button.is_some_and(|button| !button.accesskit_node().is_disabled());
        rect_settled = rect.is_some() && rect == previous;
        if rect_settled && toolbar_live {
            return;
        }
        previous = rect;
        assert!(Instant::now() < deadline, "Expand never settled: rect stable={rect_settled}, toolbar interactive={toolbar_live}");
    }
    panic!("Expand never settled: rect stable={rect_settled}, toolbar interactive={toolbar_live}");
}

#[test]
fn the_toolbar_expands_a_result_into_the_viewer() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene(making(mock));
    generated(&mut h);
    h.state_mut().selection.only(N);
    // Render one frame with the old toolbar rect, then move the canvas before the next
    // frame. The old press-after-one-frame shape reads that stale rect and misses.
    let shift_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pending_shift = shift_once.clone();
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).with_max_steps(120).build_ui_state(
        move |ui, app: &mut NodeCraftApp| {
            app.show(ui);
            if pending_shift.swap(false, std::sync::atomic::Ordering::SeqCst) {
                app.view.pan.x += 150.0;
            }
        },
        h.into_state(),
    );
    shift_once.store(true, std::sync::atomic::Ordering::SeqCst);
    wait_for_expand(&mut h);
    press(&mut h, Role::Button, "Expand");
    assert_eq!(h.state().viewer, Some(N));
    assert!(h.query_by_label("Image").is_some(), "the viewer window is open");
    h.run();
    crate::app::panel_check::check_open_panels(&h, "Image viewer");
    h.state_mut().selection.clear();
    let canvas = C;
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": canvas, "id": N})).unwrap();
    h.run();
    h.run();
    assert_eq!(h.state().viewer, None, "the viewer closes with its node");
}

#[test]
fn an_edited_upstream_text_marks_the_card_stale_and_refresh_runs_with_it() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene(making(mock.clone()));
    let text = NodeId::from_bytes([95; 16]);
    let session = &mut h.state_mut().session;
    session.dispatch("node.create", &json!({"canvas": C, "id": text, "kind": "source.text", "pos": {"x": -250.0, "y": 120.0}})).unwrap();
    session.dispatch("node.param_set", &json!({"canvas": C, "id": text, "name": "text", "value": Value::Text("A red square".into())})).unwrap();
    let edge = EdgeId::from_bytes([96; 16]);
    session
        .dispatch(
            "edge.connect",
            &json!({"canvas": C, "edge": {"id": edge, "from": {"node": text, "port": "out"}, "to": {"node": N, "port": "prompt"}, "order": 0}}),
        )
        .unwrap();
    h.run();
    generated(&mut h);
    assert!(h.query_by_label(BADGE).is_none());
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": C, "id": text, "name": "text", "value": Value::Text("A blue square".into())})).unwrap();
    h.run();
    press(&mut h, Role::Button, BADGE);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    refresh_accept(&mut h);
    frames_until(&mut h, |app| idle(app) && node(app).history.len() == 2);
    h.run();
    assert!(h.query_by_label(BADGE).is_none());
    let prompts: Vec<String> = mock.requests().iter().map(|request| format!("{request:?}")).collect();
    assert!(prompts.last().is_some_and(|last| last.contains("A blue square")), "{prompts:?}");
}

#[test]
fn a_running_card_offers_no_second_refresh() {
    // The first build answers at once; after the key is replaced, the next one never finishes.
    let built = Arc::new(Mutex::new(0u32));
    let count = built.clone();
    let mut h = scene(Box::new(move |_, _| {
        let mut count = count.lock().unwrap();
        *count += 1;
        let mut model = MockModel::new(MockOutput::Image);
        if *count > 1 {
            model.polls = u32::MAX;
        }
        Ok(Arc::new(image(model)))
    }));
    generated(&mut h);
    let app = h.state_mut();
    app.runs.as_mut().unwrap().forget_adapters(&mut app.session).unwrap();
    app.session.dispatch("node.param_set", &json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text("A blue square".into())})).unwrap();
    h.run();
    press(&mut h, Role::Button, BADGE);
    frames_until(&mut h, |app| app.run_confirm.is_some());
    refresh_accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.is_running(C, N)));
    assert!(h.query_by_label(BADGE).is_none(), "no second paid refresh while the first runs");
}

#[test]
fn a_refresh_needs_no_provider_for_an_upstream_card_with_a_current_result() {
    // A text card with an answer, on a provider this test never sets up, feeds the prompt.
    let writer = NodeId::from_bytes([97; 16]);
    let mut h = scene_with(making(image(MockModel::new(MockOutput::Image))), |project, kinds| {
        let mut node = kinds
            .get(nodecraft_nodes::generation::TEXT_KIND)
            .unwrap()
            .instantiate_instance(writer, Default::default(), &[("model".into(), Value::Text("other-writer".into()))].into())
            .unwrap();
        let answer = nodecraft_types::GenerationId::from_bytes([98; 16]);
        node.history.push(nodecraft_graph::Generation::new(answer, vec![Value::Text("A red square".into())]));
        node.active = Some(answer);
        Change::AddNode { canvas: C, node }.apply(project).unwrap();
        let edge = nodecraft_graph::Edge {
            id: EdgeId::from_bytes([99; 16]),
            from: Endpoint { node: writer, port: "out".into() },
            to: Endpoint { node: N, port: "prompt".into() },
            order: 0,
        };
        Change::Connect { canvas: C, edge }.apply(project).unwrap();
    });
    h.state_mut().request_run(N, super::generate::RunKind::Refresh).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some() || app.notice.as_deref().is_some_and(|n| n != super::runs::SETTING_UP));
    assert!(h.state().run_confirm.is_some(), "notice: {:?}", h.state().notice);
}

#[test]
#[ignore = "manual public-safe capture; RUNS409_RENDER_DIR"]
fn runs409_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("RUNS409_RENDER_DIR").unwrap());
    let render = |h: Harness<'static, NodeCraftApp>| {
        let mut h = Harness::builder().wgpu().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), h.into_state());
        crate::theme::apply(&h.ctx, crate::theme::ThemeKind::Dark);
        h.run();
        h
    };
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = scene(making(image(slow)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.is_running(C, N)));
    render(h).render().unwrap().save(dir.join("runs409-running.png")).unwrap();
    let mut refusing = MockModel::new(MockOutput::Image);
    refusing.fail = Some(MockFailure::Submit(nodecraft_providers::ErrorKind::UnsupportedInput));
    let mut h = scene(making(image(refusing)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    render(h).render().unwrap().save(dir.join("runs409-failed.png")).unwrap();
}

#[test]
#[ignore = "manual public-safe capture; STALE211_RENDER_DIR"]
fn stale211_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("STALE211_RENDER_DIR").unwrap());
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    generated(&mut h);
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text("A blue square".into())})).unwrap();
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "stale211-dark.png"), (crate::theme::ThemeKind::Light, "stale211-light.png")] {
        h.state_mut().theme = theme;
        let mut shot = Harness::builder().wgpu().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), h.into_state());
        crate::theme::apply(&shot.ctx, theme);
        shot.run();
        shot.render().unwrap().save(dir.join(name)).unwrap();
        h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), shot.into_state());
    }
}

// The queue panel (#82).

fn open_queue(h: &mut Harness<'static, NodeCraftApp>) {
    let label = h
        .query_all_by_label_contains("Queue")
        .find(|node| node.accesskit_node().role() == Role::Button)
        .and_then(|node| node.accesskit_node().label())
        .unwrap_or_default();
    press(h, Role::Button, &label);
    assert!(h.state().queue_open);
}

#[test]
fn the_top_right_buttons_do_not_open_search_under_them() {
    // The keys row was drawn over the search and tag buttons; a click opened search too and
    // focused an input that was not drawn yet.
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = scene(making(image(slow)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.card_status(C, N).is_some()));
    press(&mut h, Role::Button, "API keys");
    assert!(h.state().keys.open);
    open_queue(&mut h);
    assert!(!h.state().search.open && !h.state().tag_filter.open);
}

#[test]
fn the_queue_lists_a_running_job_and_cancelling_it_leaves_its_cost_unresolved() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mock = image(slow);
    let mut h = scene(making(mock.clone()));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.card_status(C, N).is_some_and(|s| s.starts_with("Generating "))));
    h.get_by_label("Queue (1)");
    open_queue(&mut h);
    h.get_by_label("mock · mock-image");
    assert!(h.query_by_label("Cancel all").is_none(), "one job with nothing behind it: its own row stops it");
    h.get_by_label("0.04 USD est.");
    press(&mut h, Role::Button, "Cancel");
    frames_until(&mut h, idle);
    h.get_by_label("Cancelled after it was sent (cost unresolved)");
    h.get_by_label("0.04 USD est.");
    assert!(!mock.cancelled().is_empty(), "the provider was asked to cancel");
    assert!(node(h.state()).history.is_empty());
    // A cancel is not a failure: the card says nothing went wrong, and no failure notice shows.
    assert!(h.query_by_label_contains("Run failed").is_none());
    assert!(h.state().runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_none()));
    assert!(!h.state().notice.as_deref().is_some_and(|notice| notice.contains("failed")), "{:?}", h.state().notice);
    h.get_by_role_and_label(Role::Button, "Queue");
    press(&mut h, Role::Button, "Clear finished");
    // The row goes, the charge nobody has settled doesn't.
    h.get_by_label("1 charge may have been billed");
    assert!(h.query_by_label("Finished").is_none() && h.query_by_label_contains("Nothing has run yet").is_none());
}

/// A bound isn't an estimate: it stays "up to" while the job runs, once it is stopped, and for
/// agents reading the same list.
#[test]
fn the_queue_says_up_to_for_a_price_that_is_a_bound() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let bound = MOCK_IMAGE.replace(r#"price = "0.04 USD" }"#, "price = \"0.04 USD\" }\nup_to = true");
    let mut h = scene_in(&bound, "mock-square", making(image(slow)), |_, _| {});
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.card_status(C, N).is_some_and(|s| s.starts_with("Generating "))));
    open_queue(&mut h);
    h.get_by_label("Up to 0.04 USD");
    let listed = h.state_mut().session.dispatch("run.jobs", &json!({})).unwrap();
    assert_eq!(listed["jobs"][0]["up_to"], true, "{listed}");
    press(&mut h, Role::Button, "Cancel");
    frames_until(&mut h, idle);
    h.get_by_label("Up to 0.04 USD");
    h.get_by_label("Cancelled after it was sent (cost unresolved)");
}

#[test]
fn a_finished_job_shows_done_next_to_its_recorded_image() {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    // Until its picture is read and its card has stopped saying that it is done: a frame counts as a
    // quarter of a second here, so one that waits for something is too long for a click.
    let deadline = Instant::now() + Duration::from_secs(20);
    while h.output().viewport_output.values().any(|view| view.repaint_delay < Duration::from_secs(5)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    open_queue(&mut h);
    h.get_by_label("Done");
    h.get_by_label("0.04 USD est.");
    assert!(node(h.state()).active.is_some(), "the result is on its card");
}

#[test]
fn a_failed_job_names_its_cause_and_retry_quotes_again_first() {
    let mut refusing = MockModel::new(MockOutput::Image);
    refusing.fail = Some(MockFailure::Submit(nodecraft_providers::ErrorKind::Auth));
    let mock = image(refusing);
    let mut h = scene(making(mock.clone()));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    h.get_by_label("Run failed: API key");
    open_queue(&mut h);
    // The answer doesn't prove that nothing was taken, so the spending log keeps the charge open.
    h.get_by_label("Failed: API key (cost unresolved)");
    assert_eq!(mock.requests().len(), 1);
    press(&mut h, Role::Button, "Retry");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(mock.requests().len(), 1, "a retry is quoted first; nothing is sent until it is accepted");
}

/// A card whose job failed the way a local video render does, with what its tool said.
fn failed_render() -> Harness<'static, NodeCraftApp> {
    let mut refusing = MockModel::new(MockOutput::Image);
    refusing.fail = Some(MockFailure::Submit(nodecraft_providers::ErrorKind::Auth));
    let mut h = scene(making(image(refusing)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| {
        for job in jobs {
            job.detail = Some("Error while decoding: Invalid data found when processing input".into());
        }
    });
    h.run();
    h
}

#[test]
fn a_failed_card_shows_its_details_in_the_queue() {
    let mut h = failed_render();
    assert!(!h.state().queue_open);
    let said = "Error while decoding: Invalid data found when processing input";
    assert!(h.query_by_label(said).is_none());
    // The link on the card opens the queue at the job, with what went wrong written out.
    press(&mut h, Role::Link, "Show details");
    assert!(h.state().queue_open);
    h.get_by_label("The video tool said:");
    h.get_by_label(said);
    // The window made room for it and is still all there.
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200.0, 850.0));
    let close = h.get_by_label("Close window").rect();
    assert!(screen.contains_rect(close), "{close:?}");
    // The queue's own link puts it away and brings it back.
    h.get_by_role_and_label(Role::Link, "Hide details").click();
    h.run();
    assert!(h.query_by_label(said).is_none());
    let in_queue = h.query_all_by_role_and_label(Role::Link, "Show details").count();
    assert_eq!(in_queue, 2, "one on the card, one in the queue");
}

/// What failed is readable in the title row whatever else stands there, and leads to its details at
/// every zoom that shows a sign.
#[test]
fn a_failed_cards_word_stays_readable_and_clear_of_the_badge() {
    let mut h = failed_render();
    for zoom in [1.0, 0.8, 0.7, 0.6, super::card::BODY_MIN_ZOOM, 0.54, 0.4, 0.3] {
        h.state_mut().view.zoom = zoom;
        h.run();
        let badges = h.state_mut().stale_badges.as_mut().unwrap();
        badges.nodes.clear();
        badges.unchecked = Some((N, "It can't be checked".into()));
        h.run();
        let link = h.get_by_role_and_label(Role::Link, "Show details").rect();
        let badge = h.get_by_label("Inputs can't be checked").rect();
        assert!(!link.shrink(0.1).intersects(badge), "the badge is over the link at {zoom}: {link:?} {badge:?}");
        assert!(link.height() >= 23.9, "{link:?} at {zoom}");
        if zoom >= super::card::BODY_MIN_ZOOM {
            let texts = super::overview_tests::texts(&h);
            let word = texts.iter().find(|(text, _)| text == "Failed").map(|(_, rect)| *rect).unwrap_or_else(|| panic!("no word at {zoom}: {texts:?}"));
            // 33 points wide at 100%, in 12-point letters; a card's title row is never under 9.
            assert!(word.width() >= 33.0 * 8.5 / 12.0 - 1.0, "too small to read at {zoom}: {word:?}");
            assert!(link.expand(1.0).contains_rect(word) && !word.intersects(badge), "{word:?} {link:?} {badge:?} at {zoom}");
        }
        shoot(&mut h, &format!("failed-link-{}.png", (zoom * 100.0).round()));
    }
}

#[test]
fn a_local_render_says_how_far_it_is_on_its_card_and_in_the_queue() {
    let mut h = rendering();
    h.get_by_label("Rendering 40%, about 2 min left");
    open_queue(&mut h);
    assert_eq!(h.query_all_by_label("Rendering 40%, about 2 min left").count(), 2);
}

/// A card whose job is running here, 40% through a video render.
fn rendering() -> Harness<'static, NodeCraftApp> {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = scene(making(image(slow)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.card_status(C, N).is_some_and(|s| s.starts_with("Generating "))));
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| {
        for job in jobs {
            job.provider = None;
            job.model = None;
            job.estimate = None;
            job.sent = false;
            job.state = nodecraft_engine::run_jobs::JobState::Running {
                attempt: 1,
                waiting: false,
                position: None,
                fraction: Some(0.4),
                message: Some("Rendering 40%, about 2 min left".into()),
                reconnecting: false,
            };
        }
    });
    h.run();
    h
}

#[test]
#[ignore = "manual public-safe capture; NODECRAFT_SCREENSHOT_DIR"]
fn render_details_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("NODECRAFT_SCREENSHOT_DIR").unwrap());
    for theme in [crate::theme::ThemeKind::Dark, crate::theme::ThemeKind::Light] {
        for failed in [true, false] {
            let mut h = if failed { failed_render() } else { rendering() };
            if failed {
                press(&mut h, Role::Link, "Show details");
            } else {
                open_queue(&mut h);
            }
            h.state_mut().theme = theme;
            let open = h.ctx.data(|data| data.clone());
            let mut shot =
                Harness::builder().wgpu().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), h.into_state());
            shot.ctx.data_mut(|data| *data = open);
            crate::theme::apply(&shot.ctx, theme);
            shot.run();
            // The window moves to fit on the frame after it grows.
            shot.run_steps(4);
            let name = format!(
                "{}-{}.png",
                if failed { "failure-details" } else { "render-progress" },
                if theme == crate::theme::ThemeKind::Dark { "dark" } else { "light" }
            );
            shot.render().unwrap().save(dir.join(name)).unwrap();
        }
    }
}

#[test]
#[ignore = "manual public-safe capture; QUEUE82_RENDER_DIR"]
fn queue82_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("QUEUE82_RENDER_DIR").unwrap());
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = scene(making(image(slow)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.card_status(C, N).is_some_and(|s| s.starts_with("Generating "))));
    open_queue(&mut h);
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "queue82-dark.png"), (crate::theme::ThemeKind::Light, "queue82-light.png")] {
        h.state_mut().theme = theme;
        let mut shot = Harness::builder().wgpu().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), h.into_state());
        crate::theme::apply(&shot.ctx, theme);
        shot.run();
        shot.render().unwrap().save(dir.join(name)).unwrap();
        h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), shot.into_state());
    }
}

#[test]
fn the_toolbar_downloads_the_shown_result_once_there_is_one() {
    let _serial = super::export_tests::EXPORT_TESTS.lock().unwrap();
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene(making(mock));
    h.state_mut().selection.only(N);
    h.run();
    assert!(h.query_by_label("Duplicate").is_some(), "the toolbar is up");
    assert!(h.query_by_label("Save result").is_none(), "nothing to save before a result");
    generated(&mut h);
    h.state_mut().selection.only(N);
    h.run();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.png");
    h.state_mut().exports.answer = Some(path.clone());
    // The export asks for frames until its worker is done, so this click is stepped, not settled.
    let pos = h.get_by_role_and_label(Role::Button, "Save result").rect().center();
    h.hover_at(pos);
    h.run();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.step();
    super::export_tests::finish(&mut h);
    let outputs = node(h.state()).history.first().map(|g| g.outputs.clone()).unwrap_or_default();
    let asset = match outputs.first() {
        Some(Value::Media(asset)) => asset.clone(),
        Some(Value::List(items)) => match items.first() {
            Some(Value::Media(asset)) => asset.clone(),
            other => panic!("an image result, not {other:?}"),
        },
        other => panic!("an image result, not {other:?}"),
    };
    let bytes = h.state().session.assets().get(&asset.hash).unwrap().to_vec();
    assert_eq!(std::fs::read(&path).unwrap(), bytes, "{:?}", h.state().notice);
    assert_eq!(h.state().notice.as_deref(), Some("Exported take.png."));
}

/// Three variations of the card, run against the mock host with the canvas's preference set by
/// the card's toggle (`as_cards`) or left alone.
fn three_variations(as_cards: bool) -> Harness<'static, NodeCraftApp> {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    press(&mut h, Role::Button, "More variations");
    press(&mut h, Role::Button, "More variations");
    if as_cards {
        press(&mut h, Role::Button, "Run settings");
        press(&mut h, Role::CheckBox, "Variations as cards");
        assert!(h.state().session.document().canvases().get(&C).unwrap().variation_cards());
    }
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    h
}

#[test]
fn variations_arrive_in_the_cards_history_by_default() {
    let h = three_variations(false);
    let canvas = h.state().session.document().canvases().get(&C).unwrap();
    assert_eq!(canvas.nodes().len(), 1, "no new cards");
    assert_eq!(node(h.state()).history.len(), 3, "three variations, three history entries");
}

#[test]
fn variations_arrive_as_cards_once_the_canvas_asks_for_them() {
    let h = three_variations(true);
    let canvas = h.state().session.document().canvases().get(&C).unwrap();
    assert_eq!(canvas.nodes().len(), 3, "the source and two new cards");
    for card in canvas.nodes().values() {
        assert_eq!(card.history.len(), 1, "one variation on each card");
    }
    let source = node(h.state());
    for card in canvas.nodes().values().filter(|card| card.id != N) {
        assert_eq!(card.kind, source.kind);
        assert_eq!(card.params, source.params);
        assert!(card.pos.x > source.pos.x, "beside the source");
    }
}

const SEEDED: &str = r#"
[[model]]
id = "mock-seeded"
provider = "mock"
provider_model = "mock-image"
label = "Mock seeded image"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.04 USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
[[model.params.params]]
name = "seed"
label = "Seed"
control = { type = "seed" }
default = { type = "unsigned", value = "7" }
"#;

#[test]
fn variations_with_a_pinned_seed_are_flagged_on_the_card_and_in_the_quote() {
    let mut h = scene_in(SEEDED, "mock-seeded", making(image(MockModel::new(MockOutput::Image))), |_, _| {});
    assert!(h.query_by_label(crate::card::composer::SAME_SEED).is_none(), "one result can't come out alike");
    press(&mut h, Role::Button, "More variations");
    assert!(h.query_by_label(crate::card::composer::SAME_SEED).is_some(), "the card warns as soon as there are two");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert!(h.query_by_label(super::generate::ALIKE).is_some(), "the quote warns before anything is spent");
}

/// The same app, drawn by wgpu in the dark theme, for a screenshot.
fn drawn(h: Harness<'static, NodeCraftApp>) -> Harness<'static, NodeCraftApp> {
    let app = h.into_state();
    let mut h = Harness::builder().wgpu().with_size(Vec2::new(1200.0, 850.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    crate::theme::apply(&h.ctx, crate::theme::ThemeKind::Dark);
    h.run();
    h
}

#[test]
#[ignore = "manual public-safe capture; VARIATIONS808_RENDER_DIR"]
fn variations808_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("VARIATIONS808_RENDER_DIR").unwrap());
    let mut h = drawn(three_variations(true));
    press(&mut h, Role::Button, "Fit all");
    h.run();
    h.render().unwrap().save(dir.join("variations808-cards.png")).unwrap();
    let mut h = scene_in(SEEDED, "mock-seeded", making(image(MockModel::new(MockOutput::Image))), |_, _| {});
    press(&mut h, Role::Button, "More variations");
    press(&mut h, Role::Button, "More variations");
    let mut h = drawn(h);
    h.state_mut().selection.only(N);
    h.run();
    h.render().unwrap().save(dir.join("variations808-same-seed.png")).unwrap();
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.render().unwrap().save(dir.join("variations808-quote.png")).unwrap();
}

/// A cap that blocks a run names itself, and the confirmation opens the Budgets panel, where
/// raising it lets the same run start (#201).
#[test]
fn a_run_a_budget_blocks_says_which_cap_and_opens_the_budgets_to_change_it() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene(making(mock.clone()));
    h.state_mut().set_budget_caps(nodecraft_engine::settings::BudgetSettings { per_call_usd_cents: Some(1), ..Default::default() });
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("This run can't start:");
    h.get_by_label_contains("This would exceed the per-call budget");
    assert!(h.query_by_label_contains("Generate for").is_none(), "a blocked run offers no way to start it");
    click(&mut h, "Change budgets…");
    assert!(h.state().run_confirm.is_none() && h.state().budgets.open);
    let field = h.get_by_role_and_label(Role::TextInput, "Per call");
    assert_eq!(field.value().as_deref(), Some("0.01"), "the panel shows the cap now in force");
    field.focus();
    h.run();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::TextInput, "Per call").type_text("1");
    h.run();
    click(&mut h, "Save");
    assert_eq!(h.state().budget_caps().per_call_usd_cents, Some(100));
    h.get_by_label_contains("Runs are checked against these caps");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    assert_eq!(mock.requests().len(), 1, "the run went ahead under the raised cap");
}

/// A project with `files` pictures only undo keeps: no card shows them.
fn full_project(make: Make, files: u32) -> Harness<'static, NodeCraftApp> {
    let mut h = scene(make);
    for value in 0..files {
        h.state_mut().session.import_asset(&value.to_le_bytes()).unwrap();
    }
    h
}

/// A run whose media has no room says so and leads to the panel that makes some; budgets, which
/// can't help, aren't offered.
#[test]
fn a_run_with_no_room_for_its_media_leads_to_the_project_storage() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = full_project(making(mock.clone()), 1024);
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("This run can't start:");
    h.get_by_label_contains("This run makes 1 media file and this project has no room for more.");
    assert!(h.query_by_label_contains("Generate for").is_none() && h.query_by_label("Change budgets…").is_none());
    click(&mut h, "Project storage…");
    assert!(h.state().run_confirm.is_none() && h.state().project_storage.open && !h.state().budgets.open);
    h.get_by_label("1024 of 1024 files");
    click(&mut h, "Remove unused media…");
    click(&mut h, "Remove for good");
    h.state_mut().project_storage.open = false;
    h.run();
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    assert_eq!(mock.requests().len(), 1);
}

#[test]
fn a_run_that_a_budget_and_a_full_project_block_offers_both_ways_out() {
    let mut h = full_project(making(image(MockModel::new(MockOutput::Image))), 1024);
    h.state_mut().set_budget_caps(nodecraft_engine::settings::BudgetSettings { per_call_usd_cents: Some(1), ..Default::default() });
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label_contains("no room for more");
    h.get_by_label_contains("This would exceed the per-call budget");
    h.get_by_label("Project storage…");
    click(&mut h, "Change budgets…");
    assert!(h.state().budgets.open && !h.state().project_storage.open);
}

#[test]
#[ignore = "manual public-safe capture; PROJECT_STORAGE_RENDER_DIR"]
fn no_room_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("PROJECT_STORAGE_RENDER_DIR").unwrap());
    for (theme, name) in [(crate::theme::ThemeKind::Dark, "dark"), (crate::theme::ThemeKind::Light, "light")] {
        let mut h = drawn(full_project(making(image(MockModel::new(MockOutput::Image))), 1024));
        h.state_mut().theme = theme;
        crate::theme::apply(&h.ctx, theme);
        h.run();
        press(&mut h, Role::Button, "Generate");
        frames_until(&mut h, |app| app.run_confirm.is_some());
        h.render().unwrap().save(dir.join(format!("run-no-room-{name}.png"))).unwrap();
    }
}

#[test]
fn a_bad_amount_in_the_budgets_is_refused_and_nothing_changes() {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    h.state_mut().set_budget_caps(nodecraft_engine::settings::BudgetSettings { session_usd_cents: Some(500), ..Default::default() });
    press(&mut h, Role::Button, "Budgets");
    h.get_by_role_and_label(Role::TextInput, "This session").focus();
    h.run();
    h.get_by_role_and_label(Role::TextInput, "This session").type_text("x");
    h.run();
    click(&mut h, "Save");
    h.get_by_label_contains("This session: type an amount in dollars");
    assert_eq!(h.state().budget_caps().session_usd_cents, Some(500));
}

#[test]
#[ignore = "manual public-safe capture; BUDGETS201_RENDER_DIR"]
fn budgets201_visual() {
    let dir = std::path::PathBuf::from(std::env::var_os("BUDGETS201_RENDER_DIR").unwrap());
    let mut h = drawn(scene(making(image(MockModel::new(MockOutput::Image)))));
    h.state_mut().set_budget_caps(nodecraft_engine::settings::BudgetSettings {
        per_call_usd_cents: Some(1),
        session_usd_cents: Some(500),
        ..Default::default()
    });
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.render().unwrap().save(dir.join("budgets201-blocked.png")).unwrap();
    click(&mut h, "Change budgets…");
    h.run();
    h.render().unwrap().save(dir.join("budgets201-panel.png")).unwrap();
}

mod app_mode;
mod batch_back;
mod bypass1258;
mod bypass_and_setup;
mod bypass_at_once;
mod card_says;
mod charge_pictures;
mod going_on;
mod known_media795;
mod last_cost;
mod new_key;
mod pays_again;
mod pictures;
mod put_back;
mod queue_costs;
mod stop_at;
mod switched;
mod what_it_cost;
mod whole965;

/// Quitting while a save writes (#367): run results that arrived during the save waited for it,
/// and quitting takes them in once the save has finished, before the journal's state is decided,
/// so they are in the recovery journal rather than lost with the run host.
#[test]
fn quitting_during_a_save_records_the_results_that_waited_for_it() {
    #[derive(Default)]
    struct Gate(Mutex<Vec<nodecraft_engine::save_runner::SaveJob>>);
    impl nodecraft_engine::save_runner::SaveRunner for Gate {
        fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
            self.0.lock().unwrap().push(job);
            Ok(())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    // The mock polls with no interval, and every frame takes results in, so the job would finish
    // before the save starts; its polls wait until the save is held.
    struct HeldPolls {
        mock: MockProvider,
        open: Arc<std::sync::atomic::AtomicBool>,
    }
    impl nodecraft_providers::Provider for HeldPolls {
        fn id(&self) -> &str {
            nodecraft_providers::Provider::id(&self.mock)
        }
        fn submit<'a>(
            &'a self,
            job: &'a nodecraft_providers::ProviderJob,
        ) -> nodecraft_providers::BoxFuture<'a, Result<nodecraft_providers::Submission, nodecraft_providers::ProviderError>> {
            nodecraft_providers::Provider::submit(&self.mock, job)
        }
        fn poll<'a>(
            &'a self,
            handle: &'a nodecraft_providers::JobHandle,
        ) -> nodecraft_providers::BoxFuture<'a, Result<nodecraft_providers::JobProgress, nodecraft_providers::ProviderError>> {
            if self.open.load(Ordering::SeqCst) {
                nodecraft_providers::Provider::poll(&self.mock, handle)
            } else {
                Box::pin(async { Ok(nodecraft_providers::JobProgress::Running { fraction: None, message: None, partial: None }) })
            }
        }
        fn cancel<'a>(
            &'a self,
            handle: &'a nodecraft_providers::JobHandle,
        ) -> nodecraft_providers::BoxFuture<'a, Result<(), nodecraft_providers::ProviderError>> {
            nodecraft_providers::Provider::cancel(&self.mock, handle)
        }
        fn poll_interval_ms(&self, _: &nodecraft_providers::JobProgress) -> u64 {
            1
        }
    }
    let mock = MockProvider::new("anthropic", [("claude-opus-5-5".to_owned(), MockModel { polls: 2, ..MockModel::new(MockOutput::Text) })]);
    let polls_open = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let maker = {
        let held = Arc::new(HeldPolls { mock: mock.clone(), open: polls_open.clone() });
        Box::new(move |adapter: &str, _: &nodecraft_engine::settings::ProviderSettings| {
            if adapter == "anthropic" {
                Ok(held.clone() as Arc<dyn nodecraft_providers::Provider>)
            } else {
                Err(Readiness::NotSetUp("not in this test".into()))
            }
        }) as Make
    };
    let catalog = GenerationCatalog::builtin().unwrap();
    let kinds = catalog.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([94; 16]), "Quit").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let params = [("model".into(), Value::Text("anthropic.claude-opus-5-5".into())), ("prompt".into(), Value::Text("Describe the sea".into()))];
    let mut card =
        kinds.get(nodecraft_nodes::generation::TEXT_KIND).unwrap().instantiate_instance(N, Default::default(), &params.into_iter().collect()).unwrap();
    card.pos = nodecraft_graph::Position { x: 150.0, y: 120.0 };
    Change::AddNode { canvas: C, node: card }.apply(&mut project).unwrap();
    let mut services = Services::default();
    let runs = Runs::with_maker(&mut services, maker).unwrap();
    let journal = dir.path().join("session.journal");
    let storage = nodecraft_format::NativeStorage::new(journal.clone()).unwrap();
    let snapshot = nodecraft_format::Snapshot { project, assets: Default::default(), epoch: 0 };
    let mut session = Session::with_sendable_storage(snapshot, Box::new(storage)).unwrap().with_services(services);
    runs.install(&mut session);
    let mut app = NodeCraftApp::from_session(session, C).unwrap();
    app.runs = Some(runs);
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |_| !mock.requests().is_empty());
    // ⌘S, held as a slow disk would hold it; the job finishes meanwhile and its result waits.
    let gate = Arc::new(Gate::default());
    h.state_mut().session.set_save_runner(gate.clone());
    let file = dir.path().join("quit.ncraft");
    assert_eq!(h.state_mut().session.dispatch("file.save_as", &json!({"location": file.to_str().unwrap(), "background": true})).unwrap()["saving"], true);
    assert!(node(h.state()).history.is_empty(), "the job is still running when the save starts");
    polls_open.store(true, Ordering::SeqCst);
    // Frames go on (the progress window repaints, so step rather than run them to rest).
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut frames = 0;
    while mock.polls() < 2 || frames < 20 {
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        h.step();
        frames += 1;
        assert!(Instant::now() < deadline, "the provider job never finished");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(node(h.state()).history.is_empty(), "the result waits for the save");
    // Quit: the save finishes (on another thread here), then the waiting result is recorded.
    let releaser = {
        let gate = gate.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            std::mem::take(&mut *gate.0.lock().unwrap()).into_iter().for_each(nodecraft_engine::save_runner::SaveJob::run);
        })
    };
    h.state_mut().close_storage();
    releaser.join().unwrap();
    assert!(file.is_file(), "the save published");
    assert_eq!(node(h.state()).history.len(), 1, "the result is recorded, not lost with the run host");
    let status = h.state().session.file_status();
    assert!(status.dirty && status.available, "unsaved after the result, so the journal is kept for recovery: {status:?}");
}

/// #1119: with no API key and no ComfyUI server, the submit tooltip and the quote name the missing
/// setup, and the quote's button opens the API keys panel.
#[test]
fn with_no_provider_set_up_the_submit_tooltip_and_quote_say_so() {
    let mock = image(MockModel::new(MockOutput::Image));
    let mut h = scene(making(mock));
    // The cards hear about missing providers from the first-run guidance, on in the real app.
    h.state_mut().guidance = true;
    h.run();
    assert!(!h.state().providers_ready(), "the headless fixture has no key and no ComfyUI server");
    // The accessible node's rect is in screen points; the response's is in the card layer's.
    let submit = h.get_by_role_and_label(Role::Button, "Generate").rect().center();
    h.hover_at(submit);
    for _ in 0..90 {
        h.step();
    }
    assert!(h.query_by_label_contains(super::empty_canvas::NO_PROVIDER).is_some(), "the tooltip names the missing setup");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label(super::empty_canvas::NO_PROVIDER);
    h.get_by_label("Open API keys").click();
    h.run();
    assert!(h.state().keys.open, "the quote's button opens API keys");
    assert!(h.state().run_confirm.is_none(), "and closes the quote");
}

#[path = "run_attention_tests.rs"]
mod attention;
#[path = "provider_guide_tests.rs"]
mod guide;
#[path = "shell/run_bar_tests.rs"]
mod run_bar;
#[path = "generate/start_at_once_tests.rs"]
mod start_at_once;
#[path = "shell/whole_tests.rs"]
mod whole;
#[path = "settings_panel/windows_tests.rs"]
mod windows;
