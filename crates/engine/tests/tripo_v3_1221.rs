//! Tripo's move to version 3 of its API (#1221): a card saved with the version Tripo switched off
//! says so before anything is quoted and takes its replacement only from `node.migrate`, and a task
//! an older NodeCraft created is followed to its result, never bought again. No live calls.
#![cfg(not(target_arch = "wasm32"))]
use futures::future::{AbortHandle, abortable};
use nodecraft_catalog::Catalog;
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    provider_routing::{ProviderRouting, RegisteredProvider},
    run_cmds::RunCatalog,
    run_host::{RunHost, RunNotice},
    run_journal::MemoryJournal,
};
use nodecraft_exec::{
    cost::{Basis, Charge, UsageLog},
    driver::{Runtime, TaskFuture},
    scheduler::RetryPolicy,
};
use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Generation, Node, Project};
use nodecraft_nodes::generation::MESH_KIND;
use nodecraft_providers::{
    BoxFuture, Http, HttpMethod, HttpRequest, HttpResponse, JobHandle, JobProgress, Provider, ProviderError, ProviderJob, Submission, secrets::Secret,
    tripo::Tripo,
};
use nodecraft_types::{AssetRef, Blake3, CanvasId, EdgeId, GenerationId, NodeId, ParamValues, ProjectId, TechniqueId, Unsigned, Value};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([61; 16]);
const CARD: NodeId = NodeId::from_bytes([1; 16]);
const PROJECT: ProjectId = ProjectId::from_bytes([62; 16]);
const MODEL: &str = "tripo.text-to-3d";
const OFF: &str = "v2.5-20250123";
const NOTICE: &str = "Model version v2.5 was switched off by its provider on 1 December 2026. Update the card to use v3.1, or choose another.";
const TASK: &str = "3b0c7a52-5d0e-4d43-9f3e-6a1d2c4b5e6f";
const LINK: &str = "https://tripo-data.cdn.example.com/result/model.glb?sig=abc";
const GLB: &[u8] = include_bytes!("../../providers/src/fal/fixtures/triangle.glb");

/// Each task on its own thread; `kill` aborts every task, as a process exit would.
#[derive(Default)]
struct Killable(Mutex<Vec<AbortHandle>>);
impl Killable {
    fn kill(&self) {
        for task in self.0.lock().unwrap().drain(..) {
            task.abort();
        }
    }
}
impl Runtime for Killable {
    fn spawn(&self, task: TaskFuture<()>) {
        let (task, handle) = abortable(task);
        self.0.lock().unwrap().push(handle);
        std::thread::spawn(move || {
            let _ = futures::executor::block_on(task);
        });
    }
    fn sleep(&self, _: u64) -> TaskFuture<()> {
        let (tx, rx) = futures::channel::oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            let _ = tx.send(());
        });
        Box::pin(async move {
            let _ = rx.await;
        })
    }
    fn now_ms(&self) -> u64 {
        0
    }
}

/// What the adapter of an older NodeCraft did: it created the task with version 2 and saved a
/// handle without a mark. The task runs on.
struct Older;
impl Provider for Older {
    fn id(&self) -> &str {
        "tripo"
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        assert_eq!(job.params.get("model_version"), Some(&json!(OFF)));
        Box::pin(async { Ok(Submission::Queued(JobHandle { remote_id: TASK.into(), data: json!({"v": 1, "type": "text_to_model"}) })) })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(async { Ok(JobProgress::Queued { position: None }) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
}

/// Tripo as it answers now: version 2 still knows the old task. Every request is noted.
#[derive(Default)]
struct Now(Mutex<Vec<(HttpMethod, String)>>);
impl Http for Now {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("legacy send must not run")
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.0.lock().unwrap().push((request.method, request.url.clone()));
        let body = if request.url == LINK {
            GLB.to_vec()
        } else if request.url == format!("https://api.tripo3d.ai/v2/openapi/task/{TASK}") {
            // The older name for the credits, and an amount other than the estimate.
            let data = json!({"task_id": TASK, "status": "success", "consumed_credit": 25, "output": {"pbr_model": LINK}});
            serde_json::to_vec(&json!({"code": 0, "data": data})).unwrap()
        } else {
            br#"{"code": 2001, "message": "no such task"}"#.to_vec()
        };
        Box::pin(async move { Ok(HttpResponse { status: 200, headers: vec![], body }) })
    }
}

/// The Tripo text model as an older NodeCraft offered it.
fn older_catalog() -> GenerationCatalog {
    let catalog = Catalog::from_toml(&format!(
        r#"[[model]]
id = "{MODEL}"
provider = "tripo"
provider_model = "text_to_model"
label = "Tripo text to 3D"
description = "As offered before the change"
quality = 4
latency_s = 90
pricing = {{ type = "per_call", price = "0.20 USD" }}
[[model.modes]]
id = "text-to-mesh"
output = "mesh"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
[[model.params.params]]
name = "model_version"
label = "Model version"
control = {{ type = "choice", options = [{{ value = "{OFF}", label = "v2.5" }}, {{ value = "v3.1-20260211", label = "v3.1" }}] }}
default = {{ type = "text", value = "{OFF}" }}
"#
    ))
    .unwrap();
    GenerationCatalog::new(RunCatalog::new(catalog).unwrap()).unwrap()
}
/// All three Tripo models exactly as the release before this change shipped them.
fn shipped_before() -> GenerationCatalog {
    GenerationCatalog::new(RunCatalog::new(Catalog::from_toml(include_str!("fixtures/tripo_before_v3.toml")).unwrap()).unwrap()).unwrap()
}
/// A project an older NodeCraft saved with one Tripo card at its defaults.
fn older_project() -> Project {
    let kinds = older_catalog().registry().unwrap();
    let params = [("model".into(), Value::Text(MODEL.into())), ("prompt".into(), Value::Text("A red chair".into()))].into();
    let card = kinds.get(MESH_KIND).unwrap().instantiate_instance(CARD, Default::default(), &params).unwrap();
    assert_eq!(card.params.get("model_version"), Some(&Value::Text(OFF.into())), "a card holds the version it was made with");
    let mut project = Project::new(PROJECT, "Saved with v2.5").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    Change::AddNode { canvas: C, node: card }.apply(&mut project).unwrap();
    project
}

struct Launch {
    session: Session,
    host: RunHost,
    runtime: Arc<Killable>,
    binding: RegisteredProvider,
    budget: JobBudget,
}
fn launch(snapshot: GenerationCatalog, provider: Arc<dyn Provider>, project: Project, journal: &MemoryJournal) -> Launch {
    let kinds = snapshot.registry().unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Default::default())),
        session: "tripo".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let runtime = Arc::new(Killable::default());
    let mut host = RunHost::new(runtime.clone(), budget.clone()).with_retry(RetryPolicy { max_attempts: 1, ..Default::default() });
    host.open_journal(Box::new(journal.clone())).unwrap();
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(provider).unwrap();
    routing.select(CARD, "tripo", binding.target()).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);
    Launch { session, host, runtime, binding, budget }
}
/// The app as it is now, over `http`.
fn now(http: &Arc<Now>, project: Project, journal: &MemoryJournal) -> Launch {
    let tripo = Tripo::new(Secret::new("tripo-fixture-key-not-real").unwrap(), http.clone());
    launch(GenerationCatalog::builtin().unwrap(), Arc::new(tripo), project, journal)
}
fn request() -> serde_json::Value {
    json!({"canvas": C, "mode": "selected", "nodes": [CARD]})
}
fn card(session: &Session) -> &nodecraft_graph::Node {
    session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap()
}
fn version(session: &Session) -> &Value {
    card(session).params.get("model_version").unwrap()
}
fn quoted(session: &mut Session) -> serde_json::Value {
    let quote = session.dispatch("run.quote", &request()).unwrap();
    assert_eq!(quote["allowed"], true, "{quote}");
    quote["totals"]["USD"]["micros"].clone()
}

#[test]
fn a_card_saved_with_the_switched_off_version_says_so_and_changes_only_when_asked() {
    let http = Arc::new(Now::default());
    let Launch { mut session, .. } = now(&http, older_project(), &MemoryJournal::default());
    let refused = |session: &mut Session| {
        let said = match session.dispatch("run.quote", &request()) {
            Ok(quote) => {
                assert_eq!(quote["allowed"], false, "{quote}");
                quote.to_string()
            }
            Err(error) => error.message,
        };
        assert!(said.contains(NOTICE), "{said}");
    };
    refused(&mut session);
    // The rest of the card can still be edited, and the card copied, and both keep the version.
    for (name, value) in [("prompt", Value::Text("A blue chair".into())), ("face_limit", Value::Unsigned(Unsigned(20_000)))] {
        session.dispatch("node.param_set", &json!({"canvas": C, "id": CARD, "name": name, "value": value})).unwrap();
    }
    let mut copy = card(&session).clone();
    copy.id = NodeId::from_bytes([2; 16]);
    session.dispatch("canvas.paste", &json!({"canvas": C, "nodes": [copy]})).unwrap();
    let both = json!({"canvas": C, "ids": [CARD, copy.id], "revision": session.revision(), "name": "face_limit", "value": Value::Unsigned(Unsigned(30_000))});
    session.dispatch("node.params_set_bulk", &both).unwrap();
    assert_eq!(version(&session), &Value::Text(OFF.into()));
    // It can't be chosen again.
    let again = json!({"canvas": C, "id": CARD, "name": "model_version", "value": {"type": "text", "value": OFF}});
    assert!(session.dispatch("node.param_set", &again).is_err());

    let migrate = json!({"canvas": C, "node": CARD});
    let said = json!(["Model version changed from v2.5, which its provider switched off, to v3.1."]);
    let mut dry = migrate.clone();
    dry["dry_run"] = json!(true);
    assert_eq!(session.dispatch("node.migrate", &dry).unwrap(), json!({"migrated": false, "pending": true, "disconnected": 0, "warnings": said}));
    assert_eq!(version(&session), &Value::Text(OFF.into()), "asking changes nothing");
    assert_eq!(session.dispatch("node.migrate", &migrate).unwrap(), json!({"migrated": true, "disconnected": 0, "warnings": said}));
    assert_eq!(version(&session), &Value::Text("v3.1-20260211".into()));
    assert_eq!(card(&session).params.get("face_limit"), Some(&Value::Unsigned(Unsigned(30_000))), "nothing else changes");
    assert_eq!(quoted(&mut session), json!(200_000), "at the price v2.5 was estimated at");
    assert_eq!(session.dispatch("node.migrate", &migrate).unwrap(), json!({"migrated": false, "warnings": []}));
    // One undo step puts it back.
    session.dispatch("edit.undo", &json!(null)).unwrap();
    assert_eq!(version(&session), &Value::Text(OFF.into()));
    refused(&mut session);
    // Any other version can be chosen on the card instead, and the price follows it.
    for (chosen, micros) in [("v3.5-20261108", 400_000), ("P2-20260801", 1_100_000), ("v3.0-20250812", 200_000)] {
        let choose = json!({"canvas": C, "id": CARD, "name": "model_version", "value": {"type": "text", "value": chosen}});
        session.dispatch("node.param_set", &choose).unwrap();
        assert_eq!(quoted(&mut session), json!(micros), "{chosen}");
    }
    assert!(http.0.lock().unwrap().is_empty(), "nothing was sent");
}

#[test]
fn a_new_card_uses_the_recommended_version_and_a_card_on_v3_1_is_left_alone() {
    let kinds = GenerationCatalog::builtin().unwrap().registry().unwrap();
    let kind = kinds.get(MESH_KIND).unwrap();
    for model in [MODEL, "tripo.image-to-3d", "tripo.multiview-to-3d"] {
        let new = kind.instantiate_instance(CARD, Default::default(), &[("model".into(), Value::Text(model.into()))].into()).unwrap();
        assert_eq!(new.params.get("model_version"), Some(&Value::Text("v3.5-20261108".into())), "{model}");
        let mut saved = new.clone();
        for version in ["v3.1-20260211", "v3.0-20250812"] {
            saved.params.insert("model_version".into(), Value::Text(version.into()));
            assert!(kind.prepare_migration(&saved).unwrap().is_none(), "{model} {version}");
            kind.validate_instance(&saved, true).unwrap();
        }
        saved.params.insert("model_version".into(), Value::Text(OFF.into()));
        let kept = kind.validate_instance(&saved, false).unwrap();
        assert_eq!(kept.values.get("model_version"), Some(&Value::Text(OFF.into())), "{model}: an old result stays the card's own");
        assert_eq!(kind.validate_instance(&saved, true).unwrap_err().message, NOTICE);
    }
}

#[test]
fn a_task_of_an_older_nodecraft_is_followed_on_version_2_and_charged_once() {
    let journal = MemoryJournal::default();
    let mut first = launch(older_catalog(), Arc::new(Older), older_project(), &journal);
    let quote = first.session.dispatch("run.quote", &request()).unwrap();
    let mut start = request();
    start["accept"] = json!({"token": quote["token"], "partial": false, "unpriced_jobs": 0, "amounts": {"USD": quote["totals"]["USD"]["micros"]}});
    first.session.dispatch("run.start", &start).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while journal.saved().is_none_or(|saved| saved.submitted.is_empty()) {
        first.host.pump(&mut first.session);
        assert!(Instant::now() < deadline, "the job's handle was never saved");
        std::thread::sleep(Duration::from_millis(1));
    }
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);
    assert_eq!(journal.saved().unwrap().submitted[0].handle.data, json!({"v": 1, "type": "text_to_model"}), "as an older NodeCraft wrote it");

    // The new NodeCraft opens the same project. Its card can't run again as it is, and its task is
    // followed all the same.
    let http = Arc::new(Now::default());
    let mut second = now(&http, project, &journal);
    assert!(second.host.has_waiting());
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    let mut notices = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while second.host.is_busy() {
        notices.extend(second.host.pump(&mut second.session));
        assert!(Instant::now() < deadline, "the followed task never ended: {notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    let sent = http.0.lock().unwrap().clone();
    let expected = [(HttpMethod::Get, format!("https://api.tripo3d.ai/v2/openapi/task/{TASK}")), (HttpMethod::Get, LINK.to_owned())];
    assert_eq!(sent, expected, "one status check on version 2 and the download; no new task");
    let log = second.budget.log.lock().unwrap().clone();
    let rows: Vec<_> = log.entries().map(|entry| (entry.cost.micros, entry.status, entry.basis)).collect();
    assert_eq!(rows, [(250_000, Charge::Actual, Some(Basis::Reported))], "charged once, what Tripo says it took");
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: CARD }), "{notices:?}");
    assert_eq!(card(&second.session).history.len(), 1);
    assert_eq!(version(&second.session), &Value::Text(OFF.into()));
    assert!(journal.saved().unwrap().submitted.is_empty());
}

/// A provider whose name a route needs; nothing may reach it.
struct Untouched(&'static str);
impl Provider for Untouched {
    fn id(&self) -> &str {
        self.0
    }
    fn submit<'a>(&'a self, _: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        panic!("nothing may be submitted")
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        panic!("nothing may be polled")
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        panic!("nothing may be cancelled")
    }
}
fn text(value: &str) -> Value {
    Value::Text(value.into())
}
fn made(kinds: &nodecraft_nodes::Registry, kind: &str, id: NodeId, params: &[(&str, Value)]) -> Node {
    let params: ParamValues = params.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
    kinds.get(kind).unwrap().instantiate_instance(id, Default::default(), &params).unwrap()
}
fn wire(id: u8, from: NodeId, to: NodeId, port: &str) -> Change {
    let end = |node, port: &str| Endpoint { node, port: port.into() };
    Change::Connect { canvas: C, edge: Edge { id: EdgeId::from_bytes([id; 16]), from: end(from, "out"), to: end(to, port), order: 0 } }
}
fn project(changes: impl IntoIterator<Item = Change>) -> Project {
    let mut project = Project::new(PROJECT, "Saved earlier").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    for change in changes {
        change.apply(&mut project).unwrap();
    }
    project
}

/// Tripo's version changed the choices, the default and the bounds of two settings. A model made
/// before is still what its card makes: it isn't out of date, so nothing buys it again.
#[test]
fn a_model_made_before_the_change_stays_current_and_is_not_bought_again() {
    let before = shipped_before().registry().unwrap();
    for model in [MODEL, "tripo.image-to-3d", "tripo.multiview-to-3d"] {
        for version in [OFF, "v3.0-20250812", "v3.1-20260211"] {
            for faces in [None, Some(20_000)] {
                let mut params = vec![("model", text(model)), ("model_version", text(version))];
                params.extend(faces.map(|faces| ("face_limit", Value::Unsigned(Unsigned(faces)))));
                let photo = NodeId::from_bytes([2; 16]);
                let mut saved = project([
                    Change::AddNode { canvas: C, node: made(&before, MESH_KIND, CARD, &params) },
                    Change::AddNode { canvas: C, node: made(&before, nodecraft_nodes::mesh::PHOTO, photo, &[]) },
                    wire(3, CARD, photo, "model"),
                ]);
                let hash = nodecraft_exec::staleness::input_hash(saved.canvases().get(&C).unwrap(), &before, CARD).unwrap();
                let asset = AssetRef { hash: Blake3::from_bytes([9; 32]), mime: "model/gltf-binary".parse().unwrap(), meta: Default::default() };
                let mut result = Generation::new(GenerationId::from_bytes([8; 16]), vec![Value::Media(asset)]);
                result.input_hash = Some(hash);
                let id = result.id;
                Change::AddGeneration { canvas: C, id: CARD, index: 0, generation: result }.apply(&mut saved).unwrap();
                Change::SetActiveGeneration { canvas: C, id: CARD, generation: Some(id) }.apply(&mut saved).unwrap();

                let http = Arc::new(Now::default());
                let Launch { mut session, .. } = now(&http, saved, &MemoryJournal::default());
                let stale = |session: &mut Session| session.dispatch("canvas.stale", &json!({"canvas": C})).unwrap()["nodes"].clone();
                assert_eq!(stale(&mut session), json!([]), "{model} {version} {faces:?}");
                // The photo runs from the model that is there: Tripo's card isn't part of the run, so
                // a switched-off version doesn't stop it.
                let quote = session.dispatch("run.quote", &json!({"canvas": C, "mode": "with_upstream", "nodes": [photo]})).unwrap();
                assert_eq!((&quote["allowed"], &quote["totals"]), (&json!(true), &json!({})), "{model} {version}: {quote}");
                let steps: Vec<_> = quote["steps"].as_array().unwrap().iter().map(|step| step["node"].clone()).collect();
                assert_eq!(steps, [json!(photo)], "{model} {version}");
                // Another version makes another model.
                let newer = json!({"canvas": C, "id": CARD, "name": "model_version", "value": text("v3.5-20261108")});
                session.dispatch("node.param_set", &newer).unwrap();
                assert_eq!(stale(&mut session), json!([CARD]), "{model} {version}");
            }
        }
    }
}

/// The versions make different numbers of faces. One over its version's number is refused while
/// nothing has run: not after the picture feeding the card was bought.
#[test]
fn a_face_limit_the_version_cannot_make_is_refused_before_anything_upstream_runs() {
    let kinds = GenerationCatalog::builtin().unwrap().registry().unwrap();
    let picture = NodeId::from_bytes([2; 16]);
    let quote = |version: &str, faces: u64| {
        let image = "bfl.flux-2-pro";
        let mut card = made(&kinds, MESH_KIND, CARD, &[("model", text("tripo.image-to-3d")), ("model_version", text(version))]);
        card.params.insert("face_limit".into(), Value::Unsigned(Unsigned(faces)));
        let saved = project([
            Change::AddNode { canvas: C, node: made(&kinds, "generation.image", picture, &[("model", text(image)), ("prompt", text("A red chair"))]) },
            Change::AddNode { canvas: C, node: card },
            wire(3, picture, CARD, "image"),
        ]);
        let http = Arc::new(Now::default());
        let Launch { mut session, .. } = now(&http, saved, &MemoryJournal::default());
        let mut routing = ProviderRouting::new();
        for (node, id) in [(picture, "bfl"), (CARD, "tripo")] {
            let binding = routing.bind_default(Arc::new(Untouched(id))).unwrap();
            routing.select(node, id, binding.target()).unwrap();
        }
        session.set_provider_routing(routing).unwrap();
        let quote = session.dispatch("run.quote", &json!({"canvas": C, "mode": "with_upstream", "nodes": [CARD]})).unwrap();
        (session, quote)
    };
    for (version, name, most, said) in [
        ("v3.5-20261108", "v3.5", 2_000_000, ""),
        ("v3.1-20260211", "v3.1", 1_500_000, "1,500,000"),
        ("v3.0-20250812", "v3.0", 1_000_000, "1,000,000"),
        ("P2-20260801", "P2", 50_000, "50,000"),
        ("P1-20260311", "P1", 20_000, "20,000"),
    ] {
        let (_, fits) = quote(version, most);
        assert_eq!(fits["allowed"], true, "{version}: {fits}");
        assert_eq!(fits["steps"].as_array().unwrap().len(), 2, "the picture and the model: {fits}");
        if said.is_empty() {
            continue; // The control itself ends there.
        }
        let (mut session, over) = quote(version, most + 1_000);
        assert_eq!((&over["allowed"], &over["steps"]), (&json!(false), &json!([])), "{version}: {over}");
        let why = format!("Model version {name} makes at most {said} faces. Lower the face limit, or choose another version.");
        assert!(over.to_string().contains(&why), "{over}");
        // Cards saved like that can still be edited, and put right.
        let mut copy = card(&session).clone();
        copy.id = NodeId::from_bytes([4; 16]);
        session.dispatch("canvas.paste", &json!({"canvas": C, "nodes": [copy]})).unwrap();
        let one = |name: &str, value: Value| json!({"canvas": C, "id": CARD, "name": name, "value": value});
        let both = |session: &Session, name: &str, value: Value| json!({"canvas": C, "ids": [CARD, copy.id], "revision": session.revision(), "name": name, "value": value});
        session.dispatch("node.param_set", &one("model_seed", Value::Unsigned(Unsigned(7)))).unwrap();
        for (name, value) in [("texture_seed", Value::Unsigned(Unsigned(7))), ("model_version", text("v3.5-20261108"))] {
            let edit = both(&session, name, value);
            session.dispatch("node.params_set_bulk", &edit).unwrap();
        }
        // Going back is refused where it is chosen, with the same words.
        assert_eq!(session.dispatch("node.param_set", &one("model_version", text(version))).unwrap_err().message, why);
        let back = both(&session, "model_version", text(version));
        assert_eq!(session.dispatch("node.params_set_bulk", &back).unwrap_err().message, why);
    }
}

/// A Technique published while v2.5 was the default can still be placed. It never takes another
/// version by itself: its setting starts empty, and a run says why until one is chosen.
#[test]
fn a_technique_published_with_the_switched_off_version_is_placed_and_asks_for_another() {
    let (version, placed) = (CanvasId::from_bytes([70; 16]), NodeId::from_bytes([71; 16]));
    let journal = MemoryJournal::default();
    let mut first = launch(shipped_before(), Arc::new(Older), older_project(), &journal);
    let publish = json!({"canvas": C, "published": version, "seed": NodeId::from_bytes([72; 16]), "technique": TechniqueId::from_bytes([73; 16]),
        "name": "Chair", "inputs": [], "outputs": [{"node": CARD, "name": "Model"}],
        "params": [{"node": CARD, "param": "model_version", "name": "Model version"}, {"node": CARD, "param": "prompt", "name": "Prompt"}]});
    first.session.dispatch("technique.publish", &publish).unwrap();
    let project = first.session.document().clone();
    drop(first);

    let http = Arc::new(Now::default());
    let Launch { mut session, .. } = now(&http, project, &MemoryJournal::default());
    session.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": placed, "pos": {"x": 0.0, "y": 0.0}})).unwrap();
    let params = |session: &Session| session.document().canvases().get(&C).unwrap().nodes().get(&placed).unwrap().params.clone();
    assert_eq!(params(&session), [("prompt".to_owned(), text("A red chair"))].into(), "no version is chosen for the person");
    route_inner(&mut session);
    let run = json!({"canvas": C, "mode": "selected", "nodes": [placed]});
    let quote = session.dispatch("run.quote", &run).unwrap();
    assert_eq!(quote["allowed"], false, "{quote}");
    assert!(quote.to_string().contains(NOTICE), "{quote}");
    // Choosing a version on the placed card is all it takes, and its price is shown.
    let choose = json!({"canvas": C, "id": placed, "name": "model_version", "value": text("v3.1-20260211")});
    session.dispatch("node.param_set", &choose).unwrap();
    let quote = session.dispatch("run.quote", &run).unwrap();
    assert_eq!((&quote["allowed"], &quote["totals"]["USD"]["micros"]), (&json!(true), &json!(200_000)), "{quote}");
    // Upgrading takes the same path and keeps what was chosen.
    session.dispatch("technique.upgrade", &json!({"canvas": C, "node": placed, "version": version})).unwrap();
    assert_eq!(params(&session).get("model_version"), Some(&text("v3.1-20260211")));
    assert!(http.0.lock().unwrap().is_empty(), "nothing was sent");
}

/// Chooses the provider for the cards inside the placed Techniques.
fn route_inner(session: &mut Session) {
    let canvas = session.document().canvases().get(&C).unwrap();
    let expanded = nodecraft_exec::technique::expand(session.document().canvases(), canvas, session.kinds()).unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(Untouched("tripo"))).unwrap();
    for inner in expanded.inner.keys() {
        routing.select(*inner, "tripo", binding.target()).unwrap();
    }
    session.set_provider_routing(routing).unwrap();
}

/// The Technique's fields for `technique.check` and `technique.publish`: the chair, with these settings.
fn chair(params: &[(&str, &str)]) -> serde_json::Value {
    let params: Vec<_> = params.iter().map(|(param, name)| json!({"node": CARD, "param": param, "name": name})).collect();
    json!({"canvas": C, "technique": TechniqueId::from_bytes([73; 16]), "name": "Chair", "outputs": [{"node": CARD, "name": "Model"}], "params": params})
}
fn publish(session: &mut Session, published: CanvasId, mut fields: serde_json::Value) -> Result<serde_json::Value, nodecraft_types::Error> {
    fields["published"] = json!(published);
    fields["seed"] = json!(NodeId::from_bytes([72; 16]));
    session.dispatch("technique.publish", &fields)
}
fn check(session: &mut Session, fields: &serde_json::Value) -> serde_json::Value {
    session.dispatch("technique.check", fields).unwrap()
}

/// A card on the switched-off version can't run, so it isn't published. The draft and the check say
/// so of the setting that holds it, and nothing is chosen for the person.
#[test]
fn a_switched_off_version_is_refused_beside_its_setting_and_never_replaced_unasked() {
    let http = Arc::new(Now::default());
    let Launch { mut session, .. } = now(&http, older_project(), &MemoryJournal::default());
    let drafted = session.dispatch("technique.draft", &json!({"canvas": C})).unwrap();
    let choices = drafted["params"].as_array().unwrap();
    let choice = |name: &str| choices.iter().find(|choice| choice["param"] == json!(name)).unwrap_or_else(|| panic!("no {name}: {drafted}"));
    assert_eq!(choice("model_version")["problem"], json!(NOTICE));
    assert_eq!(choice("model_version")["example"], serde_json::Value::Null, "not another version, as if it were on that");
    assert_eq!((&choice("prompt")["example"], &choice("prompt")["problem"]), (&json!("A red chair"), &serde_json::Value::Null));
    assert_eq!(choice("face_limit")["problem"], serde_json::Value::Null, "the other settings are offered as before");

    let exposed = chair(&[("prompt", "Prompt"), ("model_version", "Version")]);
    let said = check(&mut session, &exposed);
    assert_eq!(said["issues"], json!([{"message": NOTICE, "part": "params", "index": 1, "node": CARD}]), "{said}");
    assert_eq!((&said["ok"], &said["price"], &said["jobs"]), (&json!(false), &json!(null), &json!(null)), "nothing that can't run has a price");
    // A setting that isn't exposed is said of its card.
    let inside = check(&mut session, &chair(&[("prompt", "Prompt")]));
    assert_eq!((&inside["issues"][0]["part"], &inside["issues"][0]["node"]), (&json!("cards"), &json!(CARD)), "{inside}");
    assert!(inside["issues"][0]["message"].as_str().unwrap().contains(NOTICE), "{inside}");
    let version = CanvasId::from_bytes([70; 16]);
    let revision = session.revision();
    assert!(publish(&mut session, version, exposed.clone()).unwrap_err().message.contains(NOTICE));
    assert_eq!((session.revision(), chosen(&session)), (revision, OFF), "nothing changed");

    // Its person takes the replacement, and one use costs what a run of a placed card is quoted at.
    session.dispatch("node.migrate", &json!({"canvas": C, "node": CARD})).unwrap();
    let said = check(&mut session, &exposed);
    assert_eq!((&said["ok"], &said["price"]["totals"]["USD"]["micros"], &said["price"]["complete"]), (&json!(true), &json!(200_000), &json!(true)), "{said}");
    publish(&mut session, version, exposed).unwrap();
    let placed = NodeId::from_bytes([71; 16]);
    session.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": placed, "pos": {"x": 0.0, "y": 0.0}})).unwrap();
    route_inner(&mut session);
    let quote = session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [placed]})).unwrap();
    assert_eq!(quote["totals"]["USD"]["micros"], said["price"]["totals"]["USD"]["micros"], "{quote}");
    assert!(http.0.lock().unwrap().is_empty(), "nothing was sent");
}
fn chosen(session: &Session) -> &str {
    match version(session) {
        Value::Text(version) => version,
        other => panic!("{other:?}"),
    }
}

/// A limit the version can't make is a check of the model's contract: it refuses a run, so it
/// refuses publishing, in the same words, and is settled on the card.
#[test]
fn a_face_limit_its_version_cannot_make_is_not_published() {
    let http = Arc::new(Now::default());
    let Launch { mut session, .. } = now(&http, older_project(), &MemoryJournal::default());
    let set = |session: &mut Session, name: &str, value: Value| {
        session.dispatch("node.param_set", &json!({"canvas": C, "id": CARD, "name": name, "value": value})).unwrap();
    };
    set(&mut session, "model_version", text("v3.5-20261108"));
    set(&mut session, "face_limit", Value::Unsigned(Unsigned(1_600_000)));
    let mut saved = card(&session).clone();
    saved.params.insert("model_version".into(), text("v3.1-20260211"));
    let mut document = session.document().clone();
    Change::SetNode { canvas: C, node: saved }.apply(&mut document).unwrap();
    let Launch { mut session, .. } = now(&http, document, &MemoryJournal::default());
    let fields = chair(&[("face_limit", "Most faces")]);
    let drafted = session.dispatch("technique.draft", &json!({"canvas": C})).unwrap();
    assert!(
        drafted["params"].as_array().unwrap().iter().any(|choice| choice["param"] == json!("face_limit") && choice["example"] == json!("1600000")),
        "{drafted}"
    );
    let said = check(&mut session, &fields);
    assert!(said["issues"][0]["message"].as_str().is_some_and(|said| said.contains("Model version v3.1 makes at most 1,500,000 faces.")), "{said}");
    assert!(publish(&mut session, CanvasId::from_bytes([70; 16]), fields.clone()).is_err());
    set(&mut session, "face_limit", Value::Unsigned(Unsigned(1_500_000)));
    assert_eq!(check(&mut session, &fields)["ok"], json!(true));
}

/// Cards that use a version published with v2.5 have it as their value. The next version no longer
/// takes it: that is said, with what an upgrade gives them, before anyone upgrades.
#[test]
fn upgrading_uses_off_a_switched_off_version_is_said_first() {
    let (first, second, technique) = (CanvasId::from_bytes([70; 16]), CanvasId::from_bytes([74; 16]), TechniqueId::from_bytes([73; 16]));
    let exposed = chair(&[("model_version", "Version")]);
    let mut before = launch(shipped_before(), Arc::new(Older), older_project(), &MemoryJournal::default());
    publish(&mut before.session, first, exposed.clone()).unwrap();
    let placed = [NodeId::from_bytes([71; 16]), NodeId::from_bytes([75; 16])];
    for id in placed {
        before.session.dispatch("technique.place", &json!({"canvas": C, "version": first, "id": id, "pos": {"x": 0.0, "y": 0.0}})).unwrap();
    }
    let own = json!({"canvas": C, "id": placed[1], "name": "version", "value": text("v3.1-20260211")});
    before.session.dispatch("node.param_set", &own).unwrap();
    let project = before.session.document().clone();
    drop(before);

    let http = Arc::new(Now::default());
    let Launch { mut session, .. } = now(&http, project, &MemoryJournal::default());
    // A placed card is a card like any other: published inside another Technique, its setting is
    // what holds the choice.
    let mut around = json!({"canvas": C, "name": "Around", "outputs": [{"node": placed[0]}], "params": [{"node": placed[0], "param": "version"}]});
    let said = check(&mut session, &around);
    let issue = &said["issues"][0];
    assert_eq!((&issue["part"], &issue["index"], &issue["node"]), (&json!("params"), &json!(0), &json!(placed[0])), "{said}");
    assert_eq!(issue["message"], json!("“Version” is on a choice its provider switched off. Choose another on the card."));
    around["outputs"][0]["node"] = json!(placed[1]);
    around["params"][0]["node"] = json!(placed[1]);
    assert_eq!(check(&mut session, &around)["problems"].as_array().unwrap().iter().filter(|said| said.to_string().contains("switched off")).count(), 0);

    let choose = json!({"canvas": C, "id": CARD, "name": "model_version", "value": text("v3.5-20261108")});
    session.dispatch("node.param_set", &choose).unwrap();
    let next = session.dispatch("technique.draft", &json!({"canvas": C, "technique": technique})).unwrap();
    assert_eq!((&next["missing"], &next["draft"]["params"][0]["key"]), (&json!([]), &json!("version")), "{next}");
    let said = check(&mut session, &next["draft"]);
    let lost: Vec<_> = said["changes"].as_array().unwrap().iter().filter(|change| change["affected"] != json!(0)).collect();
    assert_eq!(lost.len(), 1, "{said}");
    assert_eq!(
        lost[0]["message"],
        json!("The setting “Version” no longer takes the value 1 card using this Technique has for it; upgrading sets it to “v3.5”.")
    );
    publish(&mut session, second, next["draft"].clone()).unwrap();
    let done = session.dispatch("technique.upgrade_all", &json!({"version": second})).unwrap();
    assert_eq!((done["nodes"].as_array().unwrap().len(), &done["dropped_params"]), (2, &json!(1)), "{done}");
    let version = |id: NodeId| session.document().canvases()[&C].nodes()[&id].params.get("version").cloned();
    assert_eq!((version(placed[0]), version(placed[1])), (Some(text("v3.5-20261108")), Some(text("v3.1-20260211"))), "a value that is still taken stays");
    assert!(http.0.lock().unwrap().is_empty(), "nothing was sent");
}
