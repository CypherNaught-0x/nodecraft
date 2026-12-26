//! What `run.quote` says a card's last run cost (#1284): of a whole run, never of the part of one that is
//! charged so far. Offline.
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    model_catalogs,
    provider_routing::ProviderRouting,
    provider_setup::{HostEnv, make},
    run_host::RunHost,
    secrets::{Account, MemoryStore, Secret, SecretStore},
    settings::ProviderSettings,
};
use nodecraft_exec::driver::{Runtime, TaskFuture};
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_nodes::generation::KIND;
use nodecraft_providers::{BoxFuture, Http, HttpRequest, HttpResponse, ProviderError};
use nodecraft_types::{CanvasId, NodeId, ProjectId, Value};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const C: CanvasId = CanvasId::from_bytes([84; 16]);
const CARD: NodeId = NodeId::from_bytes([85; 16]);

/// Its first picture costs 0.01 USD, its second 0.02 USD and so on. Every second one waits for `free`.
#[derive(Default)]
struct Server {
    drawn: AtomicUsize,
    free: Arc<AtomicBool>,
}
impl Http for Server {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("the key must not follow a redirect")
    }
    fn send_no_redirect(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        use base64::Engine as _;
        let png = nodecraft_media::encode_png(64, 64, &vec![128; 64 * 64 * 4], &nodecraft_media::Limits::default()).unwrap();
        let (mut cost, mut waits) = (0, false);
        let body = match r.url.strip_prefix("https://litellm.example").unwrap() {
            "/v1/models" => json!({"data": [{"id": "paint"}]}),
            "/model/info" => json!({"data": [{"model_name": "paint", "model_info": {"mode": "image_generation"}}]}),
            "/v1/images/generations" => {
                cost = self.drawn.fetch_add(1, Ordering::SeqCst) + 1;
                waits = cost % 2 == 0;
                json!({"created": 1, "data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(png)}]})
            }
            other => panic!("asked {other}"),
        };
        let free = Arc::clone(&self.free);
        Box::pin(async move {
            std::future::poll_fn(|cx| {
                if !waits || free.load(Ordering::SeqCst) {
                    return std::task::Poll::Ready(());
                }
                cx.waker().wake_by_ref();
                std::thread::sleep(Duration::from_millis(1));
                std::task::Poll::Pending
            })
            .await;
            Ok(HttpResponse { status: 200, headers: vec![("x-litellm-response-cost".into(), format!("0.0{cost}"))], body: serde_json::to_vec(&body).unwrap() })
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

fn pump_until(host: &mut RunHost, session: &mut Session, done: impl Fn(&RunHost, &Session) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let notices = host.pump(session);
        if done(host, session) {
            return;
        }
        assert!(Instant::now() < deadline, "{notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_run_that_goes_on_isnt_the_last_one_yet() {
    let http = Arc::new(Server::default());
    let keys = MemoryStore::default();
    keys.set(&Account::new("litellm").unwrap(), &Secret::new("sk-litellm-fixture-not-real").unwrap()).unwrap();
    let settings = ProviderSettings { litellm_url: Some("https://litellm.example".into()), ..Default::default() };
    let env = HostEnv { keys: &keys, http: http.clone(), settings: &settings, now_ms: Arc::new(|| 0), progress: None };

    let snapshot = GenerationCatalog::builtin().unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([86; 16]), "Public LiteLLM fixture").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let clock = AtomicUsize::new(0);
    let wall_clock_ms = Arc::new(move || u64::try_from(clock.fetch_add(1, Ordering::SeqCst)).unwrap());
    let budget = JobBudget { log: Arc::default(), budgets: Arc::default(), session: "litellm1284".into(), wall_clock_ms };
    let mut host = RunHost::new(Arc::new(Threads(Instant::now())), budget);
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    assert_eq!(model_catalogs::finish(&mut session, 1, futures::executor::block_on(model_catalogs::fetch(&env))).image, 1);

    let params = [("model".into(), Value::Text("litellm.paint".into())), ("prompt".into(), Value::Text("A public harbour".into()))].into();
    let card = session.kinds().get(KIND).unwrap().instantiate_instance(CARD, Default::default(), &params).unwrap();
    session.dispatch("node.add", &json!({"canvas": C, "node": card})).unwrap();
    session.dispatch("node.variations_set", &json!({"canvas": C, "id": CARD, "count": 2})).unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(make("litellm-images", &env).unwrap()).unwrap();
    routing.select(CARD, "litellm-images", binding.target()).unwrap();
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);

    let request = json!({"canvas": C, "mode": "selected", "nodes": [CARD]});
    let last = |session: &mut Session| {
        let quote = session.dispatch("run.quote", &request).unwrap();
        let last = &quote["usual"][0]["last"];
        assert!(quote["usual"][0].is_object(), "{quote}");
        (last["micros"].as_u64(), last["whole"].as_bool())
    };
    // Two runs of two pictures: 0.01 and 0.02 USD, then 0.03 and 0.04 USD.
    for (before, first, after) in [((None, None), 1, 30_000), ((Some(30_000), Some(true)), 3, 70_000)] {
        http.free.store(false, Ordering::SeqCst);
        let mut start = request.clone();
        let quote = session.dispatch("run.quote", &request).unwrap();
        start["accept"] = json!({"token": quote["token"], "amounts": {}, "partial": true, "unpriced_jobs": 2});
        session.dispatch("run.start", &start).unwrap();
        pump_until(&mut host, &mut session, |_, session| session.usage_log().is_some_and(|log| log.entries().count() == first));
        assert!(host.is_busy());
        assert_eq!(last(&mut session), before, "one of two pictures is charged");
        http.free.store(true, Ordering::SeqCst);
        pump_until(&mut host, &mut session, |host, _| !host.is_busy());
        assert_eq!(last(&mut session), (Some(after), Some(true)));
    }
}
