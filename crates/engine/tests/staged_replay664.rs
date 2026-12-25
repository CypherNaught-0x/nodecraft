//! A paid request cut off mid-send is sent again unchanged after a restart (#664): a Genjutsu
//! motion transfer through the real Higgsfield adapter stages its exact request in the run journal
//! before the POST; the process is killed while the POST hangs, and the next launch sends the same
//! bytes under the same Idempotency-Key, with no new uploads, charges it once and records the
//! result. Scripted transport, no network.
#![cfg(not(target_arch = "wasm32"))]
use futures::future::{AbortHandle, abortable};
use nodecraft_catalog::Pricing;
use nodecraft_engine::import::{Incoming, import_files};
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    key_marks::{KeyMark, Made},
    provider_keys::Keyed,
    provider_routing::{ProviderRouting, RegisteredProvider},
    run_host::{RunHost, RunNotice},
    run_journal::{JournalStore, MemoryJournal},
};
use nodecraft_exec::{
    cost::{Budgets, Charge, UsageLog},
    driver::{Runtime, TaskFuture},
    scheduler::RetryPolicy,
};
use nodecraft_graph::{Canvas, Change, Position, Project};
use nodecraft_nodes::generation::VIDEO_KIND;
use nodecraft_providers::{BoxFuture, Http, HttpMethod, HttpRequest, HttpResponse, Provider, ProviderError, higgsfield::Higgsfield, secrets::Secret};
use nodecraft_types::{CanvasId, Currency, EdgeId, NodeId, ProjectId, Value};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([66; 16]);
const CARD: NodeId = NodeId::from_bytes([1; 16]);
const SOURCE: NodeId = NodeId::from_bytes([2; 16]);
const PICTURE: NodeId = NodeId::from_bytes([3; 16]);
const PROJECT: ProjectId = ProjectId::from_bytes([66; 16]);
/// Five seconds of 640×640, made for the Genjutsu tests.
const FIVE_SECONDS: &[u8] = include_bytes!("../../providers/src/higgsfield/fixtures/source5s.mp4");
const REQUEST: &str = "3fa85f64-5717-4562-b3fc-2c963f66afa6";
const MODEL: &str = "higgsfield.genjutsu-motion-transfer";
const SUBMIT: &str = "/motion-transfer/v1.0";

/// Each task on its own thread; `kill` aborts every task, as a process exit would.
#[derive(Default)]
struct Killable(Mutex<Vec<AbortHandle>>, Mutex<Option<Vec<TaskFuture<()>>>>, Mutex<Vec<TaskFuture<()>>>);
impl Killable {
    /// Tasks wait from here on, as in a queue whose slots are taken, until `go_on`.
    fn pause(&self) {
        *self.1.lock().unwrap() = Some(Vec::new());
    }
    fn go_on(&self) {
        let waiting = self.1.lock().unwrap().take().unwrap_or_default();
        waiting.into_iter().for_each(|task| self.spawn(task));
    }
    /// The tasks that wait go on waiting, and later ones run.
    fn leave_waiting(&self) {
        let waiting = self.1.lock().unwrap().take().unwrap_or_default();
        self.2.lock().unwrap().extend(waiting);
    }
    fn kill(&self) {
        self.2.lock().unwrap().clear();
        for task in self.0.lock().unwrap().drain(..) {
            task.abort();
        }
    }
}
impl Runtime for Killable {
    fn spawn(&self, task: TaskFuture<()>) {
        if let Some(waiting) = &mut *self.1.lock().unwrap() {
            waiting.push(task);
            return;
        }
        let (task, handle) = abortable(task);
        self.0.lock().unwrap().push(handle);
        std::thread::spawn(move || {
            let _ = futures::executor::block_on(task);
        });
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        let (tx, rx) = futures::channel::oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms.min(5)));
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

/// Higgsfield as both launches see it. The first submit never answers (the process dies while it
/// is in flight); later ones are answered. Every upload grant hands out a new link, so a request
/// built again after the restart would differ from the one staged.
#[derive(Default)]
struct Transport {
    requests: Mutex<Vec<HttpRequest>>,
    /// Refuse the submit sent after the restart, as Higgsfield does once its upload links expire.
    refuse_replay: bool,
    /// Never answer the submit sent after the restart either.
    mute_replay: bool,
    /// The connection drops during the first submit, instead of hanging.
    drop_first: bool,
    /// The card's model has no known price: what it costs shows on the account only.
    unpriced: bool,
}
impl Transport {
    fn matching(&self, f: impl Fn(&HttpRequest) -> bool) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().iter().filter(|r| f(r)).cloned().collect()
    }
    fn submits(&self) -> Vec<HttpRequest> {
        self.matching(|r| r.method == HttpMethod::Post && r.url.ends_with(SUBMIT))
    }
    fn uploads(&self) -> usize {
        self.matching(|r| r.method == HttpMethod::Put).len()
    }
}
impl Http for Transport {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("redirect-capable path")
    }
    fn send_no_redirect(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let mut requests = self.requests.lock().unwrap();
        let n = requests.len();
        let submits = requests.iter().filter(|seen| seen.url.ends_with(SUBMIT)).count();
        let silent = r.url.ends_with(SUBMIT) && (submits == 0 || submits == 1 && self.mute_replay);
        let r_is_submit = r.url.ends_with(SUBMIT);
        let reply = if r.url.ends_with("/files/generate-upload-url") {
            let mime: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            let mime = mime["content_type"].as_str().unwrap().to_owned();
            json!({"public_url": format!("https://upload.cdn.example.com/inputs/{n}"), "upload_url": "https://upload.storage.example.com/put", "content_type": mime})
        } else if r.method == HttpMethod::Put {
            json!({})
        } else if r.url.ends_with(SUBMIT) {
            json!({"status": "queued", "request_id": REQUEST})
        } else if r.url.ends_with("/status") {
            json!({"request_id": REQUEST, "status": "completed", "video": {"url": "https://cdn.example.com/out.mp4"}})
        } else if r.url == "https://cdn.example.com/out.mp4" {
            requests.push(r);
            return Box::pin(async { Ok(HttpResponse { status: 200, headers: vec![], body: FIVE_SECONDS.to_vec() }) });
        } else {
            panic!("unexpected request {}", r.url)
        };
        requests.push(r);
        if silent && submits == 0 && self.drop_first {
            return Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::Network, "the connection dropped")) });
        }
        if silent {
            return Box::pin(futures::future::pending());
        }
        if self.refuse_replay && r_is_submit {
            let body = serde_json::to_vec(&json!({"detail": "image_url could not be downloaded"})).unwrap();
            return Box::pin(async move { Ok(HttpResponse { status: 422, headers: vec![], body }) });
        }
        let body = serde_json::to_vec(&reply).unwrap();
        Box::pin(async move { Ok(HttpResponse { status: 200, headers: vec![], body }) })
    }
}

struct Fixture {
    session: Session,
    host: RunHost,
    runtime: Arc<Killable>,
    binding: RegisteredProvider,
    budget: JobBudget,
    unpriced: bool,
}

fn picture() -> Vec<u8> {
    nodecraft_media::encode_png(4, 4, &[90; 64], &Default::default()).unwrap()
}

/// A Generate video card on Genjutsu motion transfer, the clip and a picture wired in.
fn wire_inputs(f: &mut Session) {
    let picture = picture();
    let files = [Incoming { name: "dance.mp4", bytes: FIVE_SECONDS }, Incoming { name: "subject.png", bytes: &picture }];
    import_files(f, C, Position { x: -300.0, y: 0.0 }, 200.0, &files, &[SOURCE, PICTURE]).unwrap();
    for (n, (from, port)) in [(SOURCE, "source"), (PICTURE, "image")].into_iter().enumerate() {
        let edge = json!({"id": EdgeId::from_bytes([10 + n as u8; 16]), "from": {"node": from, "port": "out"}, "to": {"node": CARD, "port": port}, "order": 0});
        f.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }
}

fn launch(transport: &Arc<Transport>, journal: &MemoryJournal, project_from: Option<Project>) -> Fixture {
    launch_with(transport, journal, project_from, 0)
}

/// A launch: a new session on `project_from` (or a new project), a new host restoring `journal`, and the
/// provider's key called `account` in use.
fn launch_with(transport: &Arc<Transport>, journal: &MemoryJournal, project_from: Option<Project>, account: u32) -> Fixture {
    // The card's price is made a bound, to see that it stays one across a restart.
    let builtin = nodecraft_catalog::Catalog::builtin().unwrap();
    let models = builtin.models().cloned().map(|mut model| {
        model.up_to |= model.id == MODEL && !transport.unpriced;
        if model.id == MODEL && transport.unpriced {
            model.pricing = Pricing::ByUsage { currency: Currency::USD };
            (model.price_source, model.price_checked) = (None, None);
        }
        model
    });
    let catalog = nodecraft_catalog::Catalog::from_models(models).unwrap();
    let snapshot = GenerationCatalog::new(nodecraft_engine::run_cmds::RunCatalog::new(catalog).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let fresh = project_from.is_none();
    let project = project_from.unwrap_or_else(|| {
        let mut project = Project::new(PROJECT, "Replay").unwrap();
        Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
        let values = [("model".into(), Value::Text(MODEL.into())), ("resolution".into(), Value::Text("720p".into()))].into();
        let card = kinds.get(VIDEO_KIND).unwrap().instantiate_instance(CARD, Default::default(), &values).unwrap();
        Change::AddNode { canvas: C, node: card }.apply(&mut project).unwrap();
        project
    });
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Budgets::default())),
        session: "replay".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let runtime = Arc::new(Killable::default());
    let mut host = RunHost::new(runtime.clone(), budget.clone()).with_retry(RetryPolicy { max_attempts: 1, ..Default::default() });
    host.open_journal(Box::new(journal.clone())).unwrap();
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    host.register_resolution(&mut services).unwrap();
    let mut routing = ProviderRouting::new();
    let key = Secret::new("fixture-key-id-0001:fixture-secret-not-real-0001").unwrap();
    let adapter: Arc<dyn Provider> = Arc::new(Higgsfield::new(key, transport.clone()));
    let keys = Keyed::new(Made::new(Arc::clone(&adapter), Some(KeyMark::numbered(account))));
    let binding = routing.bind(RegisteredProvider::default_instance(adapter).unwrap().with_keys(keys)).unwrap();
    routing.select(CARD, "higgsfield", binding.target()).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);
    if fresh {
        wire_inputs(&mut session);
    } else {
        // The project's file carries its media.
        for bytes in [FIVE_SECONDS, &picture()] {
            session.import_asset(bytes).unwrap();
        }
    }
    Fixture { session, host, runtime, binding, budget, unpriced: transport.unpriced }
}

fn pump_until(f: &mut Fixture, what: &str, done: impl Fn(&Fixture) -> bool) -> Vec<RunNotice> {
    let mut notices = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(f) {
        notices.extend(f.host.pump(&mut f.session));
        assert!(Instant::now() < deadline, "{what}: {notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    notices
}

/// The Idempotency-Key a request went out under.
fn key(r: &HttpRequest) -> Option<String> {
    r.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("idempotency-key")).map(|(_, value)| value.clone())
}

/// Quotes the card and runs it.
fn start(f: &mut Fixture) {
    let request = json!({"canvas": C, "mode": "selected", "nodes": [CARD]});
    let q = f.session.dispatch("run.quote", &request).unwrap();
    let mut start = request;
    if f.unpriced {
        assert_eq!((&q["complete"], &q["totals"]), (&json!(false), &json!({})), "{q}");
        start["accept"] = json!({"token": q["token"], "partial": true, "unpriced_jobs": 1, "amounts": {}});
    } else {
        assert_eq!(q["totals"]["USD"]["micros"], 3_405_000, "{q}");
        start["accept"] = json!({"token": q["token"], "partial": false, "unpriced_jobs": 0, "amounts": {"USD": 3_405_000}});
    }
    f.session.dispatch("run.start", &start).unwrap();
}

/// The first launch: the card is quoted and run, its request staged and sent, and the process
/// killed while the POST is in flight. Returns the project as it was saved.
fn kill_mid_send(transport: &Arc<Transport>, journal: &MemoryJournal) -> Project {
    let mut first = launch(transport, journal, None);
    start(&mut first);
    pump_until(&mut first, "the submit was never sent", |_| !transport.submits().is_empty());
    // The request was saved before it went out, with no handle yet.
    let saved = journal.saved().unwrap();
    let [entry] = saved.submitted.as_slice() else { panic!("{saved:?}") };
    assert!(entry.handle.remote_id.is_empty(), "{entry:?}");
    let staged = entry.staged.clone().expect("the request is staged before it is sent");
    let [sent] = transport.submits().try_into().unwrap();
    assert_eq!(staged.body.as_bytes(), sent.body.as_slice(), "the bytes saved are the bytes sent");
    let charges: Vec<_> = saved.usage.entries().map(|e| e.status).collect();
    assert_eq!(charges, if transport.unpriced { vec![] } else { vec![Charge::Estimate] });

    // Kill while the POST is in flight; its reply never arrives.
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);
    assert_eq!(transport.uploads(), 2, "the clip and the picture");
    project
}

/// The next launch, on the same journal, resumes and runs until nothing is left.
fn relaunch(transport: &Arc<Transport>, journal: &MemoryJournal, project: Project) -> (Fixture, Vec<RunNotice>) {
    let mut second = launch(transport, journal, Some(project));
    assert!(second.host.has_waiting());
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    let notices = pump_until(&mut second, "the replayed job never ended", |f| !f.host.is_busy());
    (second, notices)
}

#[test]
fn a_request_cut_off_mid_send_is_sent_again_unchanged_after_a_restart_and_charged_once() {
    let transport = Arc::new(Transport::default());
    let journal = MemoryJournal::default();
    let project = kill_mid_send(&transport, &journal);
    let (second, notices) = relaunch(&transport, &journal, project);
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: CARD }), "{notices:?}");
    let [lost, replayed] = transport.submits().try_into().unwrap();
    assert_eq!(lost.body, replayed.body, "sent again unchanged");
    assert!(key(&lost).is_some());
    assert_eq!(key(&lost), key(&replayed), "under the same key, so Higgsfield bills it once");
    assert_eq!(transport.uploads(), 2, "nothing uploaded again");
    let card = second.session.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap();
    assert!(
        matches!(card.history.as_slice(), [g] if matches!(g.outputs.as_slice(), [Value::Media(a)] if a.mime.essence() == "video/mp4")),
        "{:?}",
        card.history
    );
    let log = second.budget.log.lock().unwrap().clone();
    assert_eq!(log.entries().map(|e| e.status).collect::<Vec<_>>(), [Charge::Actual], "charged once");
    let saved = journal.saved().unwrap();
    assert!(saved.submitted.is_empty(), "{saved:?}");
}

/// Its key was changed before the next launch, by whomever, or the journal doesn't say which it was: sent
/// again, the request could be a second job at another account. So a person hears of it, the launch sends
/// nothing, and the card's next run is a job of its own, with a charge of its own, and says so first.
#[test]
fn a_request_cut_off_mid_send_is_not_sent_by_itself_once_its_key_isnt_known_to_be_the_one_in_use() {
    for (account, marked) in [(1, true), (0, false), (1, false)] {
        for unpriced in [false, true] {
            let case = format!("key {account}, marked {marked}, unpriced {unpriced}");
            let transport = Arc::new(Transport { unpriced, ..Transport::default() });
            let journal = MemoryJournal::default();
            let project = kill_mid_send(&transport, &journal);
            let mut saved = journal.saved().unwrap();
            assert!(saved.submitted[0].sent_with.is_some(), "{case}: its mark is saved before it goes out");
            if !marked {
                saved.submitted[0].sent_with = None;
                let text = serde_json::to_string(&saved).unwrap();
                assert!(!text.contains("sent_with") && !text.contains("elsewhere"), "as an earlier version saved it: {text}");
                saved = serde_json::from_str(&text).unwrap();
            }
            journal.save(&saved).unwrap();

            let mut second = launch_with(&transport, &journal, Some(project), account);
            let binding = second.binding.clone();
            second.host.resume(&second.session, &binding);
            let notices = second.host.pump(&mut second.session);
            let [RunNotice::Failed { reason, .. }] = notices.as_slice() else { panic!("{case}: {notices:?}") };
            let why = if marked {
                "its provider's key or address was changed since it was sent"
            } else {
                "NodeCraft can't tell whether it was sent from the account"
            };
            assert!(reason.contains(why) && reason.ends_with("; it may have been charged"), "{case}: {reason}");
            assert!(!second.host.is_busy() && !second.host.has_waiting(), "{case}");
            assert_eq!(transport.submits().len(), 1, "{case}: nothing is sent by itself");
            let open = |f: &mut Fixture| f.session.dispatch("usage.unresolved", &json!({})).unwrap()["total"].clone();
            let counted = if unpriced { json!(0) } else { json!(1) };
            assert_eq!(open(&mut second), counted, "{case}");

            let quote = second.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [CARD]})).unwrap();
            let mut again = json!({"node": CARD, "requests": 1});
            if !marked {
                again["account_unknown"] = json!(1);
            }
            assert_eq!((&quote["may_pay_again"], &quote["asked_again"]), (&json!([again]), &json!([])), "{case}");
            start(&mut second);
            pump_until(&mut second, "the card never finished", |f| !f.host.is_busy());
            let [first, anew] = transport.submits().try_into().unwrap();
            assert!(key(&anew).is_some() && key(&first) != key(&anew), "{case}: a job of its own");
            assert_eq!(open(&mut second), counted, "{case}: what the first may have cost stays open");
            let charges = second.budget.log.lock().unwrap().entries().map(|e| (e.status, e.cost.micros)).collect::<Vec<_>>();
            let expected = vec![(Charge::Unresolved, 3_405_000), (Charge::Actual, 3_405_000)];
            assert_eq!(charges, if unpriced { vec![] } else { expected }, "{case}: each counted once");
        }
    }
}

#[test]
fn a_replay_refused_after_a_restart_stays_possibly_billed() {
    let transport = Arc::new(Transport { refuse_replay: true, ..Transport::default() });
    let journal = MemoryJournal::default();
    let project = kill_mid_send(&transport, &journal);
    let (second, notices) = relaunch(&transport, &journal, project);
    let failed = notices.iter().find_map(|n| match n {
        RunNotice::Failed { reason, .. } => Some(reason.clone()),
        _ => None,
    });
    assert!(failed.as_deref().is_some_and(|reason| reason.contains("may have expired")), "{notices:?}");
    assert_eq!(transport.submits().len(), 2, "sent again once, as saved");
    assert_eq!(transport.uploads(), 2, "never uploaded and sent anew");
    // The lost POST may have been accepted: the refusal of its replay proves nothing about it.
    let log = second.budget.log.lock().unwrap().clone();
    assert_eq!(log.entries().map(|e| e.status).collect::<Vec<_>>(), [Charge::Unresolved], "kept as possibly billed");
    let saved = journal.saved().unwrap();
    assert!(saved.submitted.is_empty(), "never replayed again: {saved:?}");
}

/// A card stopped before the restart stays stopped: its request may never have arrived, so sending
/// it again could be a new paid job. It may also have arrived, so its cost stays unresolved, and
/// running the card again, after another restart too, asks for that job rather than a new one. A model
/// without a known price has no charge in the log to tell by, and is kept all the same.
#[test]
fn a_stopped_request_is_not_sent_again_after_a_restart() {
    for unpriced in [false, true] {
        a_stopped_request_is_kept(unpriced);
    }
}

fn a_stopped_request_is_kept(unpriced: bool) {
    let transport = Arc::new(Transport { unpriced, ..Transport::default() });
    let journal = MemoryJournal::default();
    let project = kill_mid_send(&transport, &journal);
    let mut saved = journal.saved().unwrap();
    saved.submitted.iter_mut().for_each(|entry| entry.stopped = true);
    journal.save(&saved).unwrap();
    let mut second = launch(&transport, &journal, Some(project));
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    let notices = second.host.pump(&mut second.session);
    assert!(notices.contains(&RunNotice::Cancelled { canvas: C, node: CARD }), "{notices:?}");
    assert!(!second.host.is_busy() && !second.host.has_waiting(), "nothing is left running");
    assert_eq!(transport.submits().len(), 1, "not sent again");
    let log = second.budget.log.lock().unwrap().clone();
    let charges: Vec<_> = log.entries().map(|e| e.status).collect();
    assert_eq!(charges, if unpriced { vec![] } else { vec![Charge::Unresolved] }, "it may have been billed");
    let [view] = second.host.jobs().try_into().unwrap();
    assert!(view.sent && view.may_have_been_charged(), "{view:?}");
    assert!(unpriced || view.estimate.is_some() && view.up_to, "what it may have cost is still the most it can cost: {view:?}");
    let saved = journal.saved().unwrap();
    assert!(matches!(saved.submitted.as_slice(), [kept] if kept.stopped), "what may have been paid for is still known: {saved:?}");
    let project = second.session.document().clone();
    drop(second);

    let mut third = launch(&transport, &journal, Some(project));
    let binding = third.binding.clone();
    third.host.resume(&third.session, &binding);
    let notices = third.host.pump(&mut third.session);
    assert!(notices.is_empty() && third.host.jobs().is_empty() && !third.host.is_busy(), "shown once: {notices:?}");
    assert_eq!(transport.submits().len(), 1, "still not sent again");

    start(&mut third);
    pump_until(&mut third, "the card never finished", |f| !f.host.is_busy());
    let [first, again] = transport.submits().try_into().unwrap();
    assert!(key(&first).is_some() && key(&first) == key(&again), "the same job, not a second one");
    assert_eq!(first.body, again.body);
    let charges = third.budget.log.lock().unwrap().entries().map(|e| (e.status, e.cost.micros)).collect::<Vec<_>>();
    assert_eq!(charges, if unpriced { vec![] } else { vec![(Charge::Actual, 3_405_000)] }, "paid for once");
    assert!(journal.saved().unwrap().submitted.is_empty(), "settled, so it is let go");
}

/// A person who doesn't run the card again keeps what may be paid for, however often NodeCraft is
/// started. Only launches in a row that never open its project count towards giving up on it.
#[test]
fn a_stopped_request_outlives_any_number_of_launches_that_look_at_it() {
    use nodecraft_engine::run_journal::MAX_PARKED_LAUNCHES;
    for unpriced in [false, true] {
        let transport = Arc::new(Transport { unpriced, ..Transport::default() });
        let journal = MemoryJournal::default();
        let project = kill_mid_send(&transport, &journal);
        let mut saved = journal.saved().unwrap();
        saved.submitted.iter_mut().for_each(|entry| entry.stopped = true);
        journal.save(&saved).unwrap();
        // The launch number, and whether the project is opened at it.
        let looked_at = (1..=MAX_PARKED_LAUNCHES + 2).map(|n| (n, true));
        for (n, opened) in looked_at.chain((1..=MAX_PARKED_LAUNCHES).map(|n| (n, false))) {
            let mut next = launch(&transport, &journal, Some(project.clone()));
            if opened {
                let binding = next.binding.clone();
                next.host.resume(&next.session, &binding);
            }
            let notices = next.host.pump(&mut next.session);
            assert!(!notices.iter().any(|notice| matches!(notice, RunNotice::Failed { .. })), "launch {n}, opened: {opened}: {notices:?}");
            let kept = journal.saved().unwrap().submitted;
            assert!(matches!(kept.as_slice(), [kept] if kept.stopped && kept.staged.is_some()), "launch {n}, opened: {opened}: {kept:?}");
        }
        assert_eq!(transport.submits().len(), 1, "never sent again by itself");

        let mut last = launch(&transport, &journal, Some(project));
        let notices = last.host.pump(&mut last.session);
        let gone = notices.iter().any(|notice| matches!(notice, RunNotice::Failed { reason, .. } if reason.contains("its project wasn't opened again")));
        assert!(gone && journal.saved().unwrap().submitted.is_empty(), "given up on, and it says why: {notices:?}");
    }
}

/// A request whose reply was lost is kept, and its card run again and stopped before it was sent
/// again: the stop is remembered with it, so the next launch doesn't send it by itself.
#[test]
fn a_request_stopped_before_it_was_sent_again_is_not_sent_after_a_restart() {
    type Stop = fn(&mut Fixture);
    // How it is stopped, and whether its run had started by then.
    let stops: [(&str, bool, Stop); 7] = [
        ("the card", true, |f| assert!(f.host.stop_card(C, CARD))),
        ("the run", true, |f| f.host.cancel_all()),
        ("the job", true, |f| {
            let job = f.host.jobs().into_iter().find(|job| !job.state.is_final()).unwrap();
            f.host.cancel(job.key).unwrap();
        }),
        ("the card, before its run started", false, |f| assert!(f.host.stop_card(C, CARD))),
        ("everything, before its run started", false, |f| f.host.cancel_all()),
        ("everything, by command, before its run started", false, |f| {
            let reply = f.session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap();
            assert_eq!(reply["not_started"], 1, "{reply}");
        }),
        ("everything, by command", true, |f| {
            f.session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap();
            f.host.pump(&mut f.session);
        }),
    ];
    for (what, started, stop) in stops {
        // The process ends before the job does, or after.
        for killed in [false, true] {
            let what = format!("{what}, killed: {killed}");
            let transport = Arc::new(Transport { drop_first: true, ..Transport::default() });
            let journal = MemoryJournal::default();
            let mut first = launch(&transport, &journal, None);
            start(&mut first);
            pump_until(&mut first, "the lost reply never ended the run", |f| !transport.submits().is_empty() && !f.host.is_busy());
            let saved = journal.saved().unwrap();
            assert!(matches!(saved.submitted.as_slice(), [kept] if kept.staged.is_some() && !kept.stopped), "{what}: {saved:?}");

            first.runtime.pause();
            start(&mut first);
            if started {
                first.host.pump(&mut first.session);
            }
            stop(&mut first);
            first.host.pump(&mut first.session);
            if killed {
                first.runtime.kill();
            } else {
                first.runtime.go_on();
                pump_until(&mut first, "the stopped run never ended", |f| !f.host.is_busy());
            }
            assert_eq!(transport.submits().len(), 1, "{what}: not sent again");
            let saved = journal.saved().unwrap();
            assert!(matches!(saved.submitted.as_slice(), [kept] if kept.stopped && kept.staged.is_some()), "{what}: {saved:?}");
            let project = first.session.document().clone();
            drop(first);

            let mut second = launch(&transport, &journal, Some(project));
            let binding = second.binding.clone();
            second.host.resume(&second.session, &binding);
            pump_until(&mut second, "nothing was left to do", |f| !f.host.is_busy() && !f.host.has_waiting());
            assert_eq!(transport.submits().len(), 1, "{what}: not sent by the restart either");
            start(&mut second);
            pump_until(&mut second, "the card never finished", |f| !f.host.is_busy());
            let [lost, again] = transport.submits().try_into().unwrap();
            assert!(key(&lost).is_some() && key(&lost) == key(&again), "{what}: the same job, not a second one");
            let charges = second.budget.log.lock().unwrap().entries().map(|e| e.status).collect::<Vec<_>>();
            assert_eq!(charges, [Charge::Actual], "{what}");
        }
    }
}

/// The card is stopped in one run, which goes on with something else, and run again. That run's reply
/// is lost, but nobody stopped it: the next launch fetches its result by itself.
#[test]
fn a_stop_in_an_earlier_run_says_nothing_about_a_later_one() {
    let transport = Arc::new(Transport { drop_first: true, ..Transport::default() });
    let journal = MemoryJournal::default();
    let mut first = launch(&transport, &journal, None);
    first.runtime.pause();
    start(&mut first);
    first.host.pump(&mut first.session);
    assert!(first.host.stop_card(C, CARD));
    first.host.pump(&mut first.session);
    first.runtime.leave_waiting();
    assert!(first.host.is_busy(), "the first run isn't over");

    start(&mut first);
    let kept = |journal: &MemoryJournal| journal.saved().map(|saved| saved.submitted).unwrap_or_default();
    pump_until(&mut first, "the lost reply was never kept", |_| matches!(kept(&journal).as_slice(), [kept] if kept.ended));
    for _ in 0..3 {
        first.host.pump(&mut first.session);
    }
    first.host.shut_down();
    assert!(first.host.is_busy(), "still the first run");
    let saved = kept(&journal);
    assert!(matches!(saved.as_slice(), [kept] if kept.staged.is_some() && !kept.stopped), "{saved:?}");
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);

    let (_, notices) = relaunch(&transport, &journal, project);
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: CARD }), "{notices:?}");
    let [lost, again] = transport.submits().try_into().unwrap();
    assert!(key(&lost).is_some() && key(&lost) == key(&again), "the same job, not a second one");
}

/// The same when it is stopped after the restart, while it is being sent again.
#[test]
fn a_request_stopped_while_it_is_sent_again_after_a_restart_keeps_its_key() {
    let transport = Arc::new(Transport { mute_replay: true, ..Transport::default() });
    let journal = MemoryJournal::default();
    let project = kill_mid_send(&transport, &journal);
    let mut second = launch(&transport, &journal, Some(project));
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    pump_until(&mut second, "it was never sent again", |_| transport.submits().len() == 2);
    second.host.cancel_all();
    pump_until(&mut second, "it never stopped", |f| !f.host.is_busy());
    let saved = journal.saved().unwrap();
    assert!(matches!(saved.submitted.as_slice(), [kept] if kept.stopped), "{saved:?}");

    start(&mut second);
    pump_until(&mut second, "the card never finished", |f| !f.host.is_busy());
    let keys: Vec<_> = transport.submits().iter().map(key).collect();
    assert!(keys.len() == 3 && keys.iter().all(|key| key == &keys[0]), "one job all along: {keys:?}");
    let charges = second.budget.log.lock().unwrap().entries().map(|e| e.status).collect::<Vec<_>>();
    assert_eq!(charges, [Charge::Actual]);
}
