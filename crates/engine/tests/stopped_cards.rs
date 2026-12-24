//! A card that was stopped stays stopped for that run: its later steps, items and variations are
//! never sent, and neither are the cards that wait on it, while results already made are kept and
//! independent branches carry on. A canned provider counts every request; no live calls.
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
    run_jobs::JobKey,
    run_journal::MemoryJournal,
    save_runner::{SaveJob, SaveRunner},
};
use nodecraft_exec::{
    cost::{Budgets, Charge, UsageLog},
    driver::{Runtime, TaskFuture},
    scheduler::RetryPolicy,
    variations::VARIATIONS_CONFIG,
};
use nodecraft_format::MemoryStorage;
use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Project};
use nodecraft_nodes::generation::TEXT_KIND;
use nodecraft_providers::{BoxFuture, Completed, ErrorKind, JobHandle, JobProgress, Output, Provider, ProviderError, ProviderJob, Submission};
use nodecraft_types::{CanvasId, Currency, EdgeId, Money, NodeId, ProjectId, TechniqueId, Unsigned, Value};
use serde_json::json;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([81; 16]);
const VERSION: CanvasId = CanvasId::from_bytes([82; 16]);
const PROJECT: ProjectId = ProjectId::from_bytes([83; 16]);
const SOURCE: NodeId = NodeId::from_bytes([1; 16]);
const WRITER: NodeId = NodeId::from_bytes([2; 16]);
const EDITOR: NodeId = NodeId::from_bytes([3; 16]);
/// What feeds the card: a text, or a batch of three.
const FEED: NodeId = NodeId::from_bytes([4; 16]);
/// The card that is stopped.
const CARD: NodeId = NodeId::from_bytes([5; 16]);
/// A paid card that needs CARD's result.
const AFTER: NodeId = NodeId::from_bytes([6; 16]);
/// A text of its own, and a paid card fed by it.
const OTHER: NodeId = NodeId::from_bytes([7; 16]);
const ASIDE: NodeId = NodeId::from_bytes([8; 16]);

fn catalog() -> Catalog {
    let models = ["writer", "editor", "after", "aside"].map(|name| {
        format!(
            r#"[[model]]
id = "fixture.{name}"
provider = "mock"
provider_model = "{name}"
label = "Fixture {name}"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = {{ type = "per_call", price = "0.01 USD" }}
[[model.modes]]
id = "text-to-text"
output = "text"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
"#
        )
    });
    Catalog::from_toml(&models.concat()).unwrap()
}

/// Each task on its own thread, as in the app; `kill` aborts every task, as a process exit would.
struct Threads(Instant, Mutex<Vec<AbortHandle>>);
impl Threads {
    fn kill(&self) {
        self.1.lock().unwrap().drain(..).for_each(|task| task.abort());
    }
}
impl Runtime for Threads {
    fn spawn(&self, task: TaskFuture<()>) {
        let (task, handle) = abortable(task);
        self.1.lock().unwrap().push(handle);
        std::thread::spawn(move || {
            let _ = futures::executor::block_on(task);
        });
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        let (tx, rx) = futures::channel::oneshot::channel::<()>();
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

/// Answers `<model>(<prompt>)` and keeps every request as `<model>|<prompt>`.
#[derive(Clone, Default)]
struct Canned {
    calls: Arc<Mutex<Vec<String>>>,
    /// Requests starting with this text keep running, but for the first so many of them.
    stuck: Arc<Mutex<Option<(String, usize)>>>,
    /// Asked to cancel, it says no and keeps running the job.
    refuses: Arc<AtomicBool>,
    /// Asked to cancel, it says yes, too late for the job to notice.
    too_late: Arc<AtomicBool>,
    /// The jobs it stopped.
    stopped: Arc<Mutex<BTreeSet<usize>>>,
    /// Asked to cancel, it never answers.
    silent: Arc<AtomicBool>,
    cancels: Arc<AtomicUsize>,
    /// Jobs end blocked by the content filter instead of with a result.
    blocks: Arc<AtomicBool>,
    /// Results stop before their end, and leave a file with the provider.
    short: Arc<AtomicBool>,
    /// The connection drops before the editor's reply comes, once `lets_go`.
    loses: Arc<AtomicBool>,
    lets_go: Arc<AtomicBool>,
    /// The editor's jobs fail to be fetched, on the provider's side.
    ails: Arc<AtomicBool>,
    /// Takes one job at a time.
    one_at_a_time: Arc<AtomicBool>,
}

impl Canned {
    fn hold(&self, calls: &str, but_first: usize) {
        *self.stuck.lock().unwrap() = Some((calls.into(), but_first));
    }
    fn release(&self) {
        *self.stuck.lock().unwrap() = None;
    }
    /// How many requests of `model` were made.
    fn sent(&self, model: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|call| call.split('|').next() == Some(model)).count()
    }
    fn waits(&self, at: usize) -> bool {
        let Some((held, but_first)) = self.stuck.lock().unwrap().clone() else { return false };
        let calls = self.calls.lock().unwrap();
        calls[at].starts_with(&held) && calls[..at].iter().filter(|call| call.starts_with(&held)).count() >= but_first
    }
    fn result(&self, at: usize) -> Completed {
        let call = self.calls.lock().unwrap()[at].clone();
        let (model, prompt) = call.split_once('|').unwrap();
        let short = |why: &str| self.short.load(Ordering::SeqCst).then(|| why.to_owned());
        let made = Completed::new(vec![Output::Text(format!("{model}({prompt})"))]);
        Completed { cut_short: short("it stops before the end"), notice: short("1 file was left at the provider"), ..made }
    }
}

impl Provider for Canned {
    fn id(&self) -> &str {
        "mock"
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let prompt = job.inputs.iter().find_map(|input| match input {
            nodecraft_providers::JobInput::Text { text, .. } => Some(text.clone()),
            _ => None,
        });
        let at = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(format!("{}|{}", job.model, prompt.unwrap_or_default()));
            calls.len() - 1
        };
        let handle = JobHandle { remote_id: at.to_string(), data: serde_json::Value::Null };
        if job.model == "editor" && self.loses.load(Ordering::SeqCst) {
            let lets_go = Arc::clone(&self.lets_go);
            return Box::pin(async move {
                // Each task has a thread of its own.
                while !lets_go.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(ProviderError::new(ErrorKind::Network, "the connection dropped"))
            });
        }
        Box::pin(async move { Ok(Submission::Queued(handle)) })
    }
    fn poll<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        let at: usize = handle.remote_id.parse().unwrap();
        if self.ails.load(Ordering::SeqCst) && self.calls.lock().unwrap()[at].starts_with("editor|") {
            let error = ProviderError::new(ErrorKind::Server, "the result couldn't be fetched");
            return Box::pin(async move { Err(ProviderError { retry_after_ms: Some(1), ..error }) });
        }
        let progress = if self.stopped.lock().unwrap().contains(&at) {
            JobProgress::Failed(ProviderError::new(ErrorKind::Cancelled, "it was stopped"))
        } else if self.waits(at) {
            JobProgress::Running { fraction: None, message: None, partial: None }
        } else if self.blocks.load(Ordering::SeqCst) {
            JobProgress::Failed(ProviderError::new(ErrorKind::BlockedContent, "the result was withheld"))
        } else {
            JobProgress::Done(self.result(at))
        };
        Box::pin(async move { Ok(progress) })
    }
    fn cancel<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        if self.silent.load(Ordering::SeqCst) {
            return Box::pin(futures::future::pending());
        }
        let refused = self.refuses.load(Ordering::SeqCst);
        if !refused && !self.too_late.load(Ordering::SeqCst) {
            self.stopped.lock().unwrap().insert(handle.remote_id.parse().unwrap());
        }
        Box::pin(async move { if refused { Err(ProviderError::new(ErrorKind::Server, "it can't be stopped")) } else { Ok(()) } })
    }
    fn poll_interval_ms(&self, _progress: &JobProgress) -> u64 {
        2
    }
    fn max_jobs_at_once(&self) -> Option<usize> {
        self.one_at_a_time.load(Ordering::SeqCst).then_some(1)
    }
    /// A key it knows answers with the job it has.
    fn retry_ambiguous_submit(&self) -> bool {
        true
    }
}

/// What CARD is.
#[derive(Clone, Copy, PartialEq)]
enum Card {
    /// A technique of two paid steps, a writer and then an editor.
    Technique,
    /// The same over a batch of three texts.
    Batch,
    /// A writer making three variations.
    Variations,
    /// A writer.
    Plain,
    /// A writer, and AFTER is a technique: one step needs the writer's result, and the other, an
    /// editor, has a prompt of its own.
    Beside,
}

struct Fixture {
    session: Session,
    host: RunHost,
    canned: Canned,
    budget: JobBudget,
    runtime: Arc<Threads>,
    binding: RegisteredProvider,
}

/// FEED → CARD → AFTER, and OTHER → ASIDE beside them.
fn fixture(card: Card) -> Fixture {
    launch(card, &Canned::default(), None, None)
}

/// A launch on `project` (or a new one), its host keeping its runs in `journal`.
fn launch(card: Card, canned: &Canned, journal: Option<&MemoryJournal>, project: Option<Project>) -> Fixture {
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let fresh = project.is_none();
    let text = |id: NodeId, model: &str| {
        let model = [("model".into(), Value::Text(format!("fixture.{model}")))].into();
        kinds.get(TEXT_KIND).unwrap().instantiate_instance(id, Default::default(), &model).unwrap()
    };
    let technique = matches!(card, Card::Technique | Card::Batch | Card::Beside);
    let out = text(WRITER, "writer").outputs[0].name.clone();
    let wire = |id: u8, from: (NodeId, &str), to: (NodeId, &str)| Edge {
        id: EdgeId::from_bytes([id; 16]),
        from: Endpoint { node: from.0, port: from.1.into() },
        to: Endpoint { node: to.0, port: to.1.into() },
        order: 0,
    };
    let project = project.unwrap_or_else(|| {
        let mut project = Project::new(PROJECT, "Stopped cards").unwrap();
        Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
        let mut nodes = vec![text(ASIDE, "aside")];
        if card != Card::Beside {
            nodes.push(text(AFTER, "after"));
        }
        let mut edges = vec![wire(20, (OTHER, "out"), (ASIDE, "prompt"))];
        for (id, words) in [(SOURCE, "the sea"), (FEED, "the moon"), (OTHER, "the sun")] {
            if id == FEED && card == Card::Batch {
                let mut batch = kinds.get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(FEED, Default::default(), &Default::default()).unwrap();
                batch.params.insert("text".into(), Value::Text("one\ntwo\nthree".into()));
                nodes.push(batch);
                continue;
            }
            let words = [("text".into(), Value::Text(words.into()))].into();
            nodes.push(kinds.get("source.text").unwrap().instantiate_instance(id, Default::default(), &words).unwrap());
        }
        if card == Card::Beside {
            let mut editor = text(EDITOR, "editor");
            editor.params.insert("prompt".into(), Value::Text("the stars".into()));
            nodes.extend([text(WRITER, "after"), editor, text(CARD, "writer")]);
            edges.extend([wire(21, (SOURCE, "out"), (WRITER, "prompt")), wire(23, (FEED, "out"), (CARD, "prompt"))]);
        } else if technique {
            nodes.extend([text(WRITER, "writer"), text(EDITOR, "editor")]);
            edges.extend([wire(21, (SOURCE, "out"), (WRITER, "prompt")), wire(22, (WRITER, &out), (EDITOR, "prompt"))]);
        } else {
            let mut writer = text(CARD, "writer");
            if card == Card::Variations {
                writer.config.insert(VARIATIONS_CONFIG.into(), Value::Unsigned(Unsigned(3)));
            }
            nodes.push(writer);
            edges.extend([wire(23, (FEED, "out"), (CARD, "prompt")), wire(24, (CARD, &out), (AFTER, "prompt"))]);
        }
        for node in nodes {
            Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
        }
        for edge in edges {
            Change::Connect { canvas: C, edge }.apply(&mut project).unwrap();
        }
        project
    });
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Budgets::default())),
        session: "stopped-cards".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let runtime = Arc::new(Threads(Instant::now(), Mutex::default()));
    let mut host = RunHost::new(runtime.clone(), budget.clone()).with_retry(RetryPolicy { max_attempts: 1, ..Default::default() });
    if let Some(journal) = journal {
        host.open_journal(Box::new(journal.clone())).unwrap();
    }
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    // Publishing checks that every card in the technique can run.
    session.set_provider_routing(routing(canned, &[WRITER, EDITOR]).0).unwrap();
    if fresh && technique {
        let mut outputs = vec![json!({"node": EDITOR, "name": "Answer"})];
        let mut placed = CARD;
        let feed = if card == Card::Batch { "item" } else { "out" };
        let mut edges = vec![wire(25, (FEED, feed), (CARD, "subject")), wire(26, (CARD, "answer"), (AFTER, "prompt"))];
        if card == Card::Beside {
            outputs.push(json!({"node": WRITER, "name": "Other"}));
            (placed, edges) = (AFTER, vec![wire(25, (CARD, &out), (AFTER, "subject"))]);
        }
        let publish = json!({"canvas": C, "published": VERSION, "seed": NodeId::from_bytes([9; 16]), "technique": TechniqueId::from_bytes([9; 16]), "name": "Describe",
            "inputs": [{"node": SOURCE, "name": "Subject"}], "outputs": outputs});
        session.dispatch("technique.publish", &publish).unwrap();
        session.dispatch("technique.place", &json!({"canvas": C, "version": VERSION, "id": placed, "pos": {"x": 400.0, "y": 0.0}})).unwrap();
        for edge in edges {
            session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
        }
    }
    // Routes are per node, so the nodes inlined for the technique card are routed too.
    let canvas = session.document().canvases().get(&C).unwrap();
    let expanded = nodecraft_exec::technique::expand(session.document().canvases(), canvas, session.kinds()).unwrap();
    let nodes: Vec<NodeId> = [WRITER, EDITOR, CARD, AFTER, ASIDE].into_iter().chain(expanded.inner.keys().copied()).collect();
    let (routing, binding) = routing(canned, &nodes);
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);
    Fixture { session, host, canned: canned.clone(), budget, runtime, binding }
}

fn routing(canned: &Canned, nodes: &[NodeId]) -> (ProviderRouting, RegisteredProvider) {
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(canned.clone())).unwrap();
    for node in nodes {
        routing.select(*node, "mock", binding.target()).unwrap();
    }
    (routing, binding)
}

/// Quotes and accepts a run of every card.
fn start(f: &mut Fixture) {
    run(f, &[AFTER, ASIDE]);
}

/// Quotes and accepts a run of `nodes` and what they need.
fn run(f: &mut Fixture, nodes: &[NodeId]) {
    let request = json!({"canvas": C, "mode": "with_upstream", "nodes": nodes});
    let q = f.session.dispatch("run.quote", &request).unwrap();
    assert_eq!(q["allowed"], true, "{q}");
    let amounts: serde_json::Map<_, _> = q["totals"].as_object().unwrap().iter().map(|(currency, total)| (currency.clone(), total["micros"].clone())).collect();
    let mut start = request;
    start["accept"] = json!({"token": q["token"], "partial": q["complete"] != true, "unpriced_jobs": 0, "amounts": amounts});
    f.session.dispatch("run.start", &start).unwrap();
}

/// Pumps like a frame loop until `done`.
fn pump_until(f: &mut Fixture, what: &str, done: impl Fn(&Fixture) -> bool) -> Vec<RunNotice> {
    let mut notices = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(f) {
        notices.extend(f.host.pump(&mut f.session));
        assert!(Instant::now() < deadline, "{what}: {notices:?}, {:?}", f.canned.calls.lock().unwrap());
        std::thread::sleep(Duration::from_millis(1));
    }
    notices
}

fn drive(f: &mut Fixture) -> Vec<RunNotice> {
    pump_until(f, "the run never finished", |f| !f.host.is_busy())
}

/// As the stop button on CARD does.
fn stop(f: &mut Fixture) -> serde_json::Value {
    f.session.dispatch("run.cancel_all", &json!({"accept_loss": true, "canvas": C, "node": CARD})).unwrap()
}

/// Stops CARD, or its only job, which stops the card too.
fn stop_writer(f: &mut Fixture, by_job: bool) {
    if by_job {
        let writer = f.host.jobs().into_iter().find(|job| job.node == CARD && job.model.is_some()).unwrap();
        f.host.cancel(writer.key).unwrap();
    } else {
        stop(f);
    }
}

/// How many results `node` has.
fn results(f: &Fixture, node: NodeId) -> usize {
    f.session.document().canvases().get(&C).unwrap().nodes().get(&node).unwrap().history.len()
}

/// What `run.jobs` says of AFTER's jobs.
fn after_jobs(f: &mut Fixture) -> Vec<(String, bool, bool)> {
    let listed = f.session.dispatch("run.jobs", &json!({})).unwrap();
    let of_after = listed["jobs"].as_array().unwrap().iter().filter(|job| job["node"] == json!(AFTER));
    of_after.map(|job| (job["status"].as_str().unwrap().to_owned(), job["skipped"] == true, job["may_have_been_charged"] == true)).collect()
}

fn recorded(notices: &[RunNotice], node: NodeId) -> bool {
    notices.contains(&RunNotice::Recorded { canvas: C, node })
}

/// After CARD was stopped: the run ended, AFTER was never sent, the branch beside them finished,
/// nothing is left reserved, and running everything again works.
fn stopped_for_good(f: &mut Fixture, notices: &[RunNotice]) {
    assert_eq!(notices.last(), Some(&RunNotice::Finished { canvas: C }), "the run ends");
    assert_eq!(f.canned.sent("after"), 0, "what waits on the card isn't sent: {:?}", f.canned.calls.lock().unwrap());
    assert!(recorded(notices, ASIDE), "the independent branch carries on: {notices:?}");
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. })), "stopped cards haven't failed: {notices:?}");
    assert!(notices.contains(&RunNotice::Stopped { canvas: C, node: AFTER }), "the waiting card says it was stopped: {notices:?}");
    assert_eq!(after_jobs(f), [("Stopped before it was sent".to_owned(), true, false)]);
    assert!(f.host.running().is_empty() && f.host.waiting_cards().is_empty());
    let sent = f.canned.calls.lock().unwrap().len();
    {
        let log = f.budget.log.lock().unwrap();
        let open = log.entries().chain(log.pending()).filter(|entry| entry.status == Charge::Estimate).count();
        assert_eq!((open, log.entries().count()), (0, sent), "only what was sent is charged, and nothing stays reserved");
    }
    f.canned.release();
    let before = (results(f, CARD), results(f, AFTER));
    // CARD is asked for by name: with a variation kept, it has a result AFTER could do with.
    run(f, &[CARD, AFTER]);
    let notices = drive(f);
    assert!(recorded(&notices, CARD) && recorded(&notices, AFTER), "running it again works: {notices:?}");
    assert!(results(f, CARD) > before.0 && results(f, AFTER) > before.1);
}

/// The first step can't be stopped any more and finishes: the second is still never sent.
#[test]
fn a_stopped_techniques_next_step_is_never_sent() {
    let mut f = fixture(Card::Technique);
    f.canned.hold("writer|", 0);
    f.canned.refuses.store(true, Ordering::SeqCst);
    start(&mut f);
    let mut notices = pump_until(&mut f, "the writer was never sent", |f| f.canned.sent("writer") == 1 && results(f, ASIDE) == 1);
    stop(&mut f);
    notices.extend(pump_until(&mut f, "the provider was never asked", |f| f.canned.cancels.load(Ordering::SeqCst) == 1));
    f.canned.release();
    notices.extend(drive(&mut f));
    assert_eq!((f.canned.sent("writer"), f.canned.sent("editor")), (1, 0), "{:?}", f.canned.calls.lock().unwrap());
    let held = f.host.held_results();
    assert_eq!(held.len(), 1, "the writer's paid result is kept: {held:?}");
    stopped_for_good(&mut f, &notices);
}

/// Two items got through the first step before the stop: neither goes on to the second.
#[test]
fn a_stopped_batchs_finished_items_go_no_further() {
    let mut f = fixture(Card::Batch);
    f.canned.hold("writer|three", 0);
    start(&mut f);
    let mut notices = pump_until(&mut f, "the third item never ran alone", |f| {
        f.canned.sent("writer") == 3 && results(f, ASIDE) == 1 && f.host.jobs().iter().filter(|view| view.node == CARD && !view.state.is_final()).count() == 1
    });
    stop(&mut f);
    notices.extend(drive(&mut f));
    assert_eq!((f.canned.sent("writer"), f.canned.sent("editor")), (3, 0), "{:?}", f.canned.calls.lock().unwrap());
    assert_eq!(f.host.held_results().len(), 1, "the two finished items are kept: {:?}", f.host.held_results());
    assert!(f.host.made(C, CARD).is_some_and(|(_, made)| made.is_empty()), "but not on the card");
    stopped_for_good(&mut f, &notices);
}

/// One variation is done when the card is stopped: it is kept, and the next card isn't sent from it.
#[test]
fn a_card_after_stopped_variations_is_never_sent() {
    let mut f = fixture(Card::Variations);
    f.canned.hold("writer|", 1);
    start(&mut f);
    let mut notices = pump_until(&mut f, "two variations never ran alone", |f| {
        f.canned.sent("writer") == 3 && results(f, ASIDE) == 1 && f.host.jobs().iter().filter(|view| view.node == CARD && !view.state.is_final()).count() == 2
    });
    stop(&mut f);
    notices.extend(drive(&mut f));
    assert_eq!(f.canned.sent("writer"), 3);
    assert_eq!(results(&f, CARD), 1, "the finished variation is kept");
    let made = |f: &Fixture| f.host.made(C, CARD).map(|(run, made)| (run, made.to_vec())).unwrap();
    let history = |f: &Fixture| f.session.document().canvases()[&C].nodes()[&CARD].history.iter().map(|result| result.id).collect::<Vec<_>>();
    let first = made(&f);
    assert_eq!(first.1, history(&f), "the stopped run made it");
    stopped_for_good(&mut f, &notices);
    let second = made(&f);
    assert!(second.0 > first.0);
    assert_eq!(second.1, history(&f)[1..], "what the first run made isn't the second one's");
}

/// Stopping one job of a chain counts the same whether or not the provider obeys: the card after
/// it isn't sent. One variation of several is stopped alone.
#[test]
fn a_job_that_cant_be_cancelled_unlocks_nothing() {
    let key =
        |f: &Fixture| -> Option<JobKey> { f.host.jobs().iter().find(|view| view.node == CARD && view.sent && !view.state.is_final()).map(|view| view.key) };
    let mut f = fixture(Card::Plain);
    f.canned.hold("writer|", 0);
    f.canned.refuses.store(true, Ordering::SeqCst);
    start(&mut f);
    let mut notices = pump_until(&mut f, "the writer was never sent", |f| key(f).is_some() && results(f, ASIDE) == 1);
    let job = key(&f).unwrap();
    f.session.dispatch("run.cancel", &json!({"run": job.run, "job": job.job.0, "accept_loss": true})).unwrap();
    notices.extend(pump_until(&mut f, "the provider was never asked", |f| f.canned.cancels.load(Ordering::SeqCst) == 1));
    f.canned.release();
    notices.extend(drive(&mut f));
    assert!(recorded(&notices, CARD), "its paid result is kept on the card: {notices:?}");
    stopped_for_good(&mut f, &notices);

    let mut f = fixture(Card::Variations);
    f.canned.hold("writer|", 2);
    start(&mut f);
    let mut notices = pump_until(&mut f, "one variation never ran alone", |f| {
        f.canned.sent("writer") == 3 && f.host.jobs().iter().filter(|view| view.node == CARD && !view.state.is_final()).count() == 1
    });
    let last = f.host.jobs().iter().find(|view| view.node == CARD && !view.state.is_final()).map(|view| view.key).unwrap();
    f.host.cancel(last).unwrap();
    notices.extend(drive(&mut f));
    assert_eq!((f.canned.sent("after"), recorded(&notices, AFTER)), (1, true), "the card goes on with the other two: {notices:?}");
}

/// The provider had taken the stopped card's job, won't stop it and then blocks its result. That
/// job may be billed, whatever ended it; what waited behind it was never sent and isn't charged.
#[test]
fn a_stopped_job_the_provider_blocks_afterwards_may_still_be_billed() {
    let mut f = fixture(Card::Plain);
    f.canned.hold("writer|", 0);
    f.canned.refuses.store(true, Ordering::SeqCst);
    start(&mut f);
    let mut notices = pump_until(&mut f, "the writer was never sent", |f| f.canned.sent("writer") == 1 && results(f, ASIDE) == 1);
    stop(&mut f);
    notices.extend(pump_until(&mut f, "the provider was never asked", |f| f.canned.cancels.load(Ordering::SeqCst) == 1));
    f.canned.blocks.store(true, Ordering::SeqCst);
    f.canned.release();
    notices.extend(drive(&mut f));
    assert_eq!((f.canned.sent("writer"), f.canned.sent("after")), (1, 0), "{:?}", f.canned.calls.lock().unwrap());
    let listed = f.session.dispatch("run.jobs", &json!({})).unwrap();
    let of_card: Vec<_> = listed["jobs"].as_array().unwrap().iter().filter(|job| job["node"] == json!(CARD)).collect();
    assert_eq!(of_card.len(), 1, "{listed}");
    assert_eq!((of_card[0]["skipped"] == true, of_card[0]["may_have_been_charged"] == true), (false, true), "{listed}");
    assert_eq!(after_jobs(&mut f), [("Stopped before it was sent".to_owned(), true, false)]);
    assert!(notices.contains(&RunNotice::Stopped { canvas: C, node: AFTER }), "{notices:?}");
    let log = f.budget.log.lock().unwrap();
    let charged = |status: Charge| log.entries().chain(log.pending()).filter(|entry| entry.status == status).count();
    assert_eq!((charged(Charge::Unresolved), charged(Charge::Estimate)), (1, 0), "its reservation isn't handed back, and nothing else stays reserved");
}

/// The provider won't stop the stopped card's job and then cuts its result short. What arrived was
/// paid for: it is held and says all that is missing from it, and nothing that waited is sent.
#[test]
fn a_stopped_jobs_result_that_is_cut_short_is_held_and_says_so() {
    for card in [Card::Plain, Card::Technique] {
        let mut f = fixture(card);
        f.canned.hold("writer|", 0);
        f.canned.refuses.store(true, Ordering::SeqCst);
        start(&mut f);
        let mut notices = pump_until(&mut f, "the writer was never sent", |f| f.canned.sent("writer") == 1 && results(f, ASIDE) == 1);
        stop(&mut f);
        notices.extend(pump_until(&mut f, "the provider was never asked", |f| f.canned.cancels.load(Ordering::SeqCst) == 1));
        f.canned.short.store(true, Ordering::SeqCst);
        f.canned.release();
        notices.extend(drive(&mut f));
        assert_eq!((f.canned.sent("writer"), f.canned.sent("editor"), f.canned.sent("after")), (1, 0, 0), "{:?}", f.canned.calls.lock().unwrap());
        let held = f.host.held_results();
        let [held] = held.as_slice() else { panic!("{held:?}") };
        assert_eq!(held.reason, "it stops before the end; 1 file was left at the provider");
        assert!(!recorded(&notices, CARD) && results(&f, CARD) == 0, "it isn't passed off as whole: {notices:?}");
        assert!(notices.contains(&RunNotice::Stopped { canvas: C, node: AFTER }), "{notices:?}");
        let jobs = f.host.jobs();
        let job = jobs.iter().find(|view| view.node == CARD && !view.skipped).unwrap();
        assert!(job.may_have_been_charged(), "{job:?}");
    }
}

/// A cancel of everything while one job runs, and the provider won't stop it: nothing that waited
/// behind it is sent.
#[test]
fn cancelling_everything_covers_the_cards_still_waiting() {
    let mut f = fixture(Card::Plain);
    f.canned.hold("writer|", 0);
    f.canned.refuses.store(true, Ordering::SeqCst);
    start(&mut f);
    let mut notices = pump_until(&mut f, "the writer never ran alone", |f| {
        f.canned.sent("writer") == 1 && results(f, ASIDE) == 1 && f.host.jobs().iter().any(|view| view.node == CARD && view.sent)
    });
    f.host.pump(&mut f.session);
    assert_eq!(f.host.waiting_cards(), [(C, AFTER)].into());
    assert_eq!(f.host.holding_cards(), [(C, CARD)].into());
    let reply = f.session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap();
    assert_eq!(reply, json!({"cancelling": 1, "may_be_billed": 1, "waiting": 1, "not_started": 0}));
    notices.extend(pump_until(&mut f, "the provider was never asked", |f| f.canned.cancels.load(Ordering::SeqCst) == 1));
    assert!(f.host.waiting_cards().is_empty() && f.host.holding_cards().is_empty());
    f.canned.release();
    notices.extend(drive(&mut f));
    assert!(recorded(&notices, CARD), "{notices:?}");
    stopped_for_good(&mut f, &notices);
}

/// A card that only waits can be stopped: what runs before it finishes and is kept.
#[test]
fn a_waiting_card_can_be_stopped() {
    let mut f = fixture(Card::Plain);
    f.canned.hold("writer|", 0);
    start(&mut f);
    let mut notices = pump_until(&mut f, "the writer never ran alone", |f| f.canned.sent("writer") == 1 && results(f, ASIDE) == 1);
    f.host.pump(&mut f.session);
    // Nothing sent is at stake, so no loss has to be accepted.
    let reply = f.session.dispatch("run.cancel_all", &json!({"accept_loss": false, "canvas": C, "node": AFTER})).unwrap();
    assert_eq!(reply, json!({"cancelling": 0, "may_be_billed": 0, "waiting": 1, "not_started": 0}));
    f.host.pump(&mut f.session);
    f.canned.release();
    notices.extend(drive(&mut f));
    assert_eq!(f.canned.cancels.load(Ordering::SeqCst), 0, "the writer isn't disturbed");
    assert!(recorded(&notices, CARD), "{notices:?}");
    assert_eq!(f.canned.sent("after"), 0);
    assert_eq!(after_jobs(&mut f), [("Stopped before it was sent".to_owned(), true, false)]);
}

/// A run accepted since the last frame has no jobs yet: the card is stopped in it before anything
/// is sent, and the rest of the run goes ahead.
#[test]
fn a_card_stopped_before_its_run_started_is_never_sent() {
    for card in [Card::Technique, Card::Batch, Card::Variations, Card::Plain] {
        let mut f = fixture(card);
        start(&mut f);
        let reply = stop(&mut f);
        assert_eq!(reply, json!({"cancelling": 0, "may_be_billed": 0, "waiting": 0, "not_started": 1}));
        let notices = drive(&mut f);
        assert_eq!((f.canned.sent("writer"), f.canned.sent("editor"), f.canned.sent("aside")), (0, 0, 1), "{:?}", f.canned.calls.lock().unwrap());
        assert!(notices.contains(&RunNotice::Stopped { canvas: C, node: CARD }), "{notices:?}");
        stopped_for_good(&mut f, &notices);
    }
}

/// The status of the editor's job, while it isn't over.
fn editing(f: &Fixture) -> Option<String> {
    f.host.jobs().iter().find(|view| view.model.as_deref() == Some("editor") && !view.state.is_final()).map(|view| view.status())
}

/// A technique behind the stopped card has a step that doesn't need it. Its job, whose reply was
/// lost in an earlier run, waits in the queue to be sent again under its old key: that would buy it
/// if the first request never arrived, so it is stopped too, and counted.
#[test]
fn a_job_behind_a_stopped_card_that_waits_to_be_sent_again_is_stopped() {
    let mut f = fixture(Card::Beside);
    f.canned.loses.store(true, Ordering::SeqCst);
    f.canned.lets_go.store(true, Ordering::SeqCst);
    run(&mut f, &[CARD, AFTER]);
    drive(&mut f);
    assert_eq!(f.canned.sent("editor"), 1);
    f.canned.loses.store(false, Ordering::SeqCst);

    // Another card has the provider's only slot.
    f.canned.one_at_a_time.store(true, Ordering::SeqCst);
    f.canned.hold("aside|", 0);
    let routed: Vec<NodeId> = {
        let canvas = f.session.document().canvases().get(&C).unwrap();
        let expanded = nodecraft_exec::technique::expand(f.session.document().canvases(), canvas, f.session.kinds()).unwrap();
        [CARD, AFTER, ASIDE].into_iter().chain(expanded.inner.keys().copied()).collect()
    };
    f.session.set_provider_routing(routing(&f.canned, &routed).0).unwrap();
    run(&mut f, &[ASIDE]);
    pump_until(&mut f, "the slot was never taken", |f| f.canned.sent("aside") == 1);
    run(&mut f, &[CARD, AFTER]);
    pump_until(&mut f, "the editor was never queued", |f| editing(f).is_some());
    f.host.pump(&mut f.session);
    let before = f.canned.calls.lock().unwrap().len();
    let refused = f.session.dispatch("run.cancel_all", &json!({"accept_loss": false, "canvas": C, "node": CARD})).unwrap_err();
    assert!(refused.message.contains("1 of these 2 jobs"), "{}", refused.message);
    let reply = stop(&mut f);
    assert_eq!(reply, json!({"cancelling": 2, "may_be_billed": 1, "waiting": 0, "not_started": 0}));
    f.host.pump(&mut f.session);
    f.canned.release();
    let notices = drive(&mut f);
    assert_eq!(f.canned.calls.lock().unwrap().len(), before, "nothing more is sent: {:?}", f.canned.calls.lock().unwrap());
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. })), "{notices:?}");
    assert!(f.host.possibly_charged().contains(&(C, AFTER)), "its first request may have been charged");
    let unresolved = f.budget.log.lock().unwrap().entries().filter(|entry| entry.status == Charge::Unresolved).count();
    assert_eq!(unresolved, 1);

    // Running it again asks for the same job.
    run(&mut f, &[CARD, AFTER]);
    let notices = drive(&mut f);
    assert!(recorded(&notices, AFTER), "{notices:?}");
    let log = f.budget.log.lock().unwrap();
    assert!(log.entries().all(|entry| entry.status == Charge::Actual), "bought once: {log:?}");
}

/// The same for a job that would try again: it waits to when the card is stopped, or its attempt
/// fails after that. One whose job the provider has is only asked about, so it goes on.
#[test]
fn a_job_behind_a_stopped_card_is_not_tried_again() {
    for (waiting, by_job) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut f = fixture(Card::Beside);
        f.host = f.host.with_retry(RetryPolicy { max_attempts: 3, base_delay_ms: 300, max_delay_ms: 300 });
        f.canned.hold("writer|", 0);
        f.canned.loses.store(true, Ordering::SeqCst);
        f.canned.lets_go.store(waiting, Ordering::SeqCst);
        run(&mut f, &[CARD, AFTER]);
        let status = if waiting { "Retrying (attempt 2)" } else { "Generating" };
        pump_until(&mut f, "the editor never got there", |f| f.canned.sent("writer") == 1 && editing(f).as_deref() == Some(status));
        stop_writer(&mut f, by_job);
        f.host.pump(&mut f.session);
        f.canned.lets_go.store(true, Ordering::SeqCst);
        drive(&mut f);
        assert_eq!((f.canned.sent("editor"), f.canned.sent("after")), (1, 0), "waiting: {waiting}, by job: {by_job}, {:?}", f.canned.calls.lock().unwrap());
        assert!(f.host.possibly_charged().contains(&(C, AFTER)));
    }

    let mut f = fixture(Card::Beside);
    f.host = f.host.with_retry(RetryPolicy { max_attempts: 3, base_delay_ms: 300, max_delay_ms: 300 });
    f.canned.hold("writer|", 0);
    f.canned.ails.store(true, Ordering::SeqCst);
    run(&mut f, &[CARD, AFTER]);
    pump_until(&mut f, "the editor never got there", |f| f.canned.sent("writer") == 1 && editing(f).as_deref() == Some("Retrying (attempt 2)"));
    f.host.pump(&mut f.session);
    assert_eq!(stop(&mut f)["cancelling"], 1, "the writer");
    f.host.pump(&mut f.session);
    f.canned.ails.store(false, Ordering::SeqCst);
    drive(&mut f);
    assert_eq!((f.canned.sent("editor"), f.canned.sent("after"), f.canned.cancels.load(Ordering::SeqCst)), (1, 0, 1));
    let held = f.host.held_results();
    assert_eq!(held.len(), 1, "the editor's paid result is kept: {held:?}");
}

/// The project is being saved in the background while the card is stopped, so nothing the run reports
/// is taken in, for longer than a job waits to try again. A job behind the card whose attempt fails
/// meanwhile, or had just failed, is still not sent again.
#[test]
fn a_job_behind_a_stopped_card_is_not_tried_again_during_a_save() {
    // Stopped as a card, or as the card's only job.
    for (failed_first, by_job) in [(false, false), (true, false), (false, true)] {
        let mut f = fixture(Card::Beside);
        let gate = Arc::new(Gate::default());
        f.session.attach_storage(Box::new(MemoryStorage::default())).unwrap();
        f.session.set_save_runner(gate.clone());
        f.host = f.host.with_retry(RetryPolicy { max_attempts: 3, base_delay_ms: 1_000, max_delay_ms: 1_000 });
        f.canned.hold("writer|", 0);
        f.canned.loses.store(true, Ordering::SeqCst);
        run(&mut f, &[CARD, AFTER]);
        pump_until(&mut f, "the editor never got there", |f| f.canned.sent("writer") == 1 && editing(f).as_deref() == Some("Generating"));
        let save = f.session.dispatch("file.save_as", &json!({"location": "/projects/stopped.ncraft", "background": true})).unwrap();
        assert_eq!(save["saving"], true, "{save}");
        if failed_first {
            f.canned.lets_go.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(100));
        }
        stop_writer(&mut f, by_job);
        f.host.pump(&mut f.session);
        f.canned.lets_go.store(true, Ordering::SeqCst);
        let resent = Instant::now() + Duration::from_millis(2_000);
        while Instant::now() < resent {
            f.host.pump(&mut f.session);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(f.session.file_status().saving);
        assert_eq!(editing(&f).as_deref(), Some("Generating"), "what became of it waits for the save");
        assert_eq!(f.canned.sent("editor"), 1, "failed first: {failed_first}, by job: {by_job}, {:?}", f.canned.calls.lock().unwrap());
        gate.release();
        while f.session.poll_file().is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let notices = drive(&mut f);
        assert_eq!((f.canned.sent("editor"), f.canned.sent("after")), (1, 0), "{:?}", f.canned.calls.lock().unwrap());
        assert!(notices.contains(&RunNotice::Cancelled { canvas: C, node: AFTER }), "stopped, not failed: {notices:?}");
        assert!(f.host.possibly_charged().contains(&(C, AFTER)), "its only request may have been charged");
        assert!(f.budget.log.lock().unwrap().entries().all(|entry| entry.status == Charge::Unresolved), "and nothing stays reserved");
    }
}

/// Holds each save until the test releases it.
#[derive(Default)]
struct Gate(Mutex<Vec<SaveJob>>);
impl SaveRunner for Gate {
    fn spawn(&self, job: SaveJob) -> Result<(), SaveJob> {
        self.0.lock().unwrap().push(job);
        Ok(())
    }
}
impl Gate {
    fn release(&self) {
        let jobs = std::mem::take(&mut *self.0.lock().unwrap());
        jobs.into_iter().for_each(SaveJob::run);
    }
}

/// The provider takes the cancel of a job that finishes all the same, as fal and Replicate do. The
/// result is paid for: it goes on its card, also when the stop is only delivered after a restart, and
/// what waits on the card still isn't sent.
#[test]
fn a_job_that_finishes_although_its_cancel_was_taken_keeps_its_result() {
    for restarted in [false, true] {
        let journal = MemoryJournal::default();
        let canned = Canned::default();
        canned.hold("writer|", 0);
        canned.too_late.store(true, Ordering::SeqCst);
        canned.silent.store(restarted, Ordering::SeqCst);
        let mut f = launch(Card::Plain, &canned, Some(&journal), None);
        start(&mut f);
        pump_until(&mut f, "the writer's handle was never saved", |f| {
            results(f, ASIDE) == 1
                && journal.saved().is_some_and(|saved| saved.submitted.iter().any(|entry| entry.node == CARD && !entry.handle.remote_id.is_empty()))
        });
        stop(&mut f);
        pump_until(&mut f, "the provider was never asked", |f| f.canned.cancels.load(Ordering::SeqCst) == 1);
        canned.release();
        if restarted {
            f.runtime.kill();
            let project = f.session.document().clone();
            drop(f);
            canned.silent.store(false, Ordering::SeqCst);
            f = launch(Card::Plain, &canned, Some(&journal), Some(project));
            let binding = f.binding.clone();
            f.host.resume(&f.session, &binding);
        }
        let notices = drive(&mut f);
        assert!(recorded(&notices, CARD) && results(&f, CARD) == 1, "restarted: {restarted}, {notices:?}");
        assert_eq!((canned.sent("writer"), canned.sent("after")), (1, 0), "{:?}", canned.calls.lock().unwrap());
        let log = f.budget.log.lock().unwrap().clone();
        assert!(log.entries().all(|entry| entry.status == Charge::Actual), "what it cost is known: {log:?}");
        assert!(f.host.possibly_charged().is_empty() && journal.saved().unwrap().submitted.is_empty());
    }
}

/// Work that is never sent holds no budget: with room for exactly what was sent and one more run,
/// that run is still allowed.
#[test]
fn a_stop_leaves_the_budget_for_what_was_never_sent() {
    let mut f = fixture(Card::Technique);
    f.canned.hold("writer|", 0);
    start(&mut f);
    pump_until(&mut f, "the writer was never sent", |f| f.canned.sent("writer") == 1 && results(f, ASIDE) == 1);
    stop(&mut f);
    drive(&mut f);
    f.canned.release();
    // The writer and the card beside it were sent (0.02 USD); a new run costs 0.03 USD more.
    let cap = Money::new(Currency::USD, 50_000);
    f.host.set_budgets(&mut f.session, Budgets { session: Some(cap), ..Budgets::default() });
    let quote = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "with_upstream", "nodes": [AFTER]})).unwrap();
    assert_eq!((&quote["totals"]["USD"]["micros"], &quote["allowed"]), (&json!(30_000), &json!(true)), "{quote}");
}

/// The app is killed while a stopped card's job waits for the provider to answer the cancel. After
/// the restart the provider is asked again, the job is shown as stopping, nothing else is sent,
/// and the charge isn't left open.
#[test]
fn a_stopped_job_is_still_stopped_after_a_restart() {
    for refuses in [false, true] {
        let journal = MemoryJournal::default();
        let canned = Canned::default();
        canned.hold("writer|", 0);
        canned.silent.store(true, Ordering::SeqCst);
        let mut first = launch(Card::Plain, &canned, Some(&journal), None);
        start(&mut first);
        pump_until(&mut first, "the writer's handle was never saved", |f| {
            results(f, ASIDE) == 1
                && journal.saved().is_some_and(|saved| saved.submitted.iter().any(|entry| entry.node == CARD && !entry.handle.remote_id.is_empty()))
        });
        stop(&mut first);
        pump_until(&mut first, "the provider was never asked", |f| f.canned.cancels.load(Ordering::SeqCst) == 1);
        first.runtime.kill();
        let project = first.session.document().clone();
        drop(first);
        assert!(journal.saved().unwrap().submitted.iter().all(|entry| entry.stopped), "the stop is saved: {:?}", journal.saved());

        canned.silent.store(false, Ordering::SeqCst);
        canned.refuses.store(refuses, Ordering::SeqCst);
        let mut second = launch(Card::Plain, &canned, Some(&journal), Some(project));
        let binding = second.binding.clone();
        second.host.resume(&second.session, &binding);
        assert!(second.host.jobs().iter().any(|view| view.node == CARD && view.cancel_requested), "shown as stopping: {:?}", second.host.jobs());
        let mut notices = pump_until(&mut second, "the provider was never asked again", |f| f.canned.cancels.load(Ordering::SeqCst) == 2);
        canned.release();
        notices.extend(drive(&mut second));
        assert_eq!((canned.sent("writer"), canned.sent("after")), (1, 0), "nothing new is sent: {:?}", canned.calls.lock().unwrap());
        assert_eq!(recorded(&notices, CARD), refuses, "a result it couldn't stop is kept: {notices:?}");
        assert_eq!(notices.contains(&RunNotice::Cancelled { canvas: C, node: CARD }), !refuses, "{notices:?}");
        let log = second.budget.log.lock().unwrap().clone();
        assert!(log.entries().all(|entry| entry.status != Charge::Estimate), "{log:?}");
        assert!(journal.saved().unwrap().submitted.is_empty());
        run(&mut second, &[CARD, AFTER]);
        let notices = drive(&mut second);
        assert!(recorded(&notices, CARD) && recorded(&notices, AFTER), "running it again works: {notices:?}");
    }
}

/// A job restored but not followed yet (its provider isn't set up) can be stopped too.
#[test]
fn a_restored_job_can_be_stopped_before_it_is_followed() {
    let journal = MemoryJournal::default();
    let canned = Canned::default();
    canned.hold("writer|", 0);
    let mut first = launch(Card::Plain, &canned, Some(&journal), None);
    start(&mut first);
    pump_until(&mut first, "the writer's handle was never saved", |f| {
        results(f, ASIDE) == 1
            && journal.saved().is_some_and(|saved| saved.submitted.iter().any(|entry| entry.node == CARD && !entry.handle.remote_id.is_empty()))
    });
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);
    let mut second = launch(Card::Plain, &canned, Some(&journal), Some(project));
    second.host.pump(&mut second.session);
    let refused = second.session.dispatch("run.cancel_all", &json!({"accept_loss": false, "canvas": C, "node": CARD})).unwrap_err();
    assert!(refused.message.contains("already sent"), "{}", refused.message);
    assert_eq!(stop(&mut second)["may_be_billed"], 1);
    second.host.pump(&mut second.session);
    assert!(journal.saved().unwrap().submitted.iter().all(|entry| entry.stopped), "the stop is saved");
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    let notices = drive(&mut second);
    assert!(notices.contains(&RunNotice::Cancelled { canvas: C, node: CARD }), "{notices:?}");
    assert_eq!((canned.cancels.load(Ordering::SeqCst), canned.sent("writer"), canned.sent("after")), (1, 1, 0));
}
