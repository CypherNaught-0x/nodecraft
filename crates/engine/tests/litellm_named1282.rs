//! A LiteLLM server saved as a named key and nowhere else (#1282), from its list to the picture on a card
//! that was given one of its models. Offline.
#![cfg(not(target_arch = "wasm32"))]
use base64::Engine as _;
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    model_catalogs,
    named_keys::NamedKey,
    provider_setup::{HostEnv, ProviderSetup, Readiness, make, slot_for},
    run_host::{RunHost, RunNotice},
    secrets::{Account, MemoryStore, Secret, SecretStore},
    settings::ProviderSettings,
};
use nodecraft_exec::driver::{Runtime, TaskFuture};
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_nodes::generation::KIND;
use nodecraft_providers::{BoxFuture, Http, HttpRequest, HttpResponse, ProviderError};
use nodecraft_types::{CanvasId, NodeId, ProjectId};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const C: CanvasId = CanvasId::from_bytes([80; 16]);
const CARD: NodeId = NodeId::from_bytes([81; 16]);
const KEY: &str = "sk-litellm-studio-fixture-not-real";
const HOST: &str = "https://studio.example";

/// The studio's server, which takes the studio's key only.
#[derive(Default)]
struct Server(Mutex<Vec<String>>);
impl Http for Server {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("the key must not follow a redirect")
    }
    fn send_no_redirect(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let path = r.url.strip_prefix(HOST).expect("only the studio's server is asked").to_owned();
        assert!(r.headers.iter().any(|(name, value)| name == "Authorization" && value == &format!("Bearer {KEY}")), "{path}");
        self.0.lock().unwrap().push(path.clone());
        let png = nodecraft_media::encode_png(64, 64, &vec![128; 64 * 64 * 4], &nodecraft_media::Limits::default()).unwrap();
        let body = match path.as_str() {
            "/v1/models" => json!({"data": [{"id": "team/flux-pro"}]}),
            "/model/info" => json!({"data": [{"model_name": "team/flux-pro", "model_info": {"mode": "image_generation"}}]}),
            "/v1/images/generations" => json!({"created": 1, "data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(png)}]}),
            other => panic!("asked {other}"),
        };
        Box::pin(async move { Ok(HttpResponse { status: 200, headers: vec![], body: serde_json::to_vec(&body).unwrap() }) })
    }
}

struct Threads(Instant);
impl Runtime for Threads {
    fn spawn(&self, task: TaskFuture<()>) {
        std::thread::spawn(move || futures::executor::block_on(task));
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            let _ = tx.send(());
        });
        Box::pin(async move {
            let _ = rx.await;
        })
    }
    fn now_ms(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

#[test]
fn a_server_saved_as_a_named_key_offers_its_image_models_and_runs_them() {
    let http = Arc::new(Server::default());
    let keys = MemoryStore::default();
    keys.set(&Account::new("litellm:key:studio").unwrap(), &Secret::new(KEY).unwrap()).unwrap();
    let settings =
        ProviderSettings { keys: vec![NamedKey { provider: "litellm".into(), name: "studio".into(), url: Some(HOST.into()) }], ..Default::default() };
    let env = HostEnv { keys: &keys, http: http.clone(), settings: &settings, now_ms: Arc::new(|| 0), progress: None };

    let snapshot = GenerationCatalog::builtin().unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([82; 16]), "Public LiteLLM fixture").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget { log: Arc::default(), budgets: Arc::default(), session: "litellm1282".into(), wall_clock_ms: Arc::new(|| 0) };
    let mut host = RunHost::new(Arc::new(Threads(Instant::now())), budget);
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);

    let report = model_catalogs::finish(&mut session, 1, futures::executor::block_on(model_catalogs::fetch(&env)));
    assert_eq!((report.image, report.error), (1, None), "the server is asked with the named key");
    assert!(session.generation_catalog().unwrap().model(KIND, "litellm.team/flux-pro").is_some());

    session.dispatch("node.create", &json!({"canvas": C, "id": CARD, "kind": KIND, "pos": {"x": 0, "y": 0}})).unwrap();
    let prompt = nodecraft_types::Value::Text("A public harbour".into());
    session.dispatch("node.param_set", &json!({"canvas": C, "id": CARD, "name": "prompt", "value": prompt})).unwrap();
    let mut change = json!({"canvas": C, "nodes": [CARD], "model": "litellm.team/flux-pro"});
    let preview = session.dispatch("node.model_preview", &change).unwrap();
    change["expected_revision"] = json!(session.revision());
    change["preview_binding"] = preview["binding"].clone();
    session.dispatch("node.set_model", &change).unwrap();
    let slot = slot_for("litellm-images", session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap(), &settings);
    assert_eq!(slot, "litellm-images@studio", "the card got the key that offers its model");
    // The plain adapter has no server, as nothing but the named key is set up.
    assert!(make("litellm-images", &env).is_err());
    let mut setup = ProviderSetup::default();
    assert_eq!(setup.ensure(&slot, |slot| make(slot, &env)), &Readiness::Ready);
    let routing = setup.routing_for([(CARD, slot.as_str())], &settings).unwrap();
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);

    let mut request = json!({"canvas": C, "mode": "selected", "nodes": [CARD]});
    let quote = session.dispatch("run.quote", &request).unwrap();
    assert_eq!(quote["blocked"], serde_json::Value::Null, "{quote}");
    assert!(session.dispatch("run.start", &request).is_err(), "an unknown price still needs consent");
    request["accept"] = json!({"token": quote["token"], "amounts": {}, "partial": true, "unpriced_jobs": 1});
    session.dispatch("run.start", &request).unwrap();
    let (deadline, mut notices) = (Instant::now() + Duration::from_secs(20), vec![]);
    loop {
        notices.extend(host.pump(&mut session));
        if !host.is_busy() {
            break;
        }
        assert!(Instant::now() < deadline, "{notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: CARD }), "{notices:?}");
    assert_eq!(http.0.lock().unwrap().iter().filter(|path| path.ends_with("/images/generations")).count(), 1);
}
