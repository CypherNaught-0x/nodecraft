//! From an empty profile to a run (#1261): what a run without its provider says, the way to the
//! provider's key and back to the run, and which providers the model picker marks as ready. Keys go
//! to a store in memory and every provider is a mock; nothing here reads the keychain.
use super::*;
use crate::app::appearance::look_tests::save_both;
use crate::app::provider_guide::Missing;
use nodecraft_types::{AssetRef, GenerationId};

/// A card with a picture, so the canvas looks as it does at work.
pub(super) const SEA: NodeId = NodeId::from_bytes([96; 16]);
pub(super) const RUNWAY: &str = "runway.gen4-5";
pub(super) const FLUX: &str = "bfl.flux-2-pro";
pub(super) const LOCAL: &str = "comfyui.sdxl";
const KEY: &str = "not-a-real-key-1261";
const AWS_ID: &str = "bedrock:aws-access-key-id";
const AWS_SECRET: &str = "bedrock:aws-secret-access-key";

/// The keys a person stored, in memory.
pub(super) type Keys = Arc<MemoryStore>;

pub(super) fn keys(accounts: &[&str]) -> Keys {
    let store = Arc::new(MemoryStore::default());
    for account in accounts {
        store.set(&Account::new(account).unwrap(), &Secret::new(KEY).unwrap()).unwrap();
    }
    store
}

/// Every provider of the shipped catalog as a mock whose jobs stay under way, once its key is there.
pub(super) fn maker(keys: Keys, polls: u32) -> Make {
    let catalog = nodecraft_catalog::Catalog::builtin().unwrap();
    Box::new(move |slot, settings| {
        let adapter = nodecraft_engine::provider_setup::slot_adapter(slot);
        if adapter == "comfyui" && settings.default_comfy().is_none() {
            return Err(Readiness::NotSetUp("add a ComfyUI server with the toolbar's ComfyUI button, or in settings ([[providers.comfyui]])".into()));
        }
        let has = |account: &str| keys.get(&Account::new(account).unwrap()).unwrap().is_some();
        if let Some(account) = nodecraft_engine::provider_setup::key_account(adapter)
            && !has(account)
        {
            // Bedrock takes two AWS keys as well, and asks for the one that is missing.
            let missing = match (account, has(AWS_ID), has(AWS_SECRET)) {
                ("bedrock", true, true) => None,
                ("bedrock", true, false) => Some(AWS_SECRET),
                ("bedrock", false, true) => Some(AWS_ID),
                _ => Some(account),
            };
            if let Some(account) = missing {
                return Err(Readiness::NeedsKey { account: account.into() });
            }
        }
        let models = catalog.models().filter(|model| model.provider == adapter);
        let model = |_: &nodecraft_catalog::ModelDescriptor| MockModel { polls, ..MockModel::new(MockOutput::Image) };
        Ok(Arc::new(MockProvider::new(adapter, models.map(|m| (m.provider_model.clone(), model(m))).collect::<Vec<_>>())))
    })
}

/// A low sun over the sea, drawn here: a picture that looks like one.
fn sea(w: u32, h: u32) -> Vec<u8> {
    let mut pixels = Vec::new();
    for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let sun = ((u - 0.62) * w as f32 / h as f32).hypot(v - 0.45);
        let glow = (-((u - 0.62) * 9.0).powi(2)).exp() * (0.6 + 0.4 * (v * 160.0).sin());
        let color = match (v < 0.6, sun < 0.13) {
            (true, true) => [255.0, 214.0, 140.0],
            (true, false) => [60.0 + 300.0 * v, 70.0 + 150.0 * v, 130.0 - 50.0 * v],
            (false, _) => [25.0 + 190.0 * glow, 50.0 + 110.0 * glow, 90.0 + 30.0 * glow],
        };
        pixels.extend(color.map(|part: f32| part.clamp(0.0, 255.0) as u8));
        pixels.push(255);
    }
    nodecraft_media::encode_png(w, h, &pixels, &Default::default()).unwrap()
}

/// A finished picture card and one on `model`, wired to it when it takes a picture; `accounts` have a
/// key. As a window of `size` shows it, drawn with the real renderer for pictures.
pub(super) fn at(model: &str, accounts: &[&str], polls: u32, size: Vec2) -> (Harness<'static, NodeCraftApp>, Keys) {
    let snapshot = GenerationCatalog::new(RunCatalog::new(nodecraft_catalog::Catalog::builtin().unwrap()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let store = keys(accounts);
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let mut services = Services::default();
    let runs = Runs::with_maker(&mut services, maker(store.clone(), polls)).unwrap();
    let (worker, results) = KeyWorker::spawn(store.clone()).unwrap();
    register_key_worker(&mut services, worker).unwrap();
    let png = sea(720, 480);
    let hash = Session::new(Project::new(ProjectId::from_bytes([97; 16]), "Scratch").unwrap()).unwrap().import_asset(&png).unwrap();
    let mut project = Project::new(ProjectId::from_bytes([93; 16]), "Sea film").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    for (id, title, prompt, model, x) in
        [(SEA, "Evening sea", "A low sun over a calm sea", FLUX, 130.0), (N, "By moonlight", "The same sea by moonlight", model, 560.0)]
    {
        let values = [("model".into(), Value::Text(model.into())), ("prompt".into(), Value::Text(prompt.into()))].into();
        let modality = nodecraft_catalog::Catalog::builtin().unwrap().get(model).unwrap().modes[0].output;
        let kind = if modality == nodecraft_types::Modality::Video { "generation.video" } else { nodecraft_nodes::generation::KIND };
        let mut node = kinds.get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        node.title = title.into();
        node.pos = nodecraft_graph::Position { x, y: 110.0 };
        if id == SEA {
            let picture = AssetRef { hash, mime: "image/png".parse().unwrap(), meta: Default::default() };
            let result = GenerationId::from_bytes([98; 16]);
            node.history.push(nodecraft_graph::Generation::new(result, vec![Value::Media(picture)]));
            node.active = Some(result);
        }
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.import_asset(&png).unwrap();
    runs.install(&mut session);
    let mut app = NodeCraftApp::from_session(session, C).unwrap();
    app.runs = Some(runs);
    app.key_results = Some(results);
    app.guidance = true;
    for account in accounts {
        app.key_accounts.remember(&Account::new(account).unwrap());
    }
    let mut builder = Harness::builder().with_size(size).with_step_dt(1.0 / 60.0).with_max_steps(200);
    if std::env::var_os("NODECRAFT_SHOTS").is_some() {
        builder = builder.with_pixels_per_point(2.0).wgpu();
    }
    let mut h = builder.build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            app.tick_keys(ui.ctx());
            app.show(ui);
        },
        app,
    );
    h.run_steps(8);
    crate::app::tests::pictures(&mut h);
    (h, store)
}

/// Frames until `done`, also while something turns or a price is on its way.
pub(super) fn until(h: &mut Harness<'static, NodeCraftApp>, done: impl Fn(&NodeCraftApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        h.run_steps(2);
        if done(h.state()) {
            h.run_steps(20);
            return;
        }
        assert!(Instant::now() < deadline, "never got there; notice: {:?}", h.state().notice);
        std::thread::sleep(Duration::from_millis(5));
    }
}

const WINDOW: Vec2 = Vec2::new(1100.0, 760.0);
pub(super) const SMALL: Vec2 = Vec2::new(640.0, 400.0);

/// The folder for pictures, when one is asked for.
pub(super) fn shot(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    if let Some(dir) = std::env::var_os("NODECRAFT_SHOTS") {
        save_both(h, std::path::Path::new(&dir), name);
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_way_to_a_provider() {
    for (size, small) in [(WINDOW, ""), (SMALL, "-small")] {
        // The question where no provider is set up: a card whose provider the maker takes as ready.
        let (mut h, _) = at(FLUX, &["bfl"], 0, size);
        h.state_mut().key_accounts = Default::default();
        h.state_mut().runs = None;
        h.state_mut().request_run(N, crate::app::generate::RunKind::Generate).unwrap();
        until(&mut h, |app| app.run_confirm.is_some());
        shot(&mut h, &format!("question-without-provider{small}"));

        let (mut h, _) = at(RUNWAY, &[], 0, size);
        h.state_mut().request_run(N, crate::app::generate::RunKind::Generate).unwrap();
        until(&mut h, |app| app.run_confirm.is_some());
        shot(&mut h, &format!("run-without-key{small}"));
        set_up(&mut h, "Add a key for Runway");
        h.run_steps(20);
        shot(&mut h, &format!("key-panel{small}"));
        type_key(&mut h);
        until(&mut h, |app| app.run_confirm.is_some());
        shot(&mut h, &format!("asked-again{small}"));

        let (mut h, _) = at(RUNWAY, &[], 0, size);
        ask(&mut h, vec![N, SEA]);
        until(&mut h, |app| app.run_confirm.is_some());
        shot(&mut h, &format!("run-without-two-keys{small}"));

        let (mut h, _) = at(FLUX, &["bfl", "runway"], 0, size);
        let revision = h.state().session.revision();
        h.state_mut().open_model_picker(C, vec![N], revision).unwrap();
        h.run_steps(20);
        shot(&mut h, &format!("model-picker{small}"));
        h.get_by_label("Ready").click();
        h.run_steps(20);
        shot(&mut h, &format!("model-picker-ready{small}"));

        let (mut h, _) = at(LOCAL, &[], 0, size);
        h.state_mut().open_comfy_setup();
        h.run_steps(20);
        shot(&mut h, &format!("comfyui{small}"));
        for (what, kind) in [("off", nodecraft_providers::ErrorKind::Network), ("something-else", nodecraft_providers::ErrorKind::Malformed)] {
            let (mut h, _) = at(LOCAL, &[], 0, size);
            let dir = tempfile::tempdir().unwrap();
            serve(&mut h, dir.path(), move || {
                let url = nodecraft_engine::provider_guide::LOCAL_COMFY;
                Err(nodecraft_engine::provider_guide::comfy_unread(Some(url), &nodecraft_providers::ProviderError::new(kind, "")))
            });
            h.state_mut().request_run(N, crate::app::generate::RunKind::Generate).unwrap();
            set_up(&mut h, "Set up ComfyUI");
            h.run_steps(8);
            h.get_by_role_and_label(Role::Button, crate::app::comfy_server::USE_LOCAL).click();
            h.run_steps(1);
            checked(&mut h);
            shot(&mut h, &format!("comfyui-{what}{small}"));
        }

        let (mut h, _) = at(LOCAL, &["bfl"], 0, size);
        let dir = tempfile::tempdir().unwrap();
        serve(&mut h, dir.path(), || Ok(()));
        h.state_mut().add_comfy_server("This computer", nodecraft_engine::provider_guide::LOCAL_COMFY, "").unwrap();
        checked(&mut h);
        shot(&mut h, &format!("free{small}"));
        ask(&mut h, vec![N]);
        until(&mut h, |app| app.run_confirm.is_some());
        shot(&mut h, &format!("free-question{small}"));

        let (mut h, _) = at(FLUX, &["bfl"], u32::MAX, size);
        h.state_mut().request_run(N, crate::app::generate::RunKind::Generate).unwrap();
        until(&mut h, |app| app.run_confirm.is_some());
        shot(&mut h, &format!("question{small}"));
    }
}

/// Settings in `dir`, and a check of any ComfyUI server that `answer` answers.
fn serve(h: &mut Harness<'static, NodeCraftApp>, dir: &std::path::Path, answer: impl Fn() -> Result<(), String> + Send + 'static) {
    use nodecraft_engine::comfy_workflow_cmds::{NODES_SERVICE, NodeCatalog};
    let fetch: crate::app::comfy_nodes::Fetch = Box::new(move |_| match answer() {
        Ok(()) => Ok(Arc::new(NodeCatalog::default()).into()),
        Err(why) => Err(nodecraft_types::Error::new(nodecraft_types::ErrorKind::Network, why)),
    });
    let (fetcher, mut service) = crate::app::comfy_nodes::ComfyNodesFetcher::spawn(fetch).unwrap();
    let app = h.state_mut();
    app.store = Some(nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(dir.to_path_buf())).0);
    app.session.register_host_service(NODES_SERVICE, move |request| service(request)).unwrap();
    app.comfy_nodes = Some(fetcher);
}

/// Frames until the check that was asked for is answered.
fn checked(h: &mut Harness<'static, NodeCraftApp>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while h.state().comfy_nodes.as_ref().unwrap().is_waiting() {
        assert!(Instant::now() < deadline);
        let ctx = h.ctx.clone();
        h.state_mut().tick_comfy_nodes(&ctx);
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(5));
    }
    h.run_steps(20);
}

const KIND: crate::app::generate::RunKind = crate::app::generate::RunKind::Generate;

fn ask(h: &mut Harness<'static, NodeCraftApp>, nodes: Vec<NodeId>) {
    h.state_mut().request_runs(nodes, KIND).unwrap();
}

/// Types a key into the field that has the keyboard, and saves it with the keyboard alone.
pub(super) fn type_key(h: &mut Harness<'static, NodeCraftApp>) {
    h.get_by_role_and_label(Role::PasswordInput, "Key");
    h.event(egui::Event::Text(KEY.into()));
    h.run_steps(2);
    // No label or value on the window says it.
    assert!(h.query_all_by(|node| [node.label(), node.value()].into_iter().flatten().any(|text| text.contains(KEY))).next().is_none());
    h.key_press(egui::Key::Tab);
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
}

/// Waits for the question of a run that lacks a provider, and presses its button.
pub(super) fn set_up(h: &mut Harness<'static, NodeCraftApp>, button: &str) {
    until(h, |app| app.run_confirm.is_some());
    h.get_by_role_and_label(Role::Button, button).click();
    h.run_steps(4);
    assert!(h.state().run_confirm.is_none());
}

fn says(h: &Harness<'static, NodeCraftApp>, words: &str) -> bool {
    h.query_all_by_label_contains(words).next().is_some()
}

#[test]
fn a_run_without_its_key_leads_to_the_key_and_back_to_the_run_with_a_new_price() {
    let (mut h, store) = at(RUNWAY, &[], 0, WINDOW);
    ask(&mut h, vec![N]);
    until(&mut h, |app| app.run_confirm.is_some());
    // The same question as where no provider is set up at all, and no second word on it in a notice.
    assert!(says(&h, "Runway needs an API key before this can run") && !says(&h, "too."));
    assert!(h.state().notice.is_none() && h.query_by_role_and_label(Role::Button, "Generate now").is_none(), "nothing to start yet");
    set_up(&mut h, "Add a key for Runway");
    assert_eq!(h.state().keys.typed_account(), "runway");
    assert!(says(&h, "Get a key at dev.runway.com"));
    assert!(says(&h, "The key opens 2 models."), "as many as the catalog has");
    assert!(says(&h, "“By moonlight” waits for this key. Once it is saved you are asked again, with the price. Nothing runs before that."));
    type_key(&mut h);
    until(&mut h, |app| app.run_confirm.is_some());
    assert!(store.get(&Account::new("runway").unwrap()).unwrap().is_some());
    assert!(!h.state().keys.open, "back to the run");
    h.get_by_label_contains("Generate for 0.60 USD");
    assert!(!says(&h, "Runway needs an API key"), "what was missing is there now");
    assert!(!says(&h, "API key"), "nothing is missing any more");
    assert!(idle(h.state()) && h.state().runs.as_ref().unwrap().jobs().is_empty(), "saving a key starts nothing");
    assert!(node(h.state()).history.is_empty());
    // Once asked, it waits no more: another key asks nothing.
    h.state_mut().run_confirm = None;
    h.state_mut().keys.open_for("runway");
    h.run_steps(4);
    assert!(!says(&h, "waits for this key"));
    type_key(&mut h);
    frames_until(&mut h, |app| !app.keys.is_waiting());
    assert!(h.state().run_confirm.is_none());
}

#[test]
fn the_question_calls_a_model_what_its_card_calls_it() {
    let (mut h, _) = at(RUNWAY, &["bfl", "runway"], 0, WINDOW);
    let named = |h: &Harness<'static, NodeCraftApp>, name: &str| h.query_all_by_label(name).count();
    let before = [named(&h, "Runway Gen-4.5"), named(&h, "FLUX.2 pro (BFL)")];
    ask(&mut h, vec![N]);
    until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(named(&h, "Runway Gen-4.5"), before[0] + 1);
    h.state_mut().run_confirm = None;
    ask(&mut h, vec![N, SEA]);
    until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!([named(&h, "Runway Gen-4.5"), named(&h, "FLUX.2 pro (BFL)")], before.map(|count| count + 1), "in a list of several as well");
    assert!(!says(&h, RUNWAY) && !says(&h, FLUX));
    let names = crate::app::generate::model_names(&h.state().session);
    assert_eq!((names(FLUX), names("bfl.gone")), ("FLUX.2 pro (BFL)".into(), "bfl.gone".into()), "the id where no name is known");
}

#[test]
fn a_key_for_another_provider_doesnt_ask_and_a_second_key_that_is_missing_comes_next() {
    let (mut h, _) = at(RUNWAY, &[], 0, WINDOW);
    ask(&mut h, vec![N, SEA]);
    until(&mut h, |app| app.run_confirm.is_some());
    assert!(says(&h, "Black Forest Labs needs an API key before this can run") && says(&h, "Runway needs one too."));
    set_up(&mut h, "Add a key for Black Forest Labs");
    assert_eq!(h.state().keys.typed_account(), "bfl");
    h.state_mut().keys.open_for("openai");
    h.run_steps(4);
    assert!(!says(&h, "wait for this key"), "it isn't the key they wait for");
    type_key(&mut h);
    until(&mut h, |app| !app.keys.is_waiting());
    assert!(h.state().run_confirm.is_none() && h.state().keys.open);
    h.state_mut().keys.open_for("bfl");
    h.run_steps(4);
    assert!(says(&h, "2 cards wait for this key."));
    type_key(&mut h);
    until(&mut h, |app| app.keys.typed_account() == "runway" && app.keys.open);
    assert!(h.state().run_confirm.is_none());
    type_key(&mut h);
    until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label_contains("Generate for 0.63 USD");
}

/// Bedrock takes a key of its own or AWS access keys, which are two more accounts.
#[test]
fn either_way_to_bedrock_leads_back_to_the_run() {
    use crate::keys::goes_with;
    assert!(goes_with("bedrock", "bedrock") && goes_with(AWS_ID, "bedrock") && goes_with("bedrock", AWS_SECRET));
    assert!(!goes_with("bedrock-2", "bedrock") && !goes_with("openai", "bedrock") && !goes_with("plugin:a", "plugin:b"));

    let model = nodecraft_catalog::Catalog::builtin().unwrap().models().find(|model| model.provider == "bedrock").unwrap().id.clone();
    let (mut h, _) = at(&model, &[], 0, WINDOW);
    ask(&mut h, vec![N]);
    set_up(&mut h, "Add a key for Amazon Bedrock");
    h.state_mut().keys.open_for(AWS_ID);
    h.run_steps(4);
    assert!(says(&h, "“By moonlight” waits for this key."));
    type_key(&mut h);
    until(&mut h, |app| app.keys.open && app.keys.typed_account() == AWS_SECRET);
    assert!(h.state().run_confirm.is_none());
    type_key(&mut h);
    until(&mut h, |app| app.run_confirm.is_some());
    assert!(!h.state().keys.open);
}

#[test]
fn a_run_on_another_canvas_is_offered_and_one_whose_card_is_gone_is_forgotten() {
    let other = CanvasId::from_bytes([99; 16]);
    let (mut h, _) = at(RUNWAY, &[], 0, WINDOW);
    ask(&mut h, vec![N]);
    set_up(&mut h, "Add a key for Runway");
    h.state_mut().keys.open = false;
    h.state_mut().session.dispatch("canvas.create", &json!({"canvas": other, "title": "Second"})).unwrap();
    h.state_mut().open_canvas(other);
    h.run_steps(4);
    let account = [nodecraft_engine::secrets::Account::new("runway").unwrap()];
    let _ = h.state_mut().session.dispatch("keys.set", &json!({"account": "runway", "key": KEY})).unwrap();
    let saved = |h: &mut Harness<'static, NodeCraftApp>| {
        let changes = account.iter().cloned().map(crate::keys::AccountChange::Remember).collect();
        h.state_mut().save_accounts(changes);
        h.run_steps(4);
    };
    saved(&mut h);
    assert!(h.state().run_confirm.is_none() && h.state().canvas == other, "nobody is taken away from what they do");
    h.get_by_role_and_label(Role::Button, "Show price").click();
    h.run_steps(2);
    until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(h.state().canvas, C);
    assert!(h.query_by_role_and_label(Role::Button, "Show price").is_none());

    let (mut h, _) = at(RUNWAY, &[], 0, WINDOW);
    ask(&mut h, vec![N]);
    set_up(&mut h, "Add a key for Runway");
    h.state_mut().session.dispatch("canvas.delete", &json!({"canvas": C, "nodes": [N]})).unwrap();
    saved(&mut h);
    assert!(h.state().run_confirm.is_none() && !h.state().runs.as_ref().unwrap().is_waiting());
}

#[test]
fn only_a_key_saved_in_the_window_asks_again() {
    let (mut h, store) = at(RUNWAY, &[], 0, WINDOW);
    ask(&mut h, vec![N]);
    set_up(&mut h, "Add a key for Runway");
    // As an agent or a script that shares the session does it.
    h.state_mut().session.dispatch("keys.set", &json!({"account": "runway", "key": KEY})).unwrap();
    let there = |_: &NodeCraftApp| store.get(&Account::new("runway").unwrap()).unwrap().is_some();
    until(&mut h, there);
    h.run_steps(10);
    assert!(h.state().run_confirm.is_none() && !h.state().runs.as_ref().unwrap().is_waiting());
}

#[test]
fn the_question_names_what_is_missing_and_only_where_a_provider_is_asked() {
    let (mut h, _) = at(RUNWAY, &["runway"], 0, WINDOW);
    // A window whose run host couldn't start can still quote.
    h.state_mut().runs = None;
    h.state_mut().key_accounts = Default::default();
    ask(&mut h, vec![N]);
    h.run_steps(4);
    assert!(says(&h, "Runway needs an API key before this can run") && !says(&h, "node_validation"));
    h.get_by_role_and_label(Role::Button, "Add a key for Runway").click();
    h.run_steps(4);
    assert!(h.state().run_confirm.is_none());
    assert!(h.state().keys.open && h.state().keys.typed_account() == "runway" && says(&h, "“By moonlight” waits for this key."));
    // A step that is computed here lacks nothing.
    let note = NodeId::from_bytes([100; 16]);
    let step = json!({"canvas": C, "id": note, "kind": "text.concat", "pos": {"x": 0.0, "y": 600.0}});
    h.state_mut().keys.open = false;
    h.state_mut().session.dispatch("node.create", &step).unwrap();
    h.state_mut().request_run(note, crate::app::generate::RunKind::Refresh).unwrap();
    h.run_steps(4);
    assert!(h.state().run_confirm.is_some() && !says(&h, "No provider") && !says(&h, "API key"));
}

#[test]
fn a_model_the_account_has_no_access_to_is_called_that() {
    let missing = nodecraft_providers::ErrorKind::NotFound;
    // Only the second answer proves that the provider took no job.
    for (refused, charge) in [(MockFailure::Submit(missing), " The request may still be billed."), (MockFailure::Refused(missing), "")] {
        let mut h = scene(making(image(MockModel { fail: Some(refused), ..MockModel::new(MockOutput::Image) })));
        press(&mut h, Role::Button, "Generate");
        frames_until(&mut h, |app| app.run_confirm.is_some());
        accept(&mut h);
        frames_until(&mut h, |app| app.notice.is_some());
        let said = h.state().notice.clone().unwrap();
        let ends = format!("failed: Mock image isn't offered to your mock account.{charge} Choose another model, or ask mock for access to it.");
        assert!(said.ends_with(&ends), "{said}");
        assert!(says(&h, "The model isn't offered to your account"), "and on its card");
    }
}

#[test]
fn a_server_that_answers_leads_back_to_the_run_and_one_that_doesnt_waits_on() {
    let (mut h, _) = at(LOCAL, &[], 0, WINDOW);
    let dir = tempfile::tempdir().unwrap();
    let up = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let runs = Arc::clone(&up);
    serve(&mut h, dir.path(), move || if runs.load(Ordering::SeqCst) { Ok(()) } else { Err("nothing answers there".into()) });
    ask(&mut h, vec![N]);
    until(&mut h, |app| app.run_confirm.is_some());
    assert!(says(&h, "ComfyUI needs a server before this can run") && h.state().notice.is_none());
    set_up(&mut h, "Set up ComfyUI");
    assert!(says(&h, "“By moonlight” waits for a ComfyUI server. Once it answers you are asked again"));
    h.get_by_role_and_label(Role::Button, crate::app::comfy_server::USE_LOCAL).click();
    h.run_steps(1);
    checked(&mut h);
    assert!(h.state().run_confirm.is_none() && says(&h, "waits for a ComfyUI server"));
    // Said in the server's row, and there alone.
    assert_eq!(h.query_all_by_label_contains("nothing answers there").count(), 1);
    assert!(h.state().notice.is_none(), "{:?}", h.state().notice);
    up.store(true, Ordering::SeqCst);
    h.state_mut().check_comfy_server("This computer").unwrap();
    checked(&mut h);
    until(&mut h, |app| app.run_confirm.is_some());
    assert!(h.state().runs.as_ref().unwrap().jobs().is_empty());
}

#[test]
fn the_model_picker_lists_only_ready_models_and_keeps_that_while_the_window_is_open() {
    let (mut h, _) = at(FLUX, &["bfl"], 0, WINDOW);
    let open = |h: &mut Harness<'static, NodeCraftApp>| {
        let revision = h.state().session.revision();
        h.state_mut().open_model_picker(C, vec![N], revision).unwrap();
        h.run_steps(10);
    };
    open(&mut h);
    let mark = |h: &Harness<'static, NodeCraftApp>, name: &str| h.get_by_label(name).accesskit_node().data().description().map(str::to_owned);
    assert_eq!((mark(&h, "Black Forest Labs").as_deref(), mark(&h, "ComfyUI").as_deref()), (Some("Ready"), Some("No server yet")));
    h.get_by_label("Ready").click();
    h.run_steps(4);
    assert!(h.query_by_label("ComfyUI").is_none() && h.query_by_label("Black Forest Labs").is_some());
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(h.state().model_choice.is_none());
    open(&mut h);
    assert!(h.query_by_label("ComfyUI").is_none(), "as it was left");
    assert!(says(&h, "aren't set up yet."));
}

#[test]
fn the_question_names_every_provider_that_is_missing_once() {
    let key = |adapter: &str, account: &str| (adapter.to_owned(), Readiness::NeedsKey { account: account.into() });
    let says = |unready: &[(String, Readiness)]| Missing::of(unready).says();
    let first = |name: &str| format!("{name} needs an API key before this can run");
    // Two adapters that lack the same key are one provider.
    let openai = [key("openai", "openai"), key("openai-images", "openai")];
    assert_eq!(says(&openai), (first("OpenAI"), None));
    assert_eq!(says(&[key("bedrock", AWS_SECRET)]), (first("Amazon Bedrock"), None), "the provider, not the account");
    let several = [key("bfl", "bfl"), key("kling", "kling"), key("runway", "runway"), ("comfyui".into(), Readiness::NotSetUp("add a server".into()))];
    assert_eq!(says(&several), (first("Black Forest Labs"), Some("Kling and Runway need one too. ComfyUI needs a server too.".into())));
    let failed = [key("runway", "runway"), ("bfl".into(), Readiness::Failed("the keychain is locked.".into()))];
    assert_eq!(says(&failed), (first("Runway"), Some("Black Forest Labs can't be used: the keychain is locked.".into())));
    let server = [("comfyui".to_owned(), Readiness::NotSetUp("add a server".into()))];
    assert_eq!(says(&server), ("ComfyUI needs a server before this can run".into(), None));
}

/// Another provider is set up in all of these: it is the same question.
#[test]
fn every_run_started_in_the_window_asks_for_the_key_the_same_way() {
    use crate::app::generate::RunKind;
    type Start = fn(&mut NodeCraftApp);
    let ways: [(&str, Start); 7] = [
        ("Generate", |app| app.request_generate(N).unwrap()),
        ("Run changed", |app| app.request_whole(RunKind::Changed).unwrap()),
        ("Run workflow", |app| app.request_whole(RunKind::Workflow).unwrap()),
        ("Refresh", |app| app.request_run(N, RunKind::Refresh).unwrap()),
        ("Again", |app| app.request_run(N, RunKind::Again).unwrap()),
        ("Continue", |app| app.request_runs(vec![N], RunKind::Continue).unwrap()),
        ("rows", |app| app.press_run(vec![N, SEA], RunKind::Generate).unwrap()),
    ];
    for (name, start) in ways {
        let (mut h, _) = at(RUNWAY, &["bfl"], 0, WINDOW);
        // Small runs may start by themselves here: not one without its key.
        h.state_mut().start_at_once.settings = nodecraft_engine::settings::RunSettings { start_without_asking: true, at_most_usd_cents: 100 };
        start(h.state_mut());
        until(&mut h, |app| app.run_confirm.is_some());
        assert!(says(&h, "Runway needs an API key before this can run") && h.state().notice.is_none(), "{name}: {:?}", h.state().notice);
        assert!(h.query_by_role_and_label(Role::Button, "Open API keys").is_none(), "{name}");
        assert!(!says(&h, "Quote again") && !says(&h, "can't start") && !says(&h, " now"), "{name}: only what is missing");
        set_up(&mut h, "Add a key for Runway");
        type_key(&mut h);
        until(&mut h, |app| app.run_confirm.is_some());
        assert!(says(&h, "0.60 USD") || says(&h, "0.63 USD"), "{name}: asked again with the price");
        assert!(h.state().runs.as_ref().unwrap().jobs().is_empty(), "{name}");
    }
}

/// The engine quotes a card on a ComfyUI of one's own at 0 USD, which is a price of nothing.
#[test]
fn a_card_on_your_own_comfyui_is_free_wherever_its_price_is() {
    let (mut h, _) = at(LOCAL, &["bfl"], 0, WINDOW);
    let dir = tempfile::tempdir().unwrap();
    serve(&mut h, dir.path(), || Ok(()));
    h.state_mut().add_comfy_server("This computer", nodecraft_engine::provider_guide::LOCAL_COMFY, "").unwrap();
    checked(&mut h);
    h.state_mut().selection.only(N);
    until(&mut h, |app| app.prices.settled() && app.prices.shown(N) != crate::controls::Price::Pending);
    assert_eq!(h.state().prices.shown(N), crate::controls::Price::Free);
    assert_eq!(h.state().prices.changed().price(), Some("Free"), "the other card has its result");
    ask(&mut h, vec![N]);
    until(&mut h, |app| app.run_confirm.is_some());
    assert!(h.query_all_by_label("Free").count() > 0 && !says(&h, "0.00 USD"));
    h.get_by_role_and_label(Role::Button, "Generate now").click();
    until(&mut h, |app| app.runs.as_ref().unwrap().jobs().iter().any(|job| job.state.is_final()));
    h.state_mut().queue_open = true;
    h.run_steps(4);
    assert!(!says(&h, "0.00 USD est."), "nor in the queue");
}
