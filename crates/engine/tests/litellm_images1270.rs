//! An image model read from a LiteLLM server (#1270), from its list to the picture on the card: the
//! shipping catalog, provider setup and RunHost against fixture replies. Offline.
#![cfg(not(target_arch = "wasm32"))]
use base64::Engine as _;
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    model_catalogs,
    provider_routing::ProviderRouting,
    provider_setup::{HostEnv, make},
    run_host::{RunHost, RunNotice},
    secrets::{Account, MemoryStore, Secret, SecretStore},
    settings::ProviderSettings,
};
use nodecraft_exec::{
    cost::Charge,
    driver::{Runtime, TaskFuture},
};
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_nodes::generation::KIND;
use nodecraft_providers::{BoxFuture, ErrorKind, Http, HttpRequest, HttpResponse, ProviderError};
use nodecraft_types::{CanvasId, NodeId, ProjectId, Value};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
const C: CanvasId = CanvasId::from_bytes([70; 16]);
const CARD: NodeId = NodeId::from_bytes([71; 16]);
const KEY: &str = "sk-litellm-run-fixture-not-real";
/// How the server gives the image.
#[derive(Clone, Copy, PartialEq)]
enum Given {
    Data,
    Link,
    Lost,
}
const FILE: &str = "https://files.example/one.png?signature=fixture";
struct Server {
    given: Given,
    requests: Mutex<Vec<HttpRequest>>,
}
impl Http for Server {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("the key must not follow a redirect")
    }
    fn send_no_redirect(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let png = nodecraft_media::encode_png(64, 64, &vec![128; 64 * 64 * 4], &nodecraft_media::Limits::default()).unwrap();
        if r.url == FILE {
            assert!(r.headers.is_empty(), "the file's host never gets the key");
            return Box::pin(async move { Ok(HttpResponse { status: 200, headers: vec![], body: png }) });
        }
        let path = r.url.strip_prefix("https://litellm.example").expect("only the LiteLLM server is asked").to_owned();
        self.requests.lock().unwrap().push(r);
        Box::pin(async move {
            let body = match path.as_str() {
                "/v1/models" => json!({"data": [{"id": "team/flux-pro"}]}),
                "/model/info" => json!({"data": [{"model_name": "team/flux-pro", "model_info": {"mode": "image_generation"}}]}),
                "/v1/images/generations" if self.given == Given::Lost => return Err(ProviderError::new(ErrorKind::Network, "lost paid reply")),
                "/v1/images/generations" if self.given == Given::Link => json!({"created": 1, "data": [{"url": FILE}]}),
                "/v1/images/generations" => json!({"created": 1, "data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(png)}]}),
                other => panic!("asked {other}"),
            };
            Ok(HttpResponse { status: 200, headers: vec![("x-litellm-response-cost".into(), "0.04".into())], body: serde_json::to_vec(&body).unwrap() })
        })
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
fn run(given: Given) {
    let http = Arc::new(Server { given, requests: Mutex::default() });
    let keys = MemoryStore::default();
    keys.set(&Account::new("litellm").unwrap(), &Secret::new(KEY).unwrap()).unwrap();
    let settings = ProviderSettings { litellm_url: Some("https://litellm.example".into()), ..Default::default() };
    let env = HostEnv { keys: &keys, http: http.clone(), settings: &settings, now_ms: Arc::new(|| 0), progress: None };

    let snapshot = GenerationCatalog::builtin().unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([72; 16]), "Public LiteLLM fixture").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget { log: Arc::default(), budgets: Arc::default(), session: "litellm1270".into(), wall_clock_ms: Arc::new(|| 0) };
    let mut host = RunHost::new(Arc::new(Threads(Instant::now())), budget.clone());
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    let report = model_catalogs::finish(&mut session, 1, futures::executor::block_on(model_catalogs::fetch(&env)));
    assert_eq!((report.image, report.error), (1, None));

    let params = [("model".into(), Value::Text("litellm.team/flux-pro".into())), ("prompt".into(), Value::Text("A public harbour".into()))].into();
    let card = session.kinds().get(KIND).unwrap().instantiate_instance(CARD, Default::default(), &params).unwrap();
    session.dispatch("node.add", &json!({"canvas": C, "node": card})).unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(make("litellm-images", &env).unwrap()).unwrap();
    routing.select(CARD, "litellm-images", binding.target()).unwrap();
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);

    let mut request = json!({"canvas": C, "mode": "selected", "nodes": [CARD]});
    let quote = session.dispatch("run.quote", &request).unwrap();
    assert_eq!(quote["complete"], false, "its price isn't known: {quote}");
    assert!(session.dispatch("run.start", &request).is_err(), "which needs consent");
    request["accept"] = json!({"token": quote["token"], "amounts": {}, "partial": true, "unpriced_jobs": 1});
    session.dispatch("run.start", &request).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut notices = vec![];
    loop {
        notices.extend(host.pump(&mut session));
        if !host.is_busy() {
            break;
        }
        assert!(Instant::now() < deadline, "{notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    let history = session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap().history.clone();
    if given == Given::Lost {
        assert!(notices.iter().any(|n| matches!(n, RunNotice::Failed { .. })) && history.is_empty(), "{notices:?}");
    } else {
        assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: CARD }), "{notices:?}");
        let [Value::List(images)] = history.last().unwrap().outputs.as_slice() else { panic!("images") };
        assert!(matches!(images.as_slice(), [Value::Media(asset)] if asset.mime.as_str() == "image/png"));
        let log = budget.log.lock().unwrap();
        let entries: Vec<_> = log.entries().collect();
        assert_eq!((entries.len(), entries[0].cost.micros), (1, 40_000), "charged what the server reported");
        assert_ne!(entries[0].status, Charge::Unresolved);
    }
    let requests = http.requests.lock().unwrap();
    let sent: Vec<_> = requests.iter().filter(|request| request.url.ends_with("/images/generations")).collect();
    assert_eq!(sent.len(), 1, "a request that may have been billed is never sent again");
    let body: serde_json::Value = serde_json::from_slice(&sent[0].body).unwrap();
    assert_eq!((&body["model"], &body["prompt"]), (&json!("team/flux-pro"), &json!("A public harbour")));
    assert!(sent[0].headers.iter().any(|(name, value)| name == "Authorization" && value == &format!("Bearer {KEY}")));
}
#[test]
fn a_listed_image_model_draws_on_a_card_through_the_server() {
    run(Given::Data);
}
#[test]
fn an_image_given_as_a_link_reaches_the_card() {
    run(Given::Link);
}
#[test]
fn a_lost_paid_reply_is_not_sent_again() {
    run(Given::Lost);
}
