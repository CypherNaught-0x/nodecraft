//! A model its provider switches off: still offered the day before, refused from the day on before
//! anything is sent, and its saved card moved to the replacement by the ordinary model change.
//! Offline: a transport that counts what it is asked to send.
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_engine::{
    Session,
    calendar::Calendar,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    provider_routing::ProviderRouting,
    run_host::{RunHost, RunNotice},
};
use nodecraft_exec::{
    driver::{Runtime, TaskFuture},
    scheduler::RetryPolicy,
};
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_nodes::generation::AUDIO_KIND;
use nodecraft_providers::{
    BoxFuture, ErrorKind, Http, HttpRequest, HttpResponse, ProviderError,
    openai_audio::{
        OpenAiAudio,
        socket::{Socket, Sockets},
    },
    secrets::Secret,
};
use nodecraft_types::{CanvasId, NodeId, Number, ProjectId, Value};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const C: CanvasId = CanvasId::from_bytes([52; 16]);
const CARD: NodeId = NodeId::from_bytes([1; 16]);
const OLD: &str = "openai-audio.mini-tts";
const NEW: &str = "openai-audio.realtime-mini";
const OVER: &str = "OpenAI speech was switched off by its provider on 6 January 2027. Switch to OpenAI Realtime speech.";

#[derive(Default)]
struct Counting(AtomicUsize);
impl Counting {
    fn refuse<T>(&self) -> Result<T, ProviderError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(ProviderError::new(ErrorKind::Network, "offline"))
    }
}
impl Http for Counting {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let reply = self.refuse();
        Box::pin(async { reply })
    }
}
impl Sockets for Counting {
    fn open(&self, _: String, _: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Socket>, ProviderError>> {
        let reply = self.refuse();
        Box::pin(async { reply })
    }
}
/// Never asked to run anything here.
struct Idle;
impl Runtime for Idle {
    fn spawn(&self, _: TaskFuture<()>) {
        panic!("nothing may run");
    }
    fn sleep(&self, _: u64) -> TaskFuture<()> {
        Box::pin(async {})
    }
    fn now_ms(&self) -> u64 {
        0
    }
}

/// A project saved with the old speech model, opened on `day`.
fn session(day: &str) -> (Session, Arc<Counting>, RunHost) {
    let snapshot = GenerationCatalog::builtin().unwrap();
    let kinds = snapshot.registry().unwrap();
    let params = [
        ("model".into(), Value::Text(OLD.into())),
        ("prompt".into(), Value::Text("A paper boat.".into())),
        ("voice".into(), Value::Text("cedar".into())),
        ("speed".into(), Value::Number(Number::new(1.25).unwrap())),
        ("instructions".into(), Value::Text("Softly".into())),
    ]
    .into();
    let card = kinds.get(AUDIO_KIND).unwrap().instantiate_instance(CARD, Default::default(), &params).unwrap();
    let mut project = Project::new(ProjectId::from_bytes([52; 16]), "Saved with a retired model").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    Change::AddNode { canvas: C, node: card }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget { log: Arc::default(), budgets: Arc::default(), session: "retire".into(), wall_clock_ms: Arc::new(|| 0) };
    let host = RunHost::new(Arc::new(Idle), budget).with_retry(RetryPolicy { max_attempts: 3, base_delay_ms: 1, max_delay_ms: 2 });
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    host.register_estimates(&mut services).unwrap();
    let transport = Arc::new(Counting::default());
    let mut routing = ProviderRouting::new();
    let adapter = OpenAiAudio::new(Secret::new("fixture-not-real").unwrap(), transport.clone()).with_sockets(transport.clone());
    let binding = routing.bind_default(Arc::new(adapter)).unwrap();
    routing.select(CARD, "openai-audio", binding.target()).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);
    show(&mut session, day);
    (session, transport, host)
}
fn show(session: &mut Session, day: &str) {
    session.swap_resource(Some(Calendar::fixed(day.parse().unwrap())));
}
fn request() -> serde_json::Value {
    json!({"canvas": C, "mode": "selected", "nodes": [CARD]})
}

#[test]
fn a_model_runs_until_its_last_day_and_is_refused_after_it_before_anything_is_sent() {
    let (mut session, sent, mut host) = session("2027-01-05");
    let quote = session.dispatch("run.quote", &request()).unwrap();
    assert_eq!(quote["allowed"], true, "{quote}");
    let before = session.retiring(OLD).unwrap();
    assert!(!before.over);
    assert_eq!(before.notice, "OpenAI speech stops working on 6 January 2027. Switch to OpenAI Realtime speech before then.");
    assert_eq!(before.replacement.as_deref(), Some(NEW));

    // The day comes between the quote and the start: the accepted quote doesn't send anything.
    show(&mut session, "2027-01-07");
    let mut start = request();
    start["accept"] = json!({"token": quote["token"], "amounts": {}, "partial": true, "unpriced_jobs": 1});
    for (command, request) in [("run.start", &start), ("run.quote", &request())] {
        assert_eq!(session.dispatch(command, request).unwrap_err().message, OVER, "{command}");
    }
    // An estimate is answered by the host, so its refusal comes as the notice.
    let asked = session.dispatch("run.estimate", &request()).unwrap()["request"].as_u64().unwrap();
    let notices = host.pump(&mut session);
    assert!(notices.contains(&RunNotice::NotEstimated { request: asked, reason: OVER.into() }), "{notices:?}");
    assert_eq!(sent.0.load(Ordering::SeqCst), 0, "nothing reached the provider");
    assert!(session.retiring(OLD).unwrap().over);
    assert_eq!(session.retiring(NEW), None);

    // Nor can a card be switched to it.
    let error = session.dispatch("node.model_preview", &json!({"canvas": C, "nodes": [CARD], "model": OLD})).unwrap_err();
    assert_eq!(error.message, OVER);
}

#[test]
fn a_saved_card_moves_to_the_replacement_with_its_settings() {
    let (mut session, ..) = session("2027-01-07");
    let node = |session: &Session| session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap().clone();
    assert_eq!(node(&session).params.get("model"), Some(&Value::Text(OLD.into())), "the project opens with what it was saved with");
    let to = session.retiring(OLD).unwrap().replacement.unwrap();
    let preview = session.dispatch("node.model_preview", &json!({"canvas": C, "nodes": [CARD], "model": to})).unwrap();
    assert_eq!(preview["targets"][0]["dropped"], json!([]), "{preview}");
    let apply = json!({"canvas": C, "nodes": [CARD], "model": to, "expected_revision": preview["revision"], "preview_binding": preview["binding"]});
    session.dispatch("node.set_model", &apply).unwrap();
    let after = node(&session);
    for (name, value) in [
        ("model", Value::Text(NEW.into())),
        ("prompt", Value::Text("A paper boat.".into())),
        ("voice", Value::Text("cedar".into())),
        ("speed", Value::Number(Number::new(1.25).unwrap())),
        ("instructions", Value::Text("Softly".into())),
    ] {
        assert_eq!(after.params.get(name), Some(&value), "{name}");
    }
    let quote = session.dispatch("run.quote", &request()).unwrap();
    assert_eq!(quote["allowed"], true, "{quote}");
}

#[test]
fn a_voice_the_replacement_lacks_is_dropped_and_said_so() {
    let (mut session, ..) = session("2027-01-07");
    session.dispatch("node.param_set", &json!({"canvas": C, "id": CARD, "name": "voice", "value": {"type": "text", "value": "nova"}})).unwrap();
    let preview = session.dispatch("node.model_preview", &json!({"canvas": C, "nodes": [CARD], "model": NEW})).unwrap();
    assert_eq!(preview["targets"][0]["dropped"], json!([{"param": "voice", "reason": "invalid_in_target"}]), "{preview}");
}
