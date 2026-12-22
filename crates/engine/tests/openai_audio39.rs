//! Shipping catalog, asset resolution and RunHost with the actual audio adapter. Offline.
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
use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Project};
use nodecraft_nodes::generation::{AUDIO_KIND, TEXT_KIND};
use nodecraft_providers::{
    BoxFuture, ErrorKind, Http, HttpRequest, HttpResponse, ProviderError,
    openai_audio::{
        OpenAiAudio,
        socket::{Socket, Sockets},
    },
    secrets::Secret,
};
use nodecraft_types::{AssetRef, CanvasId, EdgeId, MediaMeta, NodeId, ProjectId, Value};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
const C: CanvasId = CanvasId::from_bytes([39; 16]);
const CARD: NodeId = NodeId::from_bytes([1; 16]);
const SOURCE: NodeId = NodeId::from_bytes([2; 16]);
const WAV: &[u8] = include_bytes!("../../providers/src/fal/fixtures/tone.wav");
const MP3: &[u8] = b"ID3\x04\0\0\0\0\0\0\xFF\xFB\x90\x64\0\0\0\0";
#[derive(Clone, Copy, Debug)]
enum Reply {
    Success,
    Lost,
    RateLimitedThenSuccess,
    Refused(u16, &'static str),
}
struct Transport {
    reply: Reply,
    requests: Mutex<Vec<HttpRequest>>,
}
impl Http for Transport {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("redirects forbidden")
    }
    fn send_no_redirect(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let speech = r.url.ends_with("/speech");
        let attempt = {
            let mut requests = self.requests.lock().unwrap();
            requests.push(r);
            requests.len()
        };
        Box::pin(async move {
            if matches!(self.reply, Reply::Lost) {
                Err(ProviderError::new(ErrorKind::Network, "lost paid reply"))
            } else if let Reply::Refused(status, code) = self.reply {
                Ok(HttpResponse { status, headers: vec![], body: serde_json::to_vec(&json!({"error":{"code":code}})).unwrap() })
            } else if matches!(self.reply, Reply::RateLimitedThenSuccess) && attempt == 1 {
                Ok(HttpResponse { status: 429, headers: vec![], body: br#"{"error":{"code":"rate_limit_exceeded"}}"#.to_vec() })
            } else {
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: if speech { MP3.to_vec() } else { br#"{"text":"A paper boat.","usage":{"type":"duration","seconds":2}}"#.to_vec() },
                })
            }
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
/// A session with one `kind` card, run by `adapter`.
fn open(kind: &str, params: nodecraft_types::ParamValues, adapter: OpenAiAudio) -> (Session, RunHost, JobBudget) {
    let snapshot = GenerationCatalog::builtin().unwrap();
    let kinds = snapshot.registry().unwrap();
    let card = kinds.get(kind).unwrap().instantiate_instance(CARD, Default::default(), &params).unwrap();
    let mut project = Project::new(ProjectId::from_bytes([39; 16]), "Public audio fixture").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    Change::AddNode { canvas: C, node: card }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    // The day these APIs were read: the speech endpoint is still there.
    resources.insert(Calendar::fixed("2026-12-22".parse().unwrap()));
    let budget = JobBudget { log: Arc::default(), budgets: Arc::default(), session: "audio39".into(), wall_clock_ms: Arc::new(|| 0) };
    let host = RunHost::new(Arc::new(Threads(Instant::now())), budget.clone()).with_retry(RetryPolicy { max_attempts: 3, base_delay_ms: 1, max_delay_ms: 2 });
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(adapter)).unwrap();
    routing.select(CARD, "openai-audio", binding.target()).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);
    (session, host, budget)
}
/// Runs what was started to its end.
fn finish(session: &mut Session, host: &mut RunHost) -> Vec<RunNotice> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut notices = vec![];
    loop {
        notices.extend(host.pump(session));
        if !host.is_busy() {
            break;
        }
        assert!(Instant::now() < deadline, "{notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    notices
}
fn run(speech: bool, reply: Reply) {
    let model = if speech { "openai-audio.mini-tts" } else { "openai-audio.transcribe" };
    let kind = if speech { AUDIO_KIND } else { TEXT_KIND };
    let mut params: nodecraft_types::ParamValues = [("model".into(), Value::Text(model.into())), ("prompt".into(), Value::Text("A paper boat.".into()))].into();
    if speech {
        params.insert("instructions".into(), Value::Text("🌊".repeat(4096)));
    }
    let http = Arc::new(Transport { reply, requests: Mutex::default() });
    let (mut session, mut host, budget) = open(kind, params, OpenAiAudio::new(Secret::new("fixture-not-real").unwrap(), http.clone()));
    if !speech {
        let hash = session.import_asset(WAV).unwrap();
        let source = session
            .kinds()
            .get("source.audio")
            .unwrap()
            .instantiate_instance(
                SOURCE,
                Default::default(),
                &[("asset".into(), Value::Media(AssetRef { hash, mime: "audio/wav".parse().unwrap(), meta: MediaMeta::default() }))].into(),
            )
            .unwrap();
        session.dispatch("node.add", &json!({"canvas":C,"node":source})).unwrap();
        let edge = Edge {
            id: EdgeId::from_bytes([3; 16]),
            from: Endpoint { node: SOURCE, port: "out".into() },
            to: Endpoint { node: CARD, port: "audio".into() },
            order: 0,
        };
        session.dispatch("edge.connect", &json!({"canvas":C,"edge":edge})).unwrap();
    }
    let mut request = json!({"canvas":C,"mode":"selected","nodes":[CARD]});
    let quote = session.dispatch("run.quote", &request).unwrap();
    assert_eq!(quote["allowed"], true, "{quote}");
    assert_ne!(quote["complete"], true, "{quote}");
    assert!(session.dispatch("run.start", &request).is_err(), "unknown cost requires explicit acceptance");
    request["accept"] = json!({"token":quote["token"],"amounts":{},"partial":true,"unpriced_jobs":1});
    session.dispatch("run.start", &request).unwrap();
    let notices = finish(&mut session, &mut host);
    let node = session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap();
    let failed = matches!(reply, Reply::Lost | Reply::Refused(..));
    if failed {
        assert!(notices.iter().any(|n| matches!(n, RunNotice::Failed { .. })), "{notices:?}");
        assert!(node.history.is_empty());
    } else {
        assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: CARD }), "{notices:?}");
        let output = &node.history.last().unwrap().outputs;
        if speech {
            assert!(matches!(output.as_slice(),[Value::Media(a)] if a.mime.essence()=="audio/mpeg"));
        } else {
            assert!(matches!(output.as_slice(),[Value::Text(t)] if t=="A paper boat."));
        }
    }
    let requests = http.requests.lock().unwrap();
    let attempts = if matches!(reply, Reply::RateLimitedThenSuccess) { 2 } else { 1 };
    assert_eq!(requests.len(), attempts, "only a proven transient refusal retries under max_attempts=3: {reply:?}");
    if speech {
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["instructions"].as_str().unwrap(), "🌊".repeat(4096), "the catalog and adapter both accept 4096 Unicode characters");
    } else {
        assert!(requests[0].body.windows(WAV.len()).any(|w| w == WAV));
    }
    if failed {
        assert_eq!(budget.log.lock().unwrap().entries().count(), 0, "unknown money is never invented");
    }
}
#[test]
fn openai_audio39_catalog_speech_records_audio() {
    run(true, Reply::Success);
}
#[test]
fn openai_audio39_catalog_transcription_resolves_audio_and_records_text() {
    run(false, Reply::Success);
}
#[test]
fn openai_audio39_lost_paid_reply_is_terminal_in_the_actual_host() {
    run(true, Reply::Lost);
    run(false, Reply::Lost);
}

#[test]
fn openai_audio39_proven_rate_refusal_retries_in_the_actual_host() {
    run(true, Reply::RateLimitedThenSuccess);
    run(false, Reply::RateLimitedThenSuccess);
}

#[test]
fn openai_audio39_auth_and_quota_refusals_do_not_retry_in_the_actual_host() {
    for (status, code) in [(401, "invalid_api_key"), (429, "insufficient_quota"), (429, "credit_balance_exhausted")] {
        run(true, Reply::Refused(status, code));
    }
}

/// OpenAI's Realtime API saying one short text aloud, or stopping early when `1` says so.
#[derive(Clone, Default)]
struct Speaks(Arc<Mutex<Vec<serde_json::Value>>>, bool);
struct Line(Speaks, usize);
impl Sockets for Speaks {
    fn open(&self, _: String, _: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Socket>, ProviderError>> {
        let line = Line(self.clone(), 0);
        Box::pin(async move { Ok(Box::new(line) as Box<dyn Socket>) })
    }
}
impl Socket for Line {
    fn send(&mut self, text: String) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.0.0.lock().unwrap().push(serde_json::from_str(&text).unwrap());
        Box::pin(async { Ok(()) })
    }
    fn receive(&mut self) -> BoxFuture<'_, Result<String, ProviderError>> {
        let events = [
            json!({"type": "session.created"}),
            json!({"type": "session.updated"}),
            json!({"type": "response.output_audio.delta", "delta": "AAABAAIA"}),
            json!({"type": "response.done", "response": {"status": if self.0.1 { "incomplete" } else { "completed" }, "usage": {
                "input_tokens": 100, "output_tokens": 200, "output_token_details": {"audio_tokens": 200}}}}),
        ];
        let event = events[self.1].to_string();
        self.1 += 1;
        Box::pin(async move { Ok(event) })
    }
}

#[test]
fn openai_realtime_speech_records_audio_and_charges_what_it_reports() {
    let server = Speaks::default();
    let http = Arc::new(Transport { reply: Reply::Lost, requests: Mutex::default() });
    let adapter = OpenAiAudio::new(Secret::new("fixture-not-real").unwrap(), http.clone()).with_sockets(Arc::new(server.clone()));
    let params = [("model".into(), Value::Text("openai-audio.realtime-mini".into())), ("prompt".into(), Value::Text("A paper boat.".into()))].into();
    let (mut session, mut host, budget) = open(AUDIO_KIND, params, adapter);
    let mut request = json!({"canvas": C, "mode": "selected", "nodes": [CARD]});
    let quote = session.dispatch("run.quote", &request).unwrap();
    // The most a text this short can cost.
    assert_eq!((&quote["complete"], &quote["totals"]["USD"]["micros"], &quote["up_to"]), (&json!(true), &json!(94_000), &json!([CARD])), "{quote}");
    request["accept"] = json!({"token": quote["token"], "amounts": {"USD": 94_000}, "partial": false, "unpriced_jobs": 0});
    session.dispatch("run.start", &request).unwrap();
    let notices = finish(&mut session, &mut host);
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: CARD }), "{notices:?}");
    let node = session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap();
    assert!(matches!(node.history.last().unwrap().outputs.as_slice(), [Value::Media(a)] if a.mime.essence() == "audio/wav"));
    let sent = server.0.lock().unwrap();
    assert_eq!(sent.iter().map(|event| event["type"].as_str().unwrap()).collect::<Vec<_>>(), ["session.update", "response.create"]);
    assert!(http.requests.lock().unwrap().is_empty(), "no HTTP request");
    // 100 text tokens at 0.60 USD and 200 audio tokens at 20 USD per million.
    let log = budget.log.lock().unwrap();
    assert_eq!(log.entries().map(|entry| entry.cost).collect::<Vec<_>>(), [nodecraft_types::Money::new(nodecraft_types::Currency::USD, 4_060)]);
}

/// Starts a run of the card and pumps it to its end.
fn speak(session: &mut Session, host: &mut RunHost) -> Vec<RunNotice> {
    let mut request = json!({"canvas": C, "mode": "selected", "nodes": [CARD]});
    let quote = session.dispatch("run.quote", &request).unwrap();
    request["accept"] = json!({"token": quote["token"], "amounts": {"USD": 94_000}, "partial": false, "unpriced_jobs": 0});
    session.dispatch("run.start", &request).unwrap();
    finish(session, host)
}

const STOPPED: &str = "the speech stops before the text ends: OpenAI reached the most it speaks in one go; split the text into shorter ones";

#[test]
fn openai_realtime_speech_cut_short_is_held_and_charged_what_it_reports() {
    let adapter = OpenAiAudio::new(Secret::new("fixture-not-real").unwrap(), Arc::new(Transport { reply: Reply::Lost, requests: Mutex::default() }))
        .with_sockets(Arc::new(Speaks(Arc::default(), true)));
    let params: nodecraft_types::ParamValues =
        [("model".into(), Value::Text("openai-audio.realtime-mini".into())), ("prompt".into(), Value::Text("A paper boat.".into()))].into();
    let (mut session, mut host, budget) = open(AUDIO_KIND, params, adapter);
    let notices = speak(&mut session, &mut host);
    let reason = notices.iter().find_map(|notice| match notice {
        RunNotice::Failed { reason, .. } => Some(reason.as_str()),
        _ => None,
    });
    assert!(reason.is_some_and(|reason| reason.starts_with(STOPPED) && reason.contains("the paid result is held")), "{notices:?}");
    let history = |session: &Session| session.document().canvases()[&C].nodes()[&CARD].history.clone();
    assert!(history(&session).is_empty(), "it doesn't pass for a whole reading");
    let held = host.held_results();
    let [result] = held.as_slice() else { panic!("{held:?}") };
    assert_eq!((result.reason.as_str(), result.outputs, result.retry), (STOPPED, 1, true));
    // The reported 0.00406 USD, not the 0.094 USD that was reserved.
    let charged = || budget.log.lock().unwrap().entries().map(|entry| entry.cost.micros).collect::<Vec<_>>();
    assert_eq!(charged(), [4_060]);
    // Keeping it anyway is the person's choice, and costs nothing.
    session.dispatch("run.held_retry", &json!({"id": result.id})).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !host.held_results().is_empty() {
        host.pump(&mut session);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(matches!(history(&session).last().unwrap().outputs.as_slice(), [Value::Media(a)] if a.mime.essence() == "audio/wav"));
    assert!(history(&session).last().unwrap().settings[0].cut_short, "recorded later, it is still cut short");
    assert_eq!(charged(), [4_060]);
}

#[test]
fn a_host_without_a_queue_records_speech_cut_short_and_says_so() {
    let adapter = OpenAiAudio::new(Secret::new("fixture-not-real").unwrap(), Arc::new(Transport { reply: Reply::Lost, requests: Mutex::default() }))
        .with_sockets(Arc::new(Speaks(Arc::default(), true)));
    let params: nodecraft_types::ParamValues =
        [("model".into(), Value::Text("openai-audio.realtime-mini".into())), ("prompt".into(), Value::Text("A paper boat.".into()))].into();
    let (mut session, host, _) = open(AUDIO_KIND, params, adapter);
    let mut host = host.with_cut_short_recorded();
    let notices = speak(&mut session, &mut host);
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: CARD }), "{notices:?}");
    assert!(notices.contains(&RunNotice::CutShort { canvas: C, node: CARD, reason: STOPPED.into() }), "{notices:?}");
    assert!(host.held_results().is_empty());
    let made = session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap().history.last().unwrap();
    assert_eq!(made.settings.iter().map(|job| job.cut_short).collect::<Vec<_>>(), [true]);
}

#[test]
fn the_largest_speech_file_is_one_the_run_host_takes() {
    const { assert!(nodecraft_providers::openai_audio::realtime::MAX_FILE_BYTES <= nodecraft_engine::generate::MAX_INLINE_OUTPUT_BYTES) };
}
