//! Runs survive a restart (#508): the host journals the usage log and every accepted job's
//! handle, and after a "kill" (every task of the first host aborted mid-poll, its session gone) a
//! new host restores the journal, follows the job from its handle without sending it again,
//! charges it once and records its result. No live calls.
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
    run_host::{NewsKind, RunHost, RunNews, RunNotice},
    run_journal::{JOURNAL_VERSION, Journal, JournalStore, MemoryJournal},
};
use nodecraft_exec::{
    cost::{Charge, UsageEntry, UsageLog},
    driver::{Runtime, TaskFuture},
    scheduler::RetryPolicy,
};
use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Project};
use nodecraft_nodes::generation::TEXT_KIND;
use nodecraft_providers::mock::{MockModel, MockOutput, MockProvider};
use nodecraft_types::{CanvasId, Currency, EdgeId, Money, NodeId, ProjectId, Value};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([50; 16]);
const WRITER: NodeId = NodeId::from_bytes([1; 16]);
const SOURCE: NodeId = NodeId::from_bytes([2; 16]);
const PROJECT: ProjectId = ProjectId::from_bytes([51; 16]);
const MODEL: &str = "fixture.writer";
/// Polls the mock takes to finish: long enough that the first host is killed well before.
const POLLS: u32 = 1_000;

fn catalog() -> Catalog {
    Catalog::from_toml(&format!(
        r#"[[model]]
id = "{MODEL}"
provider = "mock"
provider_model = "mock-text"
label = "Fixture writer"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = {{ type = "per_call", price = "0.01 USD" }}
up_to = true
[[model.modes]]
id = "text-to-text"
output = "text"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
"#
    ))
    .unwrap()
}

/// Each task on its own thread, like the app's; `kill` aborts every task, as a process exit would.
/// Every sleep lasts at least `min_ms`, so a launch can be made too slow to finish before its kill;
/// with 0 a zero-length sleep is immediate.
#[derive(Default)]
struct Killable {
    tasks: Mutex<Vec<AbortHandle>>,
    min_ms: u64,
}
impl Killable {
    fn kill(&self) {
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
    }
}
impl Runtime for Killable {
    fn spawn(&self, task: TaskFuture<()>) {
        let (task, handle) = abortable(task);
        self.tasks.lock().unwrap().push(handle);
        std::thread::spawn(move || {
            let _ = futures::executor::block_on(task);
        });
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        let ms = ms.max(self.min_ms);
        if ms == 0 {
            return Box::pin(async {});
        }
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
        0
    }
}

struct Fixture {
    session: Session,
    host: RunHost,
    runtime: Arc<Killable>,
    binding: RegisteredProvider,
    budget: JobBudget,
}

fn project(kinds: &nodecraft_nodes::Registry) -> Project {
    let mut project = Project::new(PROJECT, "Resume").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let writer = kinds.get(TEXT_KIND).unwrap().instantiate_instance(WRITER, Default::default(), &[("model".into(), Value::Text(MODEL.into()))].into()).unwrap();
    Change::AddNode { canvas: C, node: writer }.apply(&mut project).unwrap();
    let source = kinds
        .get("source.text")
        .unwrap()
        .instantiate_instance(SOURCE, Default::default(), &[("text".into(), Value::Text("Describe the sea".into()))].into())
        .unwrap();
    Change::AddNode { canvas: C, node: source }.apply(&mut project).unwrap();
    let edge = Edge {
        id: EdgeId::from_bytes([3; 16]),
        from: Endpoint { node: SOURCE, port: "out".into() },
        to: Endpoint { node: WRITER, port: "prompt".into() },
        order: 0,
    };
    Change::Connect { canvas: C, edge }.apply(&mut project).unwrap();
    project
}

/// A launch: a new session on `project` (or a new one), a new host restoring `journal`.
fn launch(mock: &MockProvider, journal: &MemoryJournal, project_from: Option<Project>, min_ms: u64) -> (Fixture, Result<(), nodecraft_types::Error>) {
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let project = project_from.unwrap_or_else(|| project(&kinds));
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Default::default())),
        session: "resume".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let runtime = Arc::new(Killable { min_ms, ..Killable::default() });
    let mut host = RunHost::new(runtime.clone(), budget.clone()).with_retry(RetryPolicy { max_attempts: 1, ..Default::default() });
    let opened = host.open_journal(Box::new(journal.clone()));
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(mock.clone())).unwrap();
    routing.select(WRITER, "mock", binding.target()).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);
    (Fixture { session, host, runtime, binding, budget }, opened)
}

fn slow_mock() -> MockProvider {
    let mut slow = MockModel::new(MockOutput::Text);
    slow.polls = POLLS;
    slow.billable_units = Some(nodecraft_types::BillableUnits::parse("3").unwrap());
    slow.execution_ms = Some(3456);
    MockProvider::new("mock", [("mock-text".to_owned(), slow)])
}

fn start(f: &mut Fixture) {
    let request = json!({"canvas":C,"mode":"selected","nodes":[SOURCE, WRITER]});
    let q = f.session.dispatch("run.quote", &request).unwrap();
    assert_eq!(q["allowed"], true, "{q}");
    let amounts: serde_json::Map<_, _> = q["totals"].as_object().unwrap().iter().map(|(currency, total)| (currency.clone(), total["micros"].clone())).collect();
    let mut start = request;
    start["accept"] = json!({"token":q["token"],"partial":false,"unpriced_jobs":0,"amounts":amounts});
    f.session.dispatch("run.start", &start).unwrap();
}

fn pump_until(f: &mut Fixture, what: &str, done: impl Fn(&Fixture) -> bool) -> Vec<RunNotice> {
    let mut notices = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(f) {
        notices.extend(f.host.pump(&mut f.session));
        assert!(Instant::now() < deadline, "{what}: {notices:?} {:?}", f.host.jobs());
        std::thread::sleep(Duration::from_millis(1));
    }
    notices
}

fn history(s: &Session) -> Vec<nodecraft_graph::Generation> {
    s.document().canvases().get(&C).unwrap().nodes().get(&WRITER).unwrap().history.clone()
}

#[test]
fn a_job_cut_off_by_a_kill_is_followed_after_restart_charged_once_and_recorded() {
    let mock = slow_mock();
    let journal = MemoryJournal::default();
    let (mut first, opened) = launch(&mock, &journal, None, 50);
    opened.unwrap();
    start(&mut first);
    pump_until(&mut first, "the job's handle was never saved", |_| journal.saved().is_some_and(|saved| !saved.submitted.is_empty()));
    // Kill: every task stops mid-poll, and the session goes with the process. The source was
    // recorded (and saved with the project); the model job's result never arrived.
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);
    assert!(mock.polls() < u64::from(POLLS), "the job finished before the kill; raise POLLS");
    assert_eq!(mock.requests().len(), 1);
    let saved = journal.saved().unwrap();
    assert_eq!(saved.submitted.len(), 1, "{saved:?}");
    assert_eq!(saved.submitted[0].node, WRITER);
    assert!(saved.submitted[0].recipe.is_some(), "a single-job step can be recorded after a restart");
    let open: Vec<Charge> = saved.usage.entries().map(|e| e.status).collect();
    assert_eq!(open, [Charge::Estimate], "the reservation is saved open");

    let (mut second, opened) = launch(&mock, &journal, Some(project), 0);
    opened.unwrap();
    assert!(history(&second.session).is_empty());
    assert!(second.host.has_waiting());
    assert_eq!(second.host.waiting_adapters(PROJECT).into_iter().collect::<Vec<_>>(), ["mock"]);
    assert_eq!(second.host.waiting_adapters(ProjectId::from_bytes([9; 16])).len(), 0);
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    assert!(!second.host.has_waiting());
    assert!(second.host.is_busy());
    assert_eq!(second.host.running().into_iter().collect::<Vec<_>>(), [(C, WRITER)]);
    let followed: Vec<_> = second.host.jobs().iter().map(|job| (job.estimate.map(|m| m.micros), job.up_to)).collect();
    assert_eq!(followed, [(Some(10_000), true)], "its price is still the most it can cost");
    let notices = pump_until(&mut second, "the resumed job never ended", |f| !f.host.is_busy());
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: WRITER }), "{notices:?}");
    assert_eq!(mock.requests().len(), 1, "followed, never sent again");
    assert_eq!(mock.billed(), 1);
    let history = history(&second.session);
    assert_eq!(history.len(), 1);
    assert!(matches!(&history[0].outputs[0], Value::Text(t) if t.starts_with("mock-text: Describe the sea #")), "{history:?}");
    let billed: Vec<_> = history[0].settings.iter().map(|s| s.billable_units.map(|u| u.to_string())).collect();
    assert_eq!(billed, [Some("3".to_owned())], "a result recorded after a restart keeps its billed units (#437)");
    assert_eq!(history[0].settings[0].execution_ms, Some(3456));
    let charged = second.budget.log.lock().unwrap().entries().next().unwrap().idempotency_key.clone();
    assert_eq!(history[0].job_keys, Some(vec![charged]), "and the key its charge is found by (#1232)");
    let log = second.budget.log.lock().unwrap().clone();
    let rows: Vec<(u64, Charge)> = log.entries().map(|e| (e.cost.micros, e.status)).collect();
    assert_eq!(rows, [(10_000, Charge::Actual)], "charged once, at the estimate the mock didn't replace");
    // The journal now holds the settled log and no jobs.
    let saved = journal.saved().unwrap();
    assert!(saved.submitted.is_empty(), "{saved:?}");
    assert_eq!(saved.usage, log);
}

/// The jobs of the last session are followed together, and are one piece of news when the last of
/// them ends (#1233); one that was stopped is none.
#[test]
fn the_jobs_followed_after_a_restart_end_as_one() {
    for stopped in [false, true] {
        let mock = slow_mock();
        let journal = MemoryJournal::default();
        let (mut first, opened) = launch(&mock, &journal, None, 50);
        opened.unwrap();
        start(&mut first);
        start(&mut first);
        pump_until(&mut first, "the jobs' handles were never saved", |_| journal.saved().is_some_and(|saved| saved.submitted.len() == 2));
        first.runtime.kill();
        let project = first.session.document().clone();
        drop(first);
        let (mut second, opened) = launch(&mock, &journal, Some(project), 0);
        opened.unwrap();
        let binding = second.binding.clone();
        second.host.resume(&second.session, &binding);
        if stopped {
            second.host.cancel_all();
        }
        let mut news = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        while second.host.is_busy() {
            second.host.pump(&mut second.session);
            news.extend_from_slice(second.host.news());
            assert!(Instant::now() < deadline, "the followed jobs never ended: {news:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
        let kind = if stopped { NewsKind::Stopped } else { NewsKind::Ended };
        assert_eq!(news, [RunNews { run: Some(0), kind, took_ms: None }]);
        assert_eq!(history(&second.session).len(), if stopped { 0 } else { 2 });
    }
}

/// A job of the last session that can't be followed any more may have cost money (#1233): that is
/// news, told with the end of those that can. One that was stopped before the restart isn't.
#[test]
fn a_job_that_cannot_be_followed_after_a_restart_is_news() {
    use nodecraft_engine::run_journal::PluginGrant;
    let now = PluginGrant { package: "io.example.acme".into(), digest: format!("blake3:{}", "1".repeat(64)), epoch: 7 };
    for (jobs, follows, stopped, expected) in [(2, false, false, &[NewsKind::Failed][..]), (2, true, false, &[NewsKind::Failed]), (1, false, true, &[])] {
        let mock = slow_mock();
        let journal = MemoryJournal::default();
        let (mut first, _) = launch(&mock, &journal, None, 50);
        for _ in 0..jobs {
            start(&mut first);
        }
        pump_until(&mut first, "the jobs' handles were never saved", |_| journal.saved().is_some_and(|saved| saved.submitted.len() == jobs));
        first.runtime.kill();
        let project = first.session.document().clone();
        drop(first);
        // Every job but the first was sent under a grant that is gone.
        let mut rewritten = journal.saved().unwrap();
        for (index, entry) in rewritten.submitted.iter_mut().enumerate() {
            entry.plugin = Some(PluginGrant { epoch: if index == 0 { 7 } else { 6 }, ..now.clone() });
            entry.stopped = stopped;
        }
        journal.save(&rewritten).unwrap();
        let (mut second, opened) = launch(&mock, &journal, Some(project), 0);
        opened.unwrap();
        second.host.abandon_other_grants(PROJECT, "mock", &now);
        if follows {
            let binding = second.binding.clone();
            second.host.resume(&second.session, &binding);
        } else {
            second.host.abandon(PROJECT, "mock", "its plugin is no longer enabled or granted");
        }
        let mut news = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            second.host.pump(&mut second.session);
            news.extend_from_slice(second.host.news());
            if !second.host.is_busy() {
                break;
            }
            assert!(Instant::now() < deadline, "the followed job never ended: {news:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
        second.host.pump(&mut second.session);
        news.extend_from_slice(second.host.news());
        let expected: Vec<_> = expected.iter().map(|kind| RunNews { run: Some(0), kind: *kind, took_ms: None }).collect();
        assert_eq!(news, expected, "follows: {follows}, stopped: {stopped}");
        assert_eq!(history(&second.session).len(), usize::from(follows));
    }
}

#[test]
fn a_legacy_identity_job_is_reported_and_never_assigned_to_a_migrated_project() {
    let legacy = ProjectId::from_bytes([2; 16]);
    let mock = slow_mock();
    let journal = MemoryJournal::default();
    let kinds = GenerationCatalog::new(RunCatalog::new(catalog()).unwrap()).unwrap().registry().unwrap();
    let mut old = project(&kinds);
    Change::SetProjectId { id: legacy }.apply(&mut old).unwrap();
    let (mut first, opened) = launch(&mock, &journal, Some(old), 50);
    opened.unwrap();
    start(&mut first);
    pump_until(&mut first, "the legacy job's handle was never saved", |_| journal.saved().is_some_and(|saved| !saved.submitted.is_empty()));
    first.runtime.kill();
    let snapshot = nodecraft_format::Snapshot { project: first.session.document().clone(), assets: first.session.assets().clone(), epoch: 0 };
    drop(first);
    let migrated = Session::with_storage_origin(
        snapshot,
        Box::<nodecraft_format::MemoryStorage>::default(),
        nodecraft_format::StorageLocation::from_command("legacy.ncraft".into()).unwrap(),
    )
    .unwrap();
    let id = migrated.document().id();
    assert_ne!(id, legacy);
    let (mut second, opened) = launch(&mock, &journal, Some(migrated.document().clone()), 0);
    opened.unwrap();
    second.host.resume(&second.session, &second.binding);
    let notices = second.host.pump(&mut second.session);
    assert!(notices.iter().any(|notice| matches!(notice, RunNotice::Failed { reason, .. } if reason.contains("legacy starter identity") && reason.contains("will not be reassigned"))), "{notices:?}");
    assert!(second.host.has_waiting());
    assert!(!second.host.is_busy());
    assert!(second.host.waiting_targets(id).is_empty());
    assert!(history(&second.session).is_empty());
    assert_eq!(mock.requests().len(), 1, "migration must never replay a paid submit");
    let saved = journal.saved().unwrap();
    assert_eq!(saved.submitted.len(), 1);
    assert_eq!(saved.submitted[0].project, legacy);
    assert!(saved.usage.spent_in("resume", Some(id)).this_project.is_empty());
    assert_eq!(saved.usage.spent_in("resume", Some(legacy)).this_project.get(&Currency::USD).unwrap().micros, 10_000);
}

#[test]
fn an_estimate_left_open_without_a_handle_is_charged_as_unresolved() {
    // A submit that may or may not have reached the provider before the kill: its estimate was
    // saved but no handle came back, so the job can't be followed.
    let mut log = UsageLog::default();
    let entry = |key: &str| UsageEntry {
        project: None,
        at_ms: 0,
        session: "before".into(),
        node: WRITER,
        provider: "mock".into(),
        instance: None,
        model: MODEL.into(),
        cost: Money::new(Currency::USD, 10_000),
        idempotency_key: key.into(),
        status: Charge::Estimate,
        basis: None,
        quoted: None,
    };
    log.record(entry("lost")).unwrap();
    let journal = MemoryJournal::default();
    journal.save(&Journal { version: JOURNAL_VERSION, usage: log, submitted: Vec::new() }).unwrap();
    let (mut f, opened) = launch(&MockProvider::standard(), &journal, None, 0);
    opened.unwrap();
    let rows: Vec<(u64, Charge)> = f.budget.log.lock().unwrap().entries().map(|e| (e.cost.micros, e.status)).collect();
    assert_eq!(rows, [(10_000, Charge::Unresolved)]);
    assert!(!f.host.has_waiting());
    f.host.pump(&mut f.session);
    let saved = journal.saved().unwrap();
    assert_eq!(saved.usage.entries().map(|e| e.status).collect::<Vec<_>>(), [Charge::Unresolved], "the settlement is saved");
}

#[test]
fn a_damaged_journal_is_reported_and_replaced_by_a_new_one() {
    #[derive(Clone, Default)]
    struct Damaged(MemoryJournal, Arc<Mutex<bool>>);
    impl JournalStore for Damaged {
        fn load(&self) -> Result<Option<Journal>, nodecraft_types::Error> {
            if *self.1.lock().unwrap() { self.0.load() } else { Journal::from_bytes(b"{").map(Some) }
        }
        fn save(&self, journal: &Journal) -> Result<(), nodecraft_types::Error> {
            self.0.save(journal)
        }
        fn set_aside(&self) -> Result<(), nodecraft_types::Error> {
            *self.1.lock().unwrap() = true;
            Ok(())
        }
    }
    let store = Damaged::default();
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog()).unwrap()).unwrap();
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Default::default())),
        session: "resume".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let mut host = RunHost::new(Arc::new(Killable::default()), budget);
    assert!(host.open_journal(Box::new(store.clone())).is_err());
    assert!(*store.1.lock().unwrap(), "moved aside");
    let kinds = snapshot.registry().unwrap();
    let mut session = Session::with_registries(project(&kinds), Registry::builtins().unwrap(), kinds).unwrap();
    host.pump(&mut session);
    assert!(store.0.saved().is_some(), "a new journal is started");
}

#[test]
fn quitting_with_a_journal_suspends_the_job_instead_of_cancelling_it() {
    let mock = slow_mock();
    let journal = MemoryJournal::default();
    let (mut f, _) = launch(&mock, &journal, None, 50);
    start(&mut f);
    // A provider can see a request before its handle reaches the host. The write-ahead
    // estimate then survives, but there is no handle to resume until it is journaled.
    pump_until(&mut f, "the submitted job's handle was never saved", |_| journal.saved().is_some_and(|saved| saved.submitted.len() == 1));
    assert_eq!(mock.requests().len(), 1, "the saved job reached the provider");
    // Forget the handle in the store, so only `shut_down`'s own forced save can bring it back.
    let mut forgotten = journal.saved().unwrap();
    forgotten.submitted.clear();
    journal.save(&forgotten).unwrap();
    f.host.shut_down();
    f.runtime.kill();
    assert!(mock.cancelled().is_empty(), "left running at the provider");
    let saved = journal.saved().unwrap();
    assert_eq!(saved.submitted.len(), 1, "shutting down saves the running job for the next launch: {saved:?}");
}

/// A store that notes whether a save held an open estimate before the provider saw any request.
#[derive(Clone)]
struct Spy {
    inner: MemoryJournal,
    mock: MockProvider,
    ahead: Arc<Mutex<bool>>,
    fail: bool,
}
impl JournalStore for Spy {
    fn load(&self) -> Result<Option<Journal>, nodecraft_types::Error> {
        self.inner.load()
    }
    fn save(&self, journal: &Journal) -> Result<(), nodecraft_types::Error> {
        if journal.usage.entries().any(|e| e.status == Charge::Estimate) && self.mock.requests().is_empty() {
            *self.ahead.lock().unwrap() = true;
        }
        if self.fail {
            return Err(nodecraft_types::Error::new(nodecraft_types::ErrorKind::Internal, "the disk is full"));
        }
        self.inner.save(journal)
    }
}

fn spied(mock: &MockProvider, fail: bool) -> (Fixture, Spy) {
    let spy = Spy { inner: MemoryJournal::default(), mock: mock.clone(), ahead: Arc::default(), fail };
    let (mut f, _) = launch(mock, &MemoryJournal::default(), None, 0);
    f.host = RunHost::new(f.runtime.clone(), f.budget.clone()).with_retry(RetryPolicy { max_attempts: 1, ..Default::default() });
    f.host.open_journal(Box::new(spy.clone())).unwrap();
    let mut services = Services::default();
    f.host.register(&mut services).unwrap();
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog()).unwrap()).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let kinds = snapshot.registry().unwrap();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(mock.clone())).unwrap();
    routing.select(WRITER, "mock", binding.target()).unwrap();
    f.session = Session::with_registries(project(&kinds), Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    f.session.set_provider_routing(routing).unwrap();
    f.host.install(&mut f.session);
    (f, spy)
}

#[test]
fn a_paid_jobs_estimate_is_saved_before_it_is_sent() {
    // Otherwise a crash right after the submit leaves neither a handle nor an estimate, and a
    // billed job is never counted.
    let mock = MockProvider::standard();
    let (mut f, spy) = spied(&mock, false);
    start(&mut f);
    pump_until(&mut f, "the job never ended", |f| !f.host.is_busy());
    assert_eq!(mock.requests().len(), 1);
    assert!(*spy.ahead.lock().unwrap(), "the estimate was saved before the request");
}

#[test]
fn a_paid_job_whose_charge_cant_be_saved_is_not_sent() {
    let mock = MockProvider::standard();
    let (mut f, _) = spied(&mock, true);
    start(&mut f);
    let notices = pump_until(&mut f, "the job never ended", |f| !f.host.is_busy());
    assert!(mock.requests().is_empty(), "nothing reached the provider");
    assert!(notices.iter().any(|n| matches!(n, RunNotice::Failed { node: WRITER, reason, .. } if reason.contains("wasn't sent"))), "{notices:?}");
    let open = f.budget.log.lock().unwrap().entries().any(|e| e.status == Charge::Estimate);
    assert!(!open, "the estimate of a job never sent is released");
}

#[test]
fn nothing_is_sent_once_the_host_is_shutting_down() {
    let mock = MockProvider::standard();
    let journal = MemoryJournal::default();
    let (mut f, _) = launch(&mock, &journal, None, 0);
    start(&mut f);
    // Quitting saved the journal; a job sent after that save would be lost with the process.
    f.host.shut_down();
    pump_until(&mut f, "the job never ended", |f| !f.host.is_busy());
    assert!(mock.requests().is_empty());
}

#[test]
fn a_job_whose_project_never_comes_back_is_eventually_settled() {
    let mock = slow_mock();
    let journal = MemoryJournal::default();
    let (mut first, _) = launch(&mock, &journal, None, 50);
    start(&mut first);
    pump_until(&mut first, "the job's handle was never saved", |_| journal.saved().is_some_and(|saved| !saved.submitted.is_empty()));
    first.runtime.kill();
    drop(first);
    let mut saved = journal.saved().unwrap();
    saved.submitted[0].launches = nodecraft_engine::run_journal::MAX_PARKED_LAUNCHES;
    journal.save(&saved).unwrap();
    let (mut second, opened) = launch(&mock, &journal, None, 0);
    opened.unwrap();
    assert!(!second.host.has_waiting());
    let rows: Vec<Charge> = second.budget.log.lock().unwrap().entries().map(|e| e.status).collect();
    assert_eq!(rows, [Charge::Unresolved], "it may have been billed");
    let notices = second.host.pump(&mut second.session);
    assert!(notices.iter().any(|n| matches!(n, RunNotice::Failed { node: WRITER, .. })), "{notices:?}");
    assert!(journal.saved().unwrap().submitted.is_empty());
}

/// #369: a result a restarted job delivers to a card that is gone is held, not dropped, and is
/// recorded once the card is back.
#[test]
fn a_resumed_result_whose_card_is_gone_is_held_until_it_can_be_recorded() {
    let mock = slow_mock();
    let journal = MemoryJournal::default();
    let (mut first, _) = launch(&mock, &journal, None, 50);
    start(&mut first);
    pump_until(&mut first, "the job's handle was never saved", |_| journal.saved().is_some_and(|saved| !saved.submitted.is_empty()));
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);
    let (mut second, opened) = launch(&mock, &journal, Some(project), 0);
    opened.unwrap();
    second.session.dispatch("node.remove", &json!({"canvas": C, "id": WRITER})).unwrap();
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    let notices = pump_until(&mut second, "the resumed job never ended", |f| !f.host.is_busy());
    assert!(notices.iter().any(|n| matches!(n, RunNotice::Failed { node: WRITER, reason, .. } if reason.contains("the paid result is held"))), "{notices:?}");
    let held = second.host.held_results();
    assert!(matches!(held.as_slice(), [view] if view.node == WRITER && view.retry), "{held:?}");
    let id = held[0].id;

    second.session.dispatch("edit.undo", &json!({})).unwrap();
    second.session.dispatch("run.held_retry", &json!({"id": id})).unwrap();
    let notices = pump_until(&mut second, "the retry never settled", |f| f.host.held_results().is_empty());
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: WRITER }), "{notices:?}");
    assert_eq!(history(&second.session).len(), 1);
    assert_eq!(mock.requests().len(), 1, "never sent again");
    assert_eq!(second.budget.log.lock().unwrap().entries().count(), 1, "charged once");
}

/// A restarted job that finishes while another project is open delivers a result the provider may
/// not keep for long: it is held at once, and recorded without asking the provider again.
#[test]
fn a_resumed_result_that_arrives_while_its_project_is_closed_is_held_and_recorded_later() {
    let mock = slow_mock();
    let journal = MemoryJournal::default();
    let (mut first, _) = launch(&mock, &journal, None, 50);
    start(&mut first);
    pump_until(&mut first, "the job's handle was never saved", |_| journal.saved().is_some_and(|saved| !saved.submitted.is_empty()));
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);
    let (mut second, opened) = launch(&mock, &journal, Some(project), 0);
    opened.unwrap();
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    // Another project is opened before it finishes.
    let mut other = Session::new(Project::new(ProjectId::from_bytes([72; 16]), "Other").unwrap()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut notices = Vec::new();
    while second.host.is_busy() {
        notices.extend(second.host.pump(&mut other));
        assert!(Instant::now() < deadline, "the resumed job never ended: {notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
    let held = second.host.held_results();
    let [view] = held.as_slice() else { panic!("the delivered result is held: {held:?} {notices:?}") };
    assert!(view.node == WRITER && view.retry, "{view:?}");
    assert!(
        notices.iter().any(|n| matches!(n, RunNotice::Failed { reason, .. } if reason.contains("its project was closed") && reason.contains("held"))),
        "{notices:?}"
    );
    assert!(!second.host.has_waiting(), "nothing is left to ask the provider for");
    assert!(journal.saved().unwrap().submitted.is_empty());
    let rows: Vec<Charge> = second.budget.log.lock().unwrap().entries().map(|e| e.status).collect();
    assert_eq!(rows, [Charge::Actual], "charged once");

    // Back in its project, it is recorded from where it is held.
    let polls = mock.polls();
    second.session.dispatch("run.held_retry", &json!({"id": view.id})).unwrap();
    let notices = pump_until(&mut second, "the retry never settled", |f| f.host.held_results().is_empty());
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: WRITER }), "{notices:?}");
    assert_eq!(history(&second.session).len(), 1);
    assert_eq!((mock.polls(), mock.requests().len()), (polls, 1), "the provider isn't asked again");
}

/// The source's text changed and back while a run made something of the other one, over a restart (#1258): what
/// the writer shows is still exactly right, and the paid answer joins its history without taking that place.
/// With the text changed for good it is shown as ever.
#[test]
fn an_answer_to_other_words_after_a_restart_doesnt_replace_the_right_one() {
    for back in [true, false] {
        let mock = slow_mock();
        let journal = MemoryJournal::default();
        let say = |f: &mut Fixture, words: &str| {
            let set = json!({"canvas": C, "id": SOURCE, "name": "text", "value": Value::Text(words.into())});
            f.session.dispatch("node.param_set", &set).unwrap();
        };
        let (mut quick, opened) = launch(&mock, &journal, None, 0);
        opened.unwrap();
        start(&mut quick);
        pump_until(&mut quick, "the first answer never came", |f| !f.host.is_busy());
        let right = history(&quick.session).first().unwrap().id;
        let (mut first, opened) = launch(&mock, &journal, Some(quick.session.document().clone()), 50);
        opened.unwrap();
        drop(quick);
        say(&mut first, "Describe the hills");
        start(&mut first);
        pump_until(&mut first, "the job's handle was never saved", |_| journal.saved().is_some_and(|saved| !saved.submitted.is_empty()));
        first.runtime.kill();
        if back {
            say(&mut first, "Describe the sea");
        }
        let project = first.session.document().clone();
        drop(first);
        let (mut second, opened) = launch(&mock, &journal, Some(project), 0);
        opened.unwrap();
        let binding = second.binding.clone();
        second.host.resume(&second.session, &binding);
        pump_until(&mut second, "the resumed job never ended", |f| !f.host.is_busy());
        assert_eq!((history(&second.session).len(), mock.billed()), (2, 2));
        let came = history(&second.session).last().unwrap().id;
        let active = second.session.document().canvases().get(&C).unwrap().nodes().get(&WRITER).unwrap().active;
        assert_eq!(active, Some(if back { right } else { came }));
    }
}

/// Three variations of the writer cut off by a kill and followed after a restart (#808): they
/// land in any order, yet end up as an uninterrupted run leaves them.
/// Returns the session and the variations' ids in variant order, read from the saved recipes.
fn variations_after_restart(cards: bool) -> (Session, Vec<nodecraft_types::GenerationId>) {
    let mock = slow_mock();
    let journal = MemoryJournal::default();
    let (mut first, opened) = launch(&mock, &journal, None, 50);
    opened.unwrap();
    first.session.dispatch("node.variations_set", &json!({"canvas": C, "id": WRITER, "count": 3})).unwrap();
    first.session.dispatch("canvas.set_variation_cards", &json!({"canvas": C, "cards": cards})).unwrap();
    start(&mut first);
    pump_until(&mut first, "the variations' handles were never saved", |_| journal.saved().is_some_and(|saved| saved.submitted.len() == 3));
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);
    let mut order: Vec<_> = journal.saved().unwrap().submitted.iter().map(|job| job.recipe.clone().unwrap()).collect();
    // The first variant has the most after it.
    order.sort_by_key(|recipe| std::cmp::Reverse(recipe.later.len()));
    assert_eq!(order.iter().map(|r| r.later.len()).collect::<Vec<_>>(), [2, 1, 0]);
    let order: Vec<_> = order.into_iter().map(|recipe| recipe.generation).collect();
    let (mut second, opened) = launch(&mock, &journal, Some(project), 0);
    opened.unwrap();
    let binding = second.binding.clone();
    second.host.resume(&second.session, &binding);
    pump_until(&mut second, "the resumed variations never ended", |f| !f.host.is_busy());
    assert_eq!(mock.requests().len(), 3, "followed, never sent again");
    (second.session, order)
}

#[test]
fn variations_followed_after_a_restart_keep_their_order_in_the_history() {
    let (session, order) = variations_after_restart(false);
    let writer = session.document().canvases().get(&C).unwrap().nodes().get(&WRITER).unwrap();
    assert_eq!(writer.history.iter().map(|g| g.id).collect::<Vec<_>>(), order, "in variant order, however they landed");
    assert_eq!(writer.active, order.last().copied(), "the last variation is active, as uninterrupted");
}

#[test]
fn variations_followed_after_a_restart_go_on_cards_but_the_last() {
    let (session, order) = variations_after_restart(true);
    let canvas = session.document().canvases().get(&C).unwrap();
    let writer = canvas.nodes().get(&WRITER).unwrap();
    assert_eq!(writer.history.iter().map(|g| g.id).collect::<Vec<_>>(), order.get(2..).unwrap(), "the last variation stays on the writer");
    let cards: Vec<_> = canvas.nodes().values().filter(|n| n.id != WRITER && n.id != SOURCE).collect();
    assert_eq!(cards.len(), 2, "the two before it get cards");
    for card in cards {
        assert_eq!(card.history.len(), 1);
        assert!(canvas.edges().values().any(|e| e.from.node == SOURCE && e.to.node == card.id), "fed as the writer is");
    }
}

/// #174: the restored job of a provider that is gone (a plugin whose grant was withdrawn) is
/// given up: reported, and its charge settled as unresolved since it may have been billed.
#[test]
fn a_job_whose_provider_is_gone_is_given_up_and_charged_as_unresolved() {
    let mock = slow_mock();
    let journal = MemoryJournal::default();
    let (mut first, _) = launch(&mock, &journal, None, 50);
    start(&mut first);
    pump_until(&mut first, "the job's handle was never saved", |_| journal.saved().is_some_and(|saved| !saved.submitted.is_empty()));
    first.runtime.kill();
    let project = first.session.document().clone();
    drop(first);
    let (mut second, opened) = launch(&mock, &journal, Some(project), 0);
    opened.unwrap();
    second.host.abandon(PROJECT, "elsewhere", "its plugin is no longer enabled or granted");
    second.host.abandon(ProjectId::from_bytes([9; 16]), "mock", "its plugin is no longer enabled or granted");
    assert!(second.host.has_waiting(), "another adapter's or project's jobs are kept");
    second.host.abandon(PROJECT, "mock", "its plugin is no longer enabled or granted");
    assert!(!second.host.has_waiting());
    assert!(!second.host.is_busy(), "nothing is followed");
    let rows: Vec<Charge> = second.budget.log.lock().unwrap().entries().map(|e| e.status).collect();
    assert_eq!(rows, [Charge::Unresolved]);
    let notices = second.host.pump(&mut second.session);
    let failed: Vec<_> =
        notices.iter().filter_map(|n| if let RunNotice::Failed { node, reason, .. } = n { Some((*node, reason.clone())) } else { None }).collect();
    assert_eq!(failed, [(WRITER, "it couldn't be followed after a restart: its plugin is no longer enabled or granted; it may have been charged".to_owned())]);
    let saved = journal.saved().unwrap();
    assert!(saved.submitted.is_empty(), "{saved:?}");
    assert_eq!(saved.usage.entries().map(|e| e.status).collect::<Vec<_>>(), [Charge::Unresolved]);
    assert_eq!(mock.requests().len(), 1, "never sent again");
}

/// #174: a restored plugin job is followed only under the grant it was sent under. One sent
/// under another grant (an update, a re-grant) or saved without one is given up as possibly
/// charged; one sent under the grant that stands now stays waiting to be followed.
#[test]
fn a_restored_plugin_job_is_followed_only_under_the_grant_it_was_sent_under() {
    use nodecraft_engine::run_journal::PluginGrant;
    let now = PluginGrant { package: "io.example.acme".into(), digest: format!("blake3:{}", "1".repeat(64)), epoch: 7 };
    for (saved, kept, why) in [
        (Some(now.clone()), true, None),
        (Some(PluginGrant { epoch: 6, ..now.clone() }), false, Some("its plugin was updated or granted again since it was sent; it may have been charged")),
        (None, false, Some("it was saved without the grant its plugin ran under, so it isn't followed under today's; it may have been charged")),
    ] {
        let mock = slow_mock();
        let journal = MemoryJournal::default();
        let (mut first, _) = launch(&mock, &journal, None, 50);
        start(&mut first);
        pump_until(&mut first, "the job's handle was never saved", |_| journal.saved().is_some_and(|saved| !saved.submitted.is_empty()));
        first.runtime.kill();
        let project = first.session.document().clone();
        drop(first);
        let mut rewritten = journal.saved().unwrap();
        for entry in &mut rewritten.submitted {
            entry.plugin = saved.clone();
        }
        journal.save(&rewritten).unwrap();
        let (mut second, opened) = launch(&mock, &journal, Some(project), 0);
        opened.unwrap();
        second.host.abandon_other_grants(PROJECT, "mock", &now);
        assert_eq!(second.host.has_waiting(), kept, "{saved:?}");
        let notices = second.host.pump(&mut second.session);
        let failed: Vec<String> = notices.iter().filter_map(|n| if let RunNotice::Failed { reason, .. } = n { Some(reason.clone()) } else { None }).collect();
        match why {
            Some(why) => {
                assert_eq!(failed, [format!("it couldn't be followed after a restart: {why}")]);
                let rows: Vec<Charge> = second.budget.log.lock().unwrap().entries().map(|e| e.status).collect();
                assert_eq!(rows, [Charge::Unresolved]);
            }
            None => assert!(failed.is_empty(), "{failed:?}"),
        }
        assert_eq!(mock.requests().len(), 1, "never sent again");
    }
}

/// The project's file name goes into the journal beside the charges. One that starts with a
/// character nobody sees, then a space, must not cost the charges at the next launch.
#[test]
fn a_project_file_with_an_odd_name_keeps_the_journal_readable() {
    let mock = MockProvider::new("mock", [("mock-text".to_owned(), MockModel::new(MockOutput::Text))]);
    let journal = MemoryJournal::default();
    let (mut first, opened) = launch(&mock, &journal, None, 0);
    opened.unwrap();
    first.session.attach_storage(Box::<nodecraft_format::MemoryStorage>::default()).unwrap();
    first.session.dispatch("file.save_as", &json!({"location": "/projects/\u{200e} Harbour.ncraft"})).unwrap();
    start(&mut first);
    pump_until(&mut first, "the run never ended", |f| !f.host.is_busy() && !history(&f.session).is_empty());
    let project = first.session.document().clone();
    drop(first);

    let (second, opened) = launch(&mock, &journal, Some(project), 0);
    opened.expect("the journal is read again");
    let log = second.budget.log.lock().unwrap();
    assert_eq!(log.project_name(PROJECT), Some("Harbour"));
    assert_eq!(log.spent_in("resume", Some(PROJECT)).this_project.get(&Currency::USD).unwrap().micros, 10_000);
}

#[path = "run_resume508/older.rs"]
mod older;
#[path = "run_resume508/shared.rs"]
mod shared;
