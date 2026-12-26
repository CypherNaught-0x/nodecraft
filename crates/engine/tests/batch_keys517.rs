//! A batch item that may have been billed is run again under its old key (#517): a prompt whose
//! reply was lost on submit, or one the provider ran whose output then failed here, is kept with
//! its key in the partial result, and running the card again sends it under that key, so a
//! provider that keeps jobs by key answers with the job it already ran instead of charging for a
//! new one. A job the provider accepted is followed by its handle instead, whatever its provider
//! does with keys, and for a card on its own as for a batch: nothing is sent, so nothing can be
//! bought twice. An item the provider reported failed, or a cancelled one, runs under a fresh key: the
//! old key would only answer with the failure. A keyed fake provider only; no live calls.
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_catalog::Catalog;
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    key_marks::{KeyMark, Made},
    provider_keys::Keyed,
    provider_routing::{ProviderRouting, RegisteredProvider},
    run_cmds::RunCatalog,
    run_host::{RunHost, RunNotice},
    run_jobs::JobState,
};
use nodecraft_exec::{
    cost::{Budgets, Charge, UsageLog},
    driver::{Runtime, TaskFuture},
    scheduler::RetryPolicy,
};
use nodecraft_graph::{Canvas, Change, Generation, Missing, Project};
use nodecraft_nodes::generation::KIND;
use nodecraft_providers::{BoxFuture, Completed, ErrorKind, JobHandle, JobProgress, Output, Provider, ProviderError, ProviderJob, Submission};
use nodecraft_types::{CanvasId, Contract, DefaultPolicy, EdgeId, NodeId, ParamControl, ParamOwner, ParamRule, ParamSpec, ProjectId, Unsigned, Value};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([73; 16]);
const BATCH: NodeId = NodeId::from_bytes([1; 16]);
const PAINTER: NodeId = NodeId::from_bytes([2; 16]);
const MODEL: &str = "fixture.painter";

fn catalog(pricing: &str) -> Catalog {
    Catalog::from_toml(&format!(
        r#"[[model]]
id = "{MODEL}"
provider = "mock"
provider_model = "canned-image"
label = "Fixture painter"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = {{ {pricing} }}
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
"#
    ))
    .unwrap()
}

/// [`catalog`], its painter drawing a random seed for each job.
fn seeded_catalog() -> Catalog {
    let mut model = catalog(PER_CALL).models().next().unwrap().clone();
    let control = ParamControl::Seed { max: None };
    model.params.params.push(ParamSpec {
        name: "seed".into(),
        label: "Seed".into(),
        description: None,
        control,
        required: false,
        default: None,
        visible_if: None,
    });
    let mut contract = Contract::from_schema(MODEL, ParamOwner::Model, model.params.clone());
    contract.rules.push(ParamRule { default: Some(DefaultPolicy::RandomSeed), ..ParamRule::implied("seed") });
    model.parameter_contract = Some(contract);
    Catalog::from_models(vec![model]).unwrap()
}

const PER_CALL: &str = r#"type = "per_call", price = "0.01 USD""#;

/// Each task on its own thread; sleeps on a timer thread. Real concurrency, like the app's, but
/// no sleep takes longer than 20 ms, so backoffs don't slow the tests.
struct Threads {
    started: Instant,
    /// While `Some`, tasks wait here instead of starting.
    paused: Mutex<Option<Vec<TaskFuture<()>>>>,
}
impl Threads {
    fn new() -> Arc<Self> {
        Arc::new(Self { started: Instant::now(), paused: Mutex::default() })
    }
    fn pause(&self) {
        *self.paused.lock().unwrap() = Some(Vec::new());
    }
    /// Starts what waits. Each task that waited first does all it can at once, while the ones it
    /// starts still wait: a run's driver has taken in a cancel before any of its jobs runs.
    fn resume(&self) {
        let waiting = self.paused.lock().unwrap().replace(Vec::new()).unwrap_or_default();
        let mut idle = std::task::Context::from_waker(std::task::Waker::noop());
        let going: Vec<_> = waiting.into_iter().filter_map(|mut task| task.as_mut().poll(&mut idle).is_pending().then_some(task)).collect();
        let started = self.paused.lock().unwrap().take().unwrap_or_default();
        for task in going.into_iter().chain(started) {
            self.spawn(task);
        }
    }
}
impl Runtime for Threads {
    fn spawn(&self, task: TaskFuture<()>) {
        if let Some(waiting) = &mut *self.paused.lock().unwrap() {
            waiting.push(task);
            return;
        }
        std::thread::spawn(move || futures::executor::block_on(task));
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        let (tx, rx) = futures::channel::oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms.min(20)));
            let _ = tx.send(());
        });
        Box::pin(async move {
            let _ = rx.await;
        })
    }
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// How the provider treats a prompt sent under a key it hasn't seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Runs it at once.
    Answer,
    /// Runs it, bills it and loses the reply: the submit fails as a dropped connection.
    LoseReply,
    /// Runs it and answers with blocked content, with nothing to prove it wasn't billed.
    Withhold,
    /// Queues it; the first poll fails with a reply that can't be read, later ones find it done.
    SpoilFirstPoll,
    /// Queues it; every poll fails with a reply that can't be read.
    SpoilAlways,
    /// Queues it; what it made is too large to fetch, however often it is asked for.
    Oversized,
    /// Queues it and reports it failed.
    Fail,
    /// Queues it and never finishes.
    Hang,
    /// Queues it; every poll is refused, as with a key that was revoked meanwhile.
    LockedOut,
    /// Queues it; the provider can't be reached for the first forty polls.
    Outage,
    /// Queues it; the provider is overloaded for the first forty polls.
    Overloaded,
    /// Queues it; the provider is overloaded, whatever it is asked, a cancel too.
    Swamped,
    /// Queues it and runs it for good, and refuses to stop it.
    Stubborn,
    /// Queues it; the provider can't be reached after that, for a cancel either.
    Unreachable,
    /// Runs it and loses the reply, then turns away whatever is sent under its key as one request
    /// too many: a proven refusal, which says nothing about the job it already has.
    LoseThenRefuse,
    /// Turns it away at once as one request too many: a proven refusal, and nothing is billed.
    Refuse,
    /// Queues it; the provider made it but can't hand it over, as with a download link that
    /// expired: every poll fails on its side.
    Gone,
    /// Takes the request and never answers it.
    Mute,
}

/// A job the provider holds under its key.
#[derive(Clone, Debug)]
struct Held {
    prompt: String,
    failed: bool,
    stopped: bool,
    polls: usize,
}

/// A submit: the key it was sent under and its seed, if any.
#[derive(Clone)]
struct Sent {
    key: String,
    seed: Option<u64>,
}

/// Keeps every job by its idempotency key, as providers that honour keys do: a key it has seen
/// answers with the job it holds, and only a new key is billed.
#[derive(Clone, Default)]
struct Keeper {
    modes: Arc<Mutex<BTreeMap<String, Mode>>>,
    jobs: Arc<Mutex<BTreeMap<String, Held>>>,
    /// Every submit, in order. Its key and seed are noted at once, as jobs are sent side by side.
    submits: Arc<Mutex<Vec<Sent>>>,
    /// Says sending a job again under its key isn't safe, as providers that ignore keys do.
    ignores_keys: Arc<std::sync::atomic::AtomicBool>,
    /// Takes one job at a time: the others wait for their turn.
    one_at_a_time: Arc<std::sync::atomic::AtomicBool>,
    /// What it says an answered job cost, in micro-dollars.
    says_cost: Arc<Mutex<Option<u64>>>,
    /// Whose key this adapter has: an account knows what it was sent itself, and nothing of another's.
    account: u32,
}

impl Keeper {
    fn set(&self, prompt: &str, mode: Mode) {
        self.modes.lock().unwrap().insert(prompt.into(), mode);
    }
    fn mode(&self, prompt: &str) -> Mode {
        self.modes.lock().unwrap().get(prompt).copied().unwrap_or(Mode::Answer)
    }
    /// How many jobs it billed: one per new key.
    fn billed(&self) -> usize {
        self.jobs.lock().unwrap().len()
    }
    /// How often it was asked about its jobs.
    fn polls(&self) -> usize {
        self.jobs.lock().unwrap().values().map(|held| held.polls).sum()
    }
    /// The same provider, asked with the key of `account`.
    fn with_key_of(&self, account: u32) -> Self {
        Self { account, ..self.clone() }
    }
    /// It with the mark of its key, as an app window builds it.
    fn binding(&self) -> RegisteredProvider {
        let adapter: Arc<dyn Provider> = Arc::new(self.clone());
        let made = Made::new(Arc::clone(&adapter), Some(KeyMark::numbered(self.account)));
        RegisteredProvider::default_instance(adapter).unwrap().with_keys(Keyed::new(made))
    }
    /// What its account calls the job sent under `key`.
    fn job_of(&self, key: &str) -> String {
        if self.account == 0 { key.to_owned() } else { format!("{}/{key}", self.account) }
    }
    /// The same provider as a later launch meets it. The session that quit keeps polling the old
    /// one here, where its process never ends, so it can't use up this one's outage.
    fn after_a_quit(&self) -> Self {
        let mut jobs = self.jobs.lock().unwrap().clone();
        jobs.values_mut().for_each(|held| held.polls = 0);
        Self {
            modes: Arc::new(Mutex::new(self.modes.lock().unwrap().clone())),
            jobs: Arc::new(Mutex::new(jobs)),
            submits: Arc::new(Mutex::new(self.submits.lock().unwrap().clone())),
            ignores_keys: Arc::clone(&self.ignores_keys),
            one_at_a_time: Arc::clone(&self.one_at_a_time),
            says_cost: Arc::clone(&self.says_cost),
            account: self.account,
        }
    }
    fn note(&self, job: &ProviderJob) {
        let seed = job.params.get("seed").and_then(serde_json::Value::as_u64);
        self.submits.lock().unwrap().push(Sent { key: job.idempotency_key.clone(), seed });
    }
    /// Every key a submit was sent under, in order.
    fn sent(&self) -> Vec<String> {
        self.submits.lock().unwrap().iter().map(|sent| sent.key.clone()).collect()
    }
    /// The seed each submit was sent with, in the same order.
    fn seeds(&self) -> Vec<Option<u64>> {
        self.submits.lock().unwrap().iter().map(|sent| sent.seed).collect()
    }
    fn hold(&self, key: &str, prompt: &str, failed: bool) {
        self.jobs.lock().unwrap().insert(key.into(), Held { prompt: prompt.into(), failed, stopped: false, polls: 0 });
    }
}

fn prompt_of(job: &ProviderJob) -> String {
    job.inputs
        .iter()
        .find_map(|i| match i {
            nodecraft_providers::JobInput::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn queued(key: &str) -> Submission {
    Submission::Queued(JobHandle { remote_id: key.into(), data: serde_json::Value::Null })
}

/// Answers every request with "too many requests".
struct TooMany;
impl nodecraft_providers::Http for TooMany {
    fn send(&self, _: nodecraft_providers::HttpRequest) -> BoxFuture<'_, Result<nodecraft_providers::HttpResponse, ProviderError>> {
        let body = br#"{"detail": "too many requests"}"#.to_vec();
        Box::pin(async { Ok(nodecraft_providers::HttpResponse { status: 429, headers: vec![], body }) })
    }
    fn send_no_redirect(&self, request: nodecraft_providers::HttpRequest) -> BoxFuture<'_, Result<nodecraft_providers::HttpResponse, ProviderError>> {
        self.send(request)
    }
}

fn overloaded() -> ProviderError {
    ProviderError { retry_after_ms: Some(1), ..ProviderError::new(ErrorKind::Busy, "overloaded, try again later") }
}

fn unreachable_host() -> ProviderError {
    ProviderError { retry_after_ms: Some(1), ..ProviderError::new(ErrorKind::Network, "no route to host") }
}

impl Provider for Keeper {
    fn id(&self) -> &str {
        "mock"
    }
    fn max_jobs_at_once(&self) -> Option<usize> {
        self.one_at_a_time.load(std::sync::atomic::Ordering::SeqCst).then_some(1)
    }
    fn retry_ambiguous_submit(&self) -> bool {
        !self.ignores_keys.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn submit_with_delivery<'a>(
        &'a self,
        job: &'a ProviderJob,
        context: &'a nodecraft_providers::SubmitContext,
    ) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let known = self.jobs.lock().unwrap().contains_key(&self.job_of(&job.idempotency_key));
        let mode = self.mode(&prompt_of(job));
        if mode != Mode::Refuse && !(known && mode == Mode::LoseThenRefuse) {
            return self.submit(job);
        }
        self.note(job);
        // Only NodeCraft's own adapters can prove a refusal, so one of them reads it.
        Box::pin(async move {
            let key = nodecraft_providers::secrets::Secret::new("fixture-key-not-real").unwrap();
            let limited = nodecraft_providers::bfl::Bfl::new(key, Arc::new(TooMany));
            let params = json!({"width": 64, "height": 64}).as_object().cloned().unwrap();
            let request = ProviderJob { model: nodecraft_providers::bfl::MODEL.into(), params, ..job.clone() };
            limited.submit_with_delivery(&request, context).await
        })
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        self.note(job);
        let key = self.job_of(&job.idempotency_key);
        let prompt = prompt_of(job);
        if self.mode(&prompt) == Mode::Mute {
            return Box::pin(futures::future::pending());
        }
        let known = self.jobs.lock().unwrap().get(&key).cloned();
        let answer = match known {
            Some(held) if held.failed || self.mode(&prompt) == Mode::Swamped => Ok(queued(&key)),
            Some(_) => Ok(Submission::Finished(Completed::new(vec![image()]))),
            None => match self.mode(&prompt) {
                Mode::Answer => {
                    self.hold(&key, &prompt, false);
                    let mut done = Completed::new(vec![image()]);
                    done.usage.cost = self.says_cost.lock().unwrap().map(|micros| nodecraft_types::Money::new(nodecraft_types::Currency::USD, micros));
                    Ok(Submission::Finished(done))
                }
                Mode::LoseReply | Mode::LoseThenRefuse | Mode::Refuse => {
                    self.hold(&key, &prompt, false);
                    Err(ProviderError::new(ErrorKind::Network, "the connection dropped"))
                }
                Mode::Withhold => {
                    self.hold(&key, &prompt, false);
                    Err(ProviderError::new(ErrorKind::BlockedContent, "the result was withheld"))
                }
                Mode::Mute
                | Mode::SpoilFirstPoll
                | Mode::SpoilAlways
                | Mode::Oversized
                | Mode::Hang
                | Mode::LockedOut
                | Mode::Outage
                | Mode::Overloaded
                | Mode::Swamped
                | Mode::Stubborn
                | Mode::Unreachable
                | Mode::Gone => {
                    self.hold(&key, &prompt, false);
                    Ok(queued(&key))
                }
                Mode::Fail => {
                    self.hold(&key, &prompt, true);
                    Ok(queued(&key))
                }
            },
        };
        Box::pin(async move { answer })
    }
    fn poll<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        let progress = {
            let mut jobs = self.jobs.lock().unwrap();
            match jobs.get_mut(&handle.remote_id) {
                None => Err(ProviderError::new(ErrorKind::NotFound, "no such job")),
                Some(held) if held.stopped => Ok(JobProgress::Failed(ProviderError::new(ErrorKind::Cancelled, "it was stopped"))),
                Some(held) if held.failed => Ok(JobProgress::Failed(ProviderError::new(ErrorKind::JobFailed, "the model refused"))),
                Some(held) => {
                    held.polls += 1;
                    match self.modes.lock().unwrap().get(&held.prompt).copied() {
                        Some(Mode::Hang | Mode::Stubborn) => Ok(JobProgress::Running { fraction: None, message: None, partial: None }),
                        Some(Mode::LockedOut) => Err(ProviderError::new(ErrorKind::Auth, "the key was refused")),
                        Some(Mode::Outage) if held.polls <= 40 => {
                            Err(ProviderError { retry_after_ms: Some(1), ..ProviderError::new(ErrorKind::Network, "no route to host") })
                        }
                        Some(Mode::Overloaded) if held.polls <= 40 => Err(overloaded()),
                        Some(Mode::Swamped) => Err(overloaded()),
                        Some(Mode::Unreachable) => Err(unreachable_host()),
                        Some(Mode::Gone) => {
                            Err(ProviderError { retry_after_ms: Some(1), ..ProviderError::new(ErrorKind::Server, "the result couldn't be downloaded") })
                        }
                        Some(Mode::SpoilFirstPoll) if held.polls == 1 => Err(ProviderError::new(ErrorKind::Malformed, "the reply can't be read")),
                        Some(Mode::SpoilAlways) => Err(ProviderError::new(ErrorKind::Malformed, "the reply can't be read")),
                        Some(Mode::Oversized) => Err(ProviderError::new(ErrorKind::TooLarge, "1 file was left in your account")),
                        _ => Ok(JobProgress::Done(Completed::new(vec![image()]))),
                    }
                }
            }
        };
        Box::pin(async move { progress })
    }
    fn cancel<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        let prompt = self.jobs.lock().unwrap().get(&handle.remote_id).map(|held| held.prompt.clone());
        let answer = match prompt.map(|prompt| self.mode(&prompt)) {
            Some(Mode::Swamped) => Err(overloaded()),
            Some(Mode::Stubborn) => Err(ProviderError::new(ErrorKind::UnsupportedInput, "it can't be stopped")),
            Some(Mode::Unreachable) => Err(unreachable_host()),
            _ => {
                if let Some(held) = self.jobs.lock().unwrap().get_mut(&handle.remote_id) {
                    held.stopped = true;
                }
                Ok(())
            }
        };
        Box::pin(async move { answer })
    }
    fn poll_interval_ms(&self, _progress: &JobProgress) -> u64 {
        5
    }
}

struct Fixture {
    session: Session,
    host: RunHost,
    keeper: Keeper,
    budget: JobBudget,
    binding: RegisteredProvider,
    runtime: Arc<Threads>,
}

/// A batch of two prompts into an image card: one job per prompt.
fn fixture() -> Fixture {
    fixture_of(catalog(PER_CALL))
}

fn fixture_of(catalog: Catalog) -> Fixture {
    let mut f = fixture_from(&Keeper::default(), "", catalog);
    let edge = json!({"id": EdgeId::from_bytes([10; 16]), "from": {"node": BATCH, "port": "item"}, "to": {"node": PAINTER, "port": "prompt"}, "order": 0});
    f.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    f
}

/// The image card alone, its prompt written on it, on `keeper`.
fn fixture_on(keeper: &Keeper, prompt: &str) -> Fixture {
    fixture_from(keeper, prompt, catalog(PER_CALL))
}

fn fixture_priced(keeper: &Keeper, prompt: &str, pricing: &str) -> Fixture {
    fixture_from(keeper, prompt, catalog(pricing))
}

fn fixture_from(keeper: &Keeper, prompt: &str, catalog: Catalog) -> Fixture {
    let kinds = GenerationCatalog::new(RunCatalog::new(catalog.clone()).unwrap()).unwrap().registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([74; 16]), "Batch keys").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let values = [("model".into(), Value::Text(MODEL.into())), ("prompt".into(), Value::Text(prompt.into()))].into();
    let painter = kinds.get(KIND).unwrap().instantiate_instance(PAINTER, Default::default(), &values).unwrap();
    let mut batch = kinds.get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(BATCH, Default::default(), &Default::default()).unwrap();
    batch.params.insert("text".into(), Value::Text("a fox\nan owl".into()));
    for node in [batch, painter] {
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    fixture_with(keeper, project, UsageLog::default(), catalog, 1)
}

/// `project` open in a new session, with a new host that has `usage` and tries a job `attempts`
/// times.
fn fixture_with(keeper: &Keeper, project: Project, usage: UsageLog, catalog: Catalog, attempts: u32) -> Fixture {
    let keeper = keeper.clone();
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(usage)),
        budgets: Arc::new(Mutex::new(Budgets::default())),
        session: "batch-keys".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let runtime = Threads::new();
    let host = RunHost::new(runtime.clone(), budget.clone()).with_retry(RetryPolicy { max_attempts: attempts, ..Default::default() });
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    host.register_resolution(&mut services).unwrap();
    let (routing, binding) = routed(&keeper);
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);
    Fixture { session, host, keeper, budget, binding, runtime }
}

fn routed(keeper: &Keeper) -> (ProviderRouting, RegisteredProvider) {
    let mut routing = ProviderRouting::new();
    let binding = routing.bind(keeper.binding()).unwrap();
    routing.select(PAINTER, "mock", binding.target()).unwrap();
    (routing, binding)
}

/// The key of `account` is in use from here on, wherever it was changed: the app builds its adapters anew.
fn use_key(f: &mut Fixture, account: u32) {
    f.keeper = f.keeper.with_key_of(account);
    let (routing, binding) = routed(&f.keeper);
    f.session.set_provider_routing(routing).unwrap();
    f.binding = binding;
}

/// Quotes and accepts a run of the painter.
fn start(f: &mut Fixture) {
    start_nodes(f, &[PAINTER]);
}

/// Quotes and accepts a run of `nodes`, returning the quote.
fn start_nodes(f: &mut Fixture, nodes: &[NodeId]) -> serde_json::Value {
    let request = json!({"canvas":C,"mode":"selected","nodes":nodes});
    let q = f.session.dispatch("run.quote", &request).unwrap();
    assert_eq!(q["allowed"], true, "{q}");
    let amounts: serde_json::Map<_, _> = q["totals"].as_object().unwrap().iter().map(|(currency, total)| (currency.clone(), total["micros"].clone())).collect();
    let mut start = request;
    start["accept"] = json!({"token":q["token"],"partial":q["complete"] != true,"unpriced_jobs":2,"amounts":amounts});
    f.session.dispatch("run.start", &start).unwrap();
    q
}

/// Pumps like a frame loop until the host is idle.
fn drive(f: &mut Fixture) -> Vec<RunNotice> {
    let mut notices = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        notices.extend(f.host.pump(&mut f.session));
        if !f.host.is_busy() {
            return notices;
        }
        assert!(Instant::now() < deadline, "the run never finished: {notices:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn run(f: &mut Fixture) -> Vec<RunNotice> {
    start(f);
    drive(f)
}

fn active(f: &Fixture) -> Generation {
    let node = f.session.document().canvases().get(&C).unwrap().nodes().get(&PAINTER).unwrap().clone();
    node.history.iter().find(|g| Some(g.id) == node.active).unwrap().clone()
}

fn image() -> Output {
    let pixels: Vec<u8> = (0..4u32 * 4).flat_map(|i| [(i % 251) as u8, 80, 160, 255]).collect();
    let png = nodecraft_media::encode_png(4, 4, &pixels, &nodecraft_media::Limits::default()).unwrap();
    Output::Bytes { mime: "image/png".into(), bytes: Arc::from(png) }
}

/// The owl's item of the active partial result: why it is missing and the keys kept with it.
fn missing_owl(f: &Fixture) -> (Missing, Vec<String>) {
    let generation = active(f);
    let incomplete = generation.incomplete.clone().unwrap_or_else(|| panic!("a partial result: {generation:?}"));
    let [owl] = incomplete.missing.as_slice() else { panic!("{incomplete:?}") };
    assert_eq!(owl.item, 1, "the owl is the second prompt");
    (owl.why, owl.keys.iter().map(|k| k.key.clone()).collect())
}

/// The usage log's entries for `key`.
fn charges_under(f: &Fixture, key: &str) -> usize {
    f.budget.log.lock().unwrap().entries().filter(|e| e.idempotency_key == key).count()
}

#[test]
fn a_lost_reply_is_sent_again_under_its_old_key_and_not_charged_twice() {
    let mut f = fixture();
    f.keeper.set("an owl", Mode::LoseReply);
    run(&mut f);
    let (why, keys) = missing_owl(&f);
    let [key] = keys.as_slice() else { panic!("the owl's key is kept: {keys:?}") };
    assert_eq!(why, Missing::Failed);
    assert_eq!(f.keeper.billed(), 2, "the provider ran both");

    f.keeper.set("an owl", Mode::Answer);
    run(&mut f);
    let generation = active(&f);
    assert!(generation.incomplete.is_none(), "the owl's job completes the result: {generation:?}");
    assert_eq!(f.keeper.billed(), 2, "the owl's job is the one already paid for");
    assert_eq!(f.keeper.sent().last(), Some(key), "sent again under its old key");
    assert_eq!(f.keeper.sent().len(), 3, "the fox isn't sent again");
    assert_eq!(charges_under(&f, key), 1, "one charge in the usage log");
    // Both were charged in the first run, and the result the second one completed says so (#1232).
    let cost = details(&mut f, 0).cost;
    assert_eq!((cost.sent, cost.calls, cost.traced, cost.says.as_str()), (2, 2, true, "0.02 USD, estimated"));
}

#[test]
fn an_output_that_failed_here_is_followed_again_rather_than_bought_again() {
    let mut f = fixture();
    f.keeper.set("an owl", Mode::SpoilFirstPoll);
    run(&mut f);
    let (why, keys) = missing_owl(&f);
    let [key] = keys.as_slice() else { panic!("the owl's key is kept: {keys:?}") };
    assert_eq!(why, Missing::Failed);

    run(&mut f);
    assert!(active(&f).incomplete.is_none(), "the owl's job completes the result");
    assert_eq!(f.keeper.billed(), 2, "nothing new is billed");
    assert_eq!(f.keeper.sent().len(), 2, "the provider's handle is polled again, nothing is submitted");
    assert_eq!(charges_under(&f, key), 1);
}

/// The provider answers an old key with the result it made then, so the seed recorded with that
/// result must be the one it was made with, whether the job is sent again or only polled again.
#[test]
fn a_job_sent_again_under_its_old_key_keeps_its_seed() {
    for mode in [Mode::LoseReply, Mode::Withhold, Mode::SpoilFirstPoll] {
        let mut f = fixture_of(seeded_catalog());
        f.keeper.set("an owl", mode);
        run(&mut f);
        assert_eq!(f.host.jobs().iter().filter(|job| job.may_have_been_charged()).count(), 1, "{mode:?}: the owl's job may be billed");
        let (_, keys) = missing_owl(&f);
        let at = f.keeper.sent().iter().position(|key| *key == keys[0]).unwrap();
        let first = f.keeper.seeds()[at].expect("a seed is drawn");

        f.keeper.set("an owl", Mode::Answer);
        run(&mut f);
        assert_eq!(f.keeper.billed(), 2, "{mode:?}");
        let generation = active(&f);
        assert!(generation.incomplete.is_none());
        let owl = generation.settings.iter().find(|job| job.item == Some(1)).unwrap();
        assert_eq!(owl.params.get("seed"), Some(&Value::Unsigned(Unsigned(first))), "{mode:?}");
        let seeds = f.keeper.seeds();
        assert!(seeds.iter().skip(2).all(|seed| *seed == Some(first)), "{mode:?}: sent again as it was: {seeds:?}");
    }
}

/// What `history.settings` says about the active result (#1232).
fn details(f: &mut Fixture, call: usize) -> nodecraft_engine::result_settings::Details {
    let generation = active(f).id;
    let at = nodecraft_engine::result_settings::Recorded { canvas: C, id: PAINTER, generation, call };
    f.session.result_settings(at).unwrap()
}

/// A result says which seeds its run drew and what the run was charged (#1232), and putting its
/// seed back sends the same number again.
#[test]
fn a_result_knows_its_drawn_seeds_and_what_it_cost() {
    use nodecraft_engine::result_settings::Chosen;
    let mut f = fixture_of(seeded_catalog());
    run(&mut f);
    let result = active(&f);
    assert!(result.settings.iter().all(|job| job.drawn == Some(vec!["seed".to_owned()])), "{:?}", result.settings);
    let owl = details(&mut f, 1);
    assert_eq!((owl.calls, owl.item, owl.items, owl.prompt.unwrap().text.as_str()), (2, Some(1), 2, "an owl"));
    assert_eq!(owl.settings[0].seed, Some(Chosen::Run));
    assert_eq!((owl.cost.calls, owl.cost.says.as_str()), (2, "0.02 USD, estimated"), "both of its jobs, at the price they were quoted");

    // Another run's charges stay with that run's result.
    let first = result.id;
    let restore = json!({"canvas": C, "id": PAINTER, "generation": first, "call": 1, "what": "seed"});
    f.session.dispatch("history.restore_settings", &restore).unwrap();
    let sent = f.keeper.sent().len();
    assert!(!f.host.is_busy() && f.keeper.billed() == 2, "putting a seed back runs nothing");
    run(&mut f);
    let seeds = f.keeper.seeds();
    assert!(seeds.iter().skip(sent).all(|seed| seed.map(|seed| seed.to_string()) == Some(owl.settings[0].value.clone())), "{seeds:?}");
    assert_eq!(active(&f).settings[0].drawn, Some(vec![]), "the card chose this one");
    let now = details(&mut f, 0);
    assert_eq!((now.settings[0].seed, now.cost.says.as_str()), (Some(Chosen::Card), "0.02 USD, estimated"));

    // Each of two variations has its own charge.
    let mut f = fixture_on(&Keeper::default(), "a fox");
    f.session.dispatch("node.variations_set", &json!({"canvas": C, "id": PAINTER, "count": 2})).unwrap();
    run(&mut f);
    assert_eq!(details(&mut f, 0).cost.says, "0.01 USD, estimated");

    // A charge nobody has settled is said to be open: the owl's reply was lost.
    let mut f = fixture();
    f.keeper.set("an owl", Mode::LoseReply);
    run(&mut f);
    let partial = details(&mut f, 0);
    assert!(partial.cost.open && partial.cost.says.contains("not settled yet"), "{:?}", partial.cost);
    assert!(partial.says.iter().any(|said| said.starts_with("1 of its 2 items")), "{:?}", partial.says);
}

#[test]
fn a_job_the_provider_reported_failed_runs_under_a_fresh_key() {
    let mut f = fixture();
    f.keeper.set("an owl", Mode::Fail);
    run(&mut f);
    let (why, keys) = missing_owl(&f);
    assert_eq!((why, keys.len()), (Missing::Failed, 0), "nothing to recover: the provider says it failed");
    let failed = f.keeper.sent().last().cloned().unwrap();

    f.keeper.set("an owl", Mode::Answer);
    run(&mut f);
    assert!(active(&f).incomplete.is_none(), "a fresh job completes the result");
    let again = f.keeper.sent().last().cloned().unwrap();
    assert_ne!(again, failed, "the old key would only answer with the failure");
    assert_eq!(f.keeper.billed(), 3);
}

#[test]
fn a_cancelled_item_runs_under_a_fresh_key() {
    let mut f = fixture();
    f.keeper.set("an owl", Mode::Hang);
    start(&mut f);
    let deadline = Instant::now() + Duration::from_secs(5);
    // The fox is answered at once; wait until its job is done, so only the owl's is cancelled.
    while f.keeper.sent().len() < 2 || !f.host.jobs().iter().any(|job| job.state == JobState::Done) {
        f.host.pump(&mut f.session);
        assert!(Instant::now() < deadline, "the fox was never answered");
        std::thread::sleep(Duration::from_millis(1));
    }
    for job in f.host.jobs().into_iter().filter(|job| !job.state.is_final()) {
        let _ = f.host.cancel(job.key);
    }
    drive(&mut f);
    let (why, keys) = missing_owl(&f);
    assert_eq!((why, keys.len()), (Missing::Cancelled, 0));
    let cancelled = f.keeper.sent().last().cloned().unwrap();

    f.keeper.set("an owl", Mode::Answer);
    run(&mut f);
    assert!(active(&f).incomplete.is_none());
    assert_ne!(f.keeper.sent().last(), Some(&cancelled));
}

#[test]
fn a_provider_that_ignores_keys_runs_a_lost_item_under_a_fresh_key() {
    // Sending the job again under its key would bill it again while the usage log kept one charge.
    let mut f = fixture();
    f.keeper.ignores_keys.store(true, std::sync::atomic::Ordering::SeqCst);
    f.keeper.set("an owl", Mode::LoseReply);
    run(&mut f);
    let (why, keys) = missing_owl(&f);
    assert_eq!((why, keys.len()), (Missing::Failed, 0));
    let lost = f.keeper.sent().last().cloned().unwrap();

    f.keeper.set("an owl", Mode::Answer);
    run(&mut f);
    assert!(active(&f).incomplete.is_none());
    assert_ne!(f.keeper.sent().last(), Some(&lost));
    assert_eq!(f.keeper.billed(), 3);
    assert_eq!(f.budget.log.lock().unwrap().entries().count(), 3, "each job the provider billed has its charge");
    let cost = details(&mut f, 0).cost.says;
    assert!(cost.starts_with("0.03 USD") && cost.ends_with("for all 3 model calls made for it"), "the lost one was paid for too: {cost}");
}

#[test]
fn a_job_a_provider_that_ignores_keys_accepted_is_followed_not_sent_again() {
    // Asking for a job by its handle sends nothing, so ignoring keys doesn't matter.
    let mut f = fixture();
    f.keeper.ignores_keys.store(true, std::sync::atomic::Ordering::SeqCst);
    f.keeper.set("an owl", Mode::SpoilFirstPoll);
    run(&mut f);
    let (why, keys) = missing_owl(&f);
    assert_eq!((why, keys.len()), (Missing::Failed, 0), "no key is kept with the result: it must never be sent again under it");

    run(&mut f);
    assert!(active(&f).incomplete.is_none(), "the owl's job completes the result");
    assert_eq!((f.keeper.billed(), f.keeper.sent().len()), (2, 2), "nothing new is sent or billed");
    assert_eq!(f.budget.log.lock().unwrap().entries().map(|e| e.status).collect::<Vec<_>>(), [Charge::Actual; 2]);
}

/// Why the painter's step failed.
fn failure(notices: &[RunNotice]) -> String {
    notices
        .iter()
        .find_map(|n| match n {
            RunNotice::Failed { node: PAINTER, reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{notices:?}"))
}

fn made(f: &Fixture) -> usize {
    f.session.document().canvases().get(&C).unwrap().nodes().get(&PAINTER).unwrap().history.len()
}

fn statuses(f: &Fixture) -> Vec<Charge> {
    f.budget.log.lock().unwrap().entries().map(|e| e.status).collect()
}

#[test]
fn a_card_whose_accepted_job_couldnt_be_followed_fetches_it_when_run_again() {
    for ignores_keys in [true, false] {
        let keeper = Keeper::default();
        keeper.ignores_keys.store(ignores_keys, std::sync::atomic::Ordering::SeqCst);
        let mut f = fixture_on(&keeper, "a fox");
        keeper.set("a fox", Mode::LockedOut);
        let reason = failure(&run(&mut f));
        assert!(reason.contains("Run this card again") && reason.contains("without paying twice"), "{reason}");
        assert_eq!(statuses(&f), [Charge::Unresolved], "it may have been billed");
        // Still no luck: tried again a few times, the job isn't forgotten.
        for _ in 0..3 {
            failure(&run(&mut f));
        }
        keeper.set("a fox", Mode::Answer);
        run(&mut f);
        assert_eq!(made(&f), 1, "the clip already made is fetched");
        assert_eq!((keeper.sent().len(), keeper.billed()), (1, 1), "ignores keys: {ignores_keys}");
        assert_eq!(statuses(&f), [Charge::Actual], "one charge, settled");
        // Fetched once: another run is another job.
        run(&mut f);
        assert_eq!((made(&f), keeper.billed()), (2, 2));
    }
}

#[test]
fn a_paid_job_is_followed_through_an_outage() {
    for mode in [Mode::Outage, Mode::Overloaded] {
        let keeper = Keeper::default();
        keeper.ignores_keys.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut f = fixture_on(&keeper, "a fox");
        keeper.set("a fox", mode);
        let notices = run(&mut f);
        assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. })), "{mode:?}: {notices:?}");
        assert_eq!((made(&f), keeper.billed(), statuses(&f)), (1, 1, vec![Charge::Actual]));
    }
}

#[test]
fn an_overloaded_provider_is_never_taken_for_one_without_the_result() {
    use nodecraft_engine::run_journal::{MAX_ANSWERS, MemoryJournal};
    let (keeper, journal) = (Keeper::default(), MemoryJournal::default());
    let mut f = fixture_on(&keeper, "a fox");
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    keeper.set("a fox", Mode::Swamped);
    for n in 0..=MAX_ANSWERS {
        // It is waited out; the provider can't take the cancel either, so the run then gives up
        // without an answer.
        start(&mut f);
        pump_until(&mut f, "the job was never followed", |f| f.host.jobs().iter().any(|job| job.status() == "Couldn't check on it, retrying"));
        f.host.cancel_all();
        drive(&mut f);
        let kept = journal.saved().unwrap().submitted;
        assert_eq!(kept.iter().map(|job| job.answered).collect::<Vec<_>>(), [0], "run {n}: its handle is kept, and nothing counted");
    }
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert_eq!((made(&f), keeper.sent().len(), keeper.billed()), (1, 1, 1), "the job already paid for is fetched");
    assert_eq!(statuses(&f), [Charge::Actual]);
}

#[test]
fn a_card_whose_reply_was_lost_asks_again_under_its_old_key() {
    let keeper = Keeper::default();
    let mut f = fixture_on(&keeper, "a fox");
    keeper.set("a fox", Mode::LoseReply);
    let reason = failure(&run(&mut f));
    assert!(reason.contains("may have been charged"), "{reason}");
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert_eq!(made(&f), 1);
    let sent = keeper.sent();
    assert!(matches!(sent.as_slice(), [first, again] if first == again), "{sent:?}");
    assert_eq!((keeper.billed(), statuses(&f)), (1, vec![Charge::Actual]));

    // A provider that ignores keys would run it twice: that one gets a job of its own.
    let keeper = Keeper::default();
    keeper.ignores_keys.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut f = fixture_on(&keeper, "a fox");
    keeper.set("a fox", Mode::LoseReply);
    assert!(!failure(&run(&mut f)).contains("without paying twice"));
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert_eq!((keeper.billed(), statuses(&f)), (2, vec![Charge::Unresolved, Charge::Actual]));
}

#[test]
fn a_card_that_asks_for_something_else_gets_that_and_the_old_job_waits() {
    let keeper = Keeper::default();
    let mut f = fixture_on(&keeper, "a fox");
    keeper.set("a fox", Mode::LockedOut);
    run(&mut f);
    let prompt = |f: &mut Fixture, text: &str| {
        f.session.dispatch("node.param_set", &json!({"canvas": C, "id": PAINTER, "name": "prompt", "value": {"type": "text", "value": text}})).unwrap()
    };
    prompt(&mut f, "an owl");
    run(&mut f);
    assert_eq!((made(&f), keeper.billed()), (1, 2), "an owl is another job");
    keeper.set("a fox", Mode::Answer);
    prompt(&mut f, "a fox");
    run(&mut f);
    assert_eq!((made(&f), keeper.billed(), keeper.sent().len()), (2, 2, 2), "the fox is the one already made");
}

#[test]
fn a_run_cancelled_before_it_asks_leaves_the_job_to_the_next_one() {
    let keeper = Keeper::default();
    let mut f = fixture_on(&keeper, "a fox");
    keeper.set("a fox", Mode::LockedOut);
    run(&mut f);
    // Cancelled before any of the run's tasks started, so the provider is never asked.
    let polls = keeper.polls();
    f.runtime.pause();
    start(&mut f);
    f.host.pump(&mut f.session);
    f.host.cancel_all();
    f.runtime.resume();
    drive(&mut f);
    assert_eq!((made(&f), keeper.polls()), (0, polls));
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert_eq!((made(&f), keeper.sent().len(), keeper.billed()), (1, 1, 1), "the job already paid for is fetched");
    assert_eq!(statuses(&f), [Charge::Actual]);
}

#[test]
fn a_cancel_that_reaches_the_provider_ends_the_job_it_followed() {
    let keeper = Keeper::default();
    let mut f = fixture_on(&keeper, "a fox");
    keeper.set("a fox", Mode::LockedOut);
    run(&mut f);
    keeper.set("a fox", Mode::Hang);
    let polls = keeper.polls();
    start(&mut f);
    pump_until(&mut f, "the job was never followed", |_| keeper.polls() > polls);
    f.host.cancel_all();
    drive(&mut f);
    assert_eq!((keeper.sent().len(), statuses(&f)), (1, vec![Charge::Unresolved]), "stopped, perhaps billed");
    // The provider stopped it: there is nothing left to fetch, so the next run is a new job.
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert_eq!((made(&f), keeper.sent().len(), keeper.billed()), (1, 2, 2));
}

#[test]
fn a_job_followed_again_stays_possibly_charged_whatever_its_check_answers() {
    let keeper = Keeper::default();
    let mut f = fixture_on(&keeper, "a fox");
    keeper.set("a fox", Mode::LockedOut);
    for n in 1..=3 {
        run(&mut f);
        assert!(f.host.possibly_charged().contains(&(C, PAINTER)), "run {n}: a refused key says nothing about the job it has");
    }
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert!(f.host.possibly_charged().is_empty());
}

#[test]
fn a_request_turned_away_doesnt_forget_the_job_an_earlier_one_may_have_bought() {
    // On its own: the lost reply's job is asked for again and again, and fetched in the end.
    let keeper = Keeper::default();
    let mut f = fixture_on(&keeper, "a fox");
    keeper.set("a fox", Mode::LoseThenRefuse);
    run(&mut f);
    for n in 1..=6 {
        let reason = failure(&run(&mut f));
        assert!(reason.contains("rate limited") && reason.contains("without paying twice"), "{n}: {reason}");
        assert!(f.host.possibly_charged().contains(&(C, PAINTER)), "{n}");
    }
    assert_eq!(statuses(&f), [Charge::Unresolved], "the refusals release nothing");
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert_eq!((made(&f), keeper.billed(), statuses(&f)), (1, 1, vec![Charge::Actual]));

    // Turned away by the retry within the same run.
    let keeper = Keeper::default();
    let project = fixture_on(&keeper, "a fox").session.document().clone();
    let mut f = fixture_with(&keeper, project, UsageLog::default(), catalog(PER_CALL), 3);
    keeper.set("a fox", Mode::LoseThenRefuse);
    let reason = failure(&run(&mut f));
    assert!(reason.contains("without paying twice"), "{reason}");
    assert_eq!((keeper.sent().len(), statuses(&f)), (3, vec![Charge::Unresolved]));
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert_eq!((made(&f), keeper.billed(), statuses(&f)), (1, 1, vec![Charge::Actual]));
}

#[test]
fn a_batch_item_turned_away_keeps_its_key_in_the_partial_result() {
    let mut f = fixture();
    f.keeper.set("an owl", Mode::LoseThenRefuse);
    run(&mut f);
    let (_, kept) = missing_owl(&f);
    assert_eq!(kept.len(), 1);
    // Later launches, which have only the partial result to go by, as on another computer.
    for _ in 0..2 {
        let keeper = f.keeper.clone();
        f = fixture_with(&keeper, f.session.document().clone(), UsageLog::default(), catalog(PER_CALL), 1);
        run(&mut f);
        assert_eq!(missing_owl(&f), (Missing::Failed, kept.clone()), "the refusal says nothing about the owl's job");
    }
    // A run cancelled before it asks says nothing either.
    f.runtime.pause();
    start(&mut f);
    f.host.pump(&mut f.session);
    f.host.cancel_all();
    f.runtime.resume();
    drive(&mut f);
    assert_eq!(missing_owl(&f).1, kept);

    f.keeper.set("an owl", Mode::Answer);
    run(&mut f);
    assert!(active(&f).incomplete.is_none());
    assert_eq!((f.keeper.sent().last(), f.keeper.billed()), (kept.first(), 2), "the owl's job is the one already paid for");
}

/// What the card says of an item that was turned away is what its next run does, in this session and a later one.
#[test]
fn a_batch_item_turned_away_says_that_it_is_asked_for_again_under_its_key() {
    for pricing in [PER_CALL, r#"type = "by_usage", currency = "USD""#] {
        let mut f = fixture_of(catalog(pricing));
        f.keeper.set("an owl", Mode::LoseThenRefuse);
        run(&mut f);
        let kept = missing_owl(&f).1;
        assert_eq!(kept.len(), 1, "{pricing}");
        // Another computer's launch has only the partial result.
        let keeper = f.keeper.clone();
        let mut f = fixture_with(&keeper, f.session.document().clone(), UsageLog::default(), catalog(pricing), 1);
        for _ in 0..2 {
            let reason = failure(&run(&mut f));
            assert_eq!((keeper.sent().last(), missing_owl(&f).1), (kept.first(), kept.clone()), "{pricing}");
            assert!(reason.contains("Running this card again, unchanged, looks for it first") && reason.contains("may cost a second time"), "{reason}");
            assert!(!reason.contains("can't be asked"), "{reason}");
        }
        keeper.set("an owl", Mode::Answer);
        run(&mut f);
        assert!(active(&f).incomplete.is_none());
        assert_eq!((keeper.sent().last(), keeper.billed()), (kept.first(), 2), "{pricing}: found, not bought");
    }
}

/// Pumps until `done`.
fn pump_until(f: &mut Fixture, what: &str, done: impl Fn(&Fixture) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(f) {
        f.host.pump(&mut f.session);
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Records that the only unresolved charge was never billed, or was billed as estimated.
fn decide(f: &mut Fixture, outcome: &str) -> Result<serde_json::Value, nodecraft_types::Error> {
    let page = f.session.dispatch("usage.unresolved", &json!({})).unwrap();
    assert_eq!(page["total"], 1, "{page}");
    let charge = &page["charges"][0];
    let mut decision = json!({"provider": charge["provider"], "key": charge["key"], "token": charge["token"], "outcome": outcome});
    if outcome == "settled" {
        decision["currency"] = json!("USD");
        decision["micros"] = json!(10_000);
    }
    f.session.dispatch("usage.resolve_unresolved", &decision)
}

#[test]
fn a_charge_whose_result_cant_be_fetched_is_decided_and_its_card_runs_afresh() {
    use nodecraft_engine::run_journal::MemoryJournal;
    for (mode, outcome) in [(Mode::Gone, "released"), (Mode::Gone, "settled"), (Mode::LockedOut, "released")] {
        let (keeper, journal) = (Keeper::default(), MemoryJournal::default());
        let mut f = fixture_on(&keeper, "a fox");
        f.host.open_journal(Box::new(journal.clone())).unwrap();
        keeper.set("a fox", mode);
        failure(&run(&mut f));
        let again = failure(&run(&mut f));
        assert!(again.contains("Charges that may have been billed"), "the second failure says how to get out: {again}");
        assert_eq!(keeper.sent().len(), 1);
        // A run that follows it may still settle it, so a decision waits for that.
        start(&mut f);
        f.host.pump(&mut f.session);
        assert_eq!(decide(&mut f, outcome).unwrap_err().kind, nodecraft_types::ErrorKind::Busy);
        drive(&mut f);

        decide(&mut f, outcome).unwrap();
        assert!(journal.saved().unwrap().submitted.is_empty(), "the next launch doesn't follow it either");
        keeper.set("a fox", Mode::Answer);
        run(&mut f);
        assert_eq!((made(&f), keeper.sent().len(), keeper.billed()), (1, 2, 2), "{mode:?} {outcome}: a new job");
        let expected = if outcome == "settled" { vec![Charge::Actual; 2] } else { vec![Charge::Actual] };
        assert_eq!(statuses(&f), expected);
        assert!(journal.saved().unwrap().submitted.is_empty());
    }
}

#[test]
fn a_batch_item_whose_charge_was_decided_runs_afresh() {
    use nodecraft_engine::run_journal::MemoryJournal;
    // Decided after its first failure, when the partial result has the item's key, or its second.
    for (mode, failures, outcome) in
        [(Mode::Gone, 1, "settled"), (Mode::Gone, 1, "released"), (Mode::Gone, 2, "settled"), (Mode::LoseReply, 1, "settled"), (Mode::LoseReply, 1, "released")]
    {
        let case = format!("{mode:?}, {outcome} after {failures}");
        let journal = MemoryJournal::default();
        let mut f = fixture();
        f.host.open_journal(Box::new(journal.clone())).unwrap();
        f.keeper.set("an owl", mode);
        run(&mut f);
        let (_, keys) = missing_owl(&f);
        let [key] = keys.as_slice() else { panic!("{case}: the owl's key is kept: {keys:?}") };
        for _ in 1..failures {
            run(&mut f);
        }
        let sent = f.keeper.sent().len();

        decide(&mut f, outcome).unwrap();
        assert!(journal.saved().unwrap().submitted.is_empty(), "{case}");
        f.keeper.set("an owl", Mode::Answer);
        run(&mut f);
        assert!(active(&f).incomplete.is_none(), "{case}: a new job completes the result");
        assert_eq!((f.keeper.sent().len(), f.keeper.billed()), (sent + 1, 3), "{case}: only the owl is bought again");
        assert_ne!(f.keeper.sent().last(), Some(key), "{case}: the decided job isn't asked for");
        let expected = if outcome == "settled" { 3 } else { 2 };
        assert_eq!(statuses(&f), vec![Charge::Actual; expected], "{case}: the new job has a charge of its own");
    }
}

#[test]
fn a_result_that_never_comes_is_asked_for_a_few_times_then_bought_again() {
    use nodecraft_engine::run_journal::MAX_ANSWERS;
    let keeper = Keeper::default();
    let mut f = fixture_on(&keeper, "a fox");
    keeper.set("a fox", Mode::Gone);
    for n in 1..MAX_ANSWERS {
        let reason = failure(&run(&mut f));
        assert!(reason.contains("Run this card again, unchanged"), "{n}: {reason}");
    }
    let last = failure(&run(&mut f));
    assert!(last.contains("stopped asking") && last.contains("buys a new one"), "{last}");
    assert_eq!((keeper.sent().len(), statuses(&f)), (1, vec![Charge::Unresolved]), "its charge stays for a person to decide");
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert_eq!((made(&f), keeper.sent().len()), (1, 2));
    assert_eq!(statuses(&f), [Charge::Unresolved, Charge::Actual]);
}

#[test]
fn a_result_too_large_to_fetch_is_asked_for_once_more_then_bought_again() {
    let keeper = Keeper::default();
    let mut f = fixture_on(&keeper, "a fox");
    keeper.set("a fox", Mode::Oversized);
    let first = failure(&run(&mut f));
    assert!(first.contains("left in your account") && first.contains("once more without paying twice"), "{first}");
    assert!(!first.contains("may still finish"), "it has finished: {first}");
    let last = failure(&run(&mut f));
    assert!(last.contains("stopped asking") && last.contains("buys a new one"), "{last}");
    assert_eq!((keeper.sent().len(), statuses(&f)), (1, vec![Charge::Unresolved]), "its charge stays for a person to decide");
    keeper.set("a fox", Mode::Answer);
    run(&mut f);
    assert_eq!((made(&f), keeper.sent().len()), (1, 2));
}

/// A launch after a quit or a crash, on what `journal` saved, following what it can.
fn relaunched(keeper: &Keeper, journal: &nodecraft_engine::run_journal::MemoryJournal, pricing: &str) -> Fixture {
    let mut f = fixture_priced(keeper, "a fox", pricing);
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    let binding = f.binding.clone();
    f.host.resume(&f.session, &binding);
    f
}

/// What a session that quit with the fox's job unfinished left: the provider that holds the job,
/// and the saved journal.
fn left_behind(pricing: &str) -> (Keeper, nodecraft_engine::run_journal::MemoryJournal) {
    let keeper = Keeper::default();
    let journal = nodecraft_engine::run_journal::MemoryJournal::default();
    let mut f = fixture_priced(&keeper, "a fox", pricing);
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    keeper.set("a fox", Mode::Hang);
    start(&mut f);
    pump_until(&mut f, "the job's handle was never saved", |_| journal.saved().is_some_and(|saved| saved.submitted.len() == 1));
    f.host.shut_down();
    (keeper.after_a_quit(), journal)
}

#[test]
fn launches_count_towards_giving_up_on_a_result_that_never_comes() {
    use nodecraft_engine::run_journal::MAX_ANSWERS;
    let (keeper, journal) = left_behind(PER_CALL);
    keeper.set("a fox", Mode::Gone);
    for n in 1..=MAX_ANSWERS {
        let mut f = relaunched(&keeper, &journal, PER_CALL);
        let reason = failure(&drive(&mut f));
        let kept = journal.saved().unwrap().submitted;
        if n < MAX_ANSWERS {
            assert!(reason.contains("run its card again"), "{reason}");
            assert_eq!(kept.iter().map(|job| job.answered).collect::<Vec<_>>(), [n]);
        } else {
            assert!(reason.contains("stopped asking") && kept.is_empty(), "{reason} {kept:?}");
        }
        assert_eq!(statuses(&f), [Charge::Unresolved]);
    }
    assert_eq!(keeper.sent().len(), 1);
}

#[test]
fn a_job_from_the_last_session_is_followed_through_an_outage() {
    let (keeper, journal) = left_behind(PER_CALL);
    // Offline for far longer than the polls a job is given up on after.
    keeper.set("a fox", Mode::Outage);
    let mut f = relaunched(&keeper, &journal, PER_CALL);
    let notices = drive(&mut f);
    assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. })), "{notices:?}");
    assert!(keeper.polls() > 40);
    assert_eq!((made(&f), keeper.sent().len(), statuses(&f)), (1, 1, vec![Charge::Actual]), "recorded in this session");
    assert!(journal.saved().unwrap().submitted.is_empty());
}

/// A stop its provider never got settles nothing, after a restart either: the job may still be
/// finished and billed, so it is kept, and its card follows it instead of buying another.
#[test]
fn a_restored_job_whose_stop_never_reached_its_provider_is_kept() {
    for mode in [Mode::Unreachable, Mode::Swamped] {
        // Stopped in the later session, or before the restart.
        for before in [false, true] {
            let what = format!("{mode:?}, stopped before the restart: {before}");
            let (keeper, journal) = left_behind(PER_CALL);
            if before {
                let mut saved = journal.saved().unwrap();
                saved.submitted.iter_mut().for_each(|entry| entry.stopped = true);
                nodecraft_engine::run_journal::JournalStore::save(&journal, &saved).unwrap();
            }
            keeper.set("a fox", mode);
            let mut f = relaunched(&keeper, &journal, PER_CALL);
            if !before {
                pump_until(&mut f, "it was never followed", |_| keeper.polls() > 0);
                f.host.cancel_all();
            }
            // The next launch asks for the stop again, as unheard.
            for launch in 1..=2 {
                if launch == 2 {
                    f = relaunched(&keeper, &journal, PER_CALL);
                }
                let notices = drive(&mut f);
                assert!(notices.contains(&RunNotice::Cancelled { canvas: C, node: PAINTER }), "{what}: {notices:?}");
                assert!(f.host.possibly_charged().contains(&(C, PAINTER)), "{what}");
                let kept = journal.saved().unwrap().submitted;
                assert!(matches!(kept.as_slice(), [kept] if kept.stopped && !kept.handle.remote_id.is_empty()), "{what}, launch {launch}: {kept:?}");
                assert_eq!(statuses(&f), [Charge::Unresolved], "{what}");
            }
            keeper.set("a fox", Mode::Answer);
            run(&mut f);
            assert_eq!((made(&f), keeper.sent().len(), keeper.billed()), (1, 1, 1), "{what}: followed, not bought again");
            assert_eq!(statuses(&f), [Charge::Actual], "{what}");
            assert!(journal.saved().unwrap().submitted.is_empty(), "{what}");
        }
    }
    // One the provider confirmed is over.
    let (keeper, journal) = left_behind(PER_CALL);
    let mut f = relaunched(&keeper, &journal, PER_CALL);
    f.host.cancel_all();
    drive(&mut f);
    assert!(journal.saved().unwrap().submitted.is_empty());
}

/// Run again, and stopped before the provider was asked about the job it already has: the next
/// launch asks it to stop that job, rather than follow it as if nothing had been said.
#[test]
fn a_kept_job_stopped_before_it_was_asked_for_again_is_stopped_after_a_restart() {
    let (keeper, journal) = (Keeper::default(), nodecraft_engine::run_journal::MemoryJournal::default());
    let mut f = fixture_on(&keeper, "a fox");
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    keeper.set("a fox", Mode::LockedOut);
    run(&mut f);
    let polls = keeper.polls();
    f.runtime.pause();
    start(&mut f);
    f.host.pump(&mut f.session);
    f.host.cancel_all();
    f.runtime.resume();
    drive(&mut f);
    assert_eq!(keeper.polls(), polls, "never asked about");
    let kept = journal.saved().unwrap().submitted;
    assert!(matches!(kept.as_slice(), [kept] if kept.stopped && !kept.handle.remote_id.is_empty()), "{kept:?}");
    f.host.shut_down();

    keeper.set("a fox", Mode::Hang);
    let mut f = relaunched(&keeper, &journal, PER_CALL);
    let notices = drive(&mut f);
    assert!(notices.contains(&RunNotice::Cancelled { canvas: C, node: PAINTER }), "{notices:?}");
    assert!(journal.saved().unwrap().submitted.is_empty(), "the provider stopped it");
}

#[test]
fn a_restored_job_without_a_known_price_is_fetched_by_running_its_card() {
    let unpriced = r#"type = "by_usage", currency = "USD""#;
    let (keeper, journal) = left_behind(unpriced);
    keeper.set("a fox", Mode::Gone);
    let mut f = relaunched(&keeper, &journal, unpriced);
    let reason = failure(&drive(&mut f));
    assert!(reason.contains("run its card again"), "{reason}");
    keeper.set("a fox", Mode::Answer);
    let notices = run(&mut f);
    assert_eq!((made(&f), keeper.sent().len()), (1, 1), "followed, not sent again: {notices:?}");
}

#[test]
fn a_card_isnt_run_while_its_job_from_the_last_session_is_followed() {
    let (keeper, journal) = left_behind(PER_CALL);
    let mut f = relaunched(&keeper, &journal, PER_CALL);
    start(&mut f);
    let notices = f.host.pump(&mut f.session);
    assert!(failure(&notices).contains("still being followed"), "{notices:?}");
    keeper.set("a fox", Mode::Answer);
    drive(&mut f);
    assert_eq!((made(&f), keeper.sent().len(), statuses(&f)), (1, 1, vec![Charge::Actual]), "its result arrived on its own");
    // Another one can be bought once it has.
    run(&mut f);
    assert_eq!((made(&f), keeper.sent().len()), (2, 2));
}

#[test]
fn an_accepted_job_left_unfinished_is_followed_at_the_next_launch() {
    use nodecraft_engine::run_journal::MemoryJournal;
    let (keeper, journal) = (Keeper::default(), MemoryJournal::default());
    let mut f = fixture_on(&keeper, "a fox");
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    keeper.set("a fox", Mode::LockedOut);
    run(&mut f);
    assert_eq!(journal.saved().unwrap().submitted.len(), 1, "saved with its handle, though its run is over");
    f.host.shut_down();
    drop(f);

    // Locked out at the next launch as well: it is kept again.
    let relaunch = || {
        let mut f = fixture_on(&keeper, "a fox");
        f.host.open_journal(Box::new(journal.clone())).unwrap();
        let binding = f.binding.clone();
        f.host.resume(&f.session, &binding);
        drive(&mut f);
        f
    };
    let f = relaunch();
    assert_eq!((made(&f), journal.saved().unwrap().submitted.len()), (0, 1));
    drop(f);
    keeper.set("a fox", Mode::Answer);
    let f = relaunch();
    assert_eq!((made(&f), keeper.sent().len(), statuses(&f)), (1, 1, vec![Charge::Actual]));
    assert!(journal.saved().unwrap().submitted.is_empty());
}

#[test]
fn an_output_that_fails_here_every_time_is_bought_again_on_the_third_run() {
    let mut f = fixture();
    f.keeper.set("an owl", Mode::SpoilAlways);
    run(&mut f);
    let (_, keys) = missing_owl(&f);
    let [key] = keys.as_slice() else { panic!("the owl's key is kept: {keys:?}") };

    // Followed again, and it fails the same way: the key isn't kept again.
    run(&mut f);
    let (why, keys) = missing_owl(&f);
    assert_eq!((why, keys.len()), (Missing::Failed, 0), "a failure that repeats isn't followed forever");
    assert_eq!(f.keeper.billed(), 2);

    f.keeper.set("an owl", Mode::Answer);
    run(&mut f);
    assert!(active(&f).incomplete.is_none());
    assert_ne!(f.keeper.sent().last(), Some(key), "a fresh job");
    assert_eq!(f.keeper.billed(), 3);
}

const STEP: NodeId = NodeId::from_bytes([3; 16]);

/// Like [`fixture`], with a free Replace text step between the batch and the painter, so the
/// painter's jobs are planned from what the step makes in the same run.
fn fixture_with_step() -> Fixture {
    fixture_with_step_on(catalog(PER_CALL))
}

fn fixture_with_step_on(catalog: Catalog) -> Fixture {
    let mut f = fixture_of(catalog);
    let mut step = f.session.kinds().get("text.replace").unwrap().instantiate_instance(STEP, Default::default(), &Default::default()).unwrap();
    step.params.insert("find".into(), Value::Text("zebra".into()));
    f.session.dispatch("node.add", &json!({"canvas": C, "node": step})).unwrap();
    f.session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([10; 16])})).unwrap();
    for (id, from, to) in [(11, (BATCH, "item"), (STEP, "text")), (12, (STEP, "out"), (PAINTER, "prompt"))] {
        let edge = json!({"id": EdgeId::from_bytes([id; 16]), "from": {"node": from.0, "port": from.1}, "to": {"node": to.0, "port": to.1}, "order": 0});
        f.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }
    f
}

/// Runs the step and the painter with the owl's reply lost, so the painter keeps a partial result.
fn partial_behind_the_step(f: &mut Fixture) -> String {
    f.keeper.set("an owl", Mode::LoseReply);
    start_nodes(f, &[STEP, PAINTER]);
    drive(f);
    let (_, keys) = missing_owl(f);
    let [key] = keys.as_slice() else { panic!("the owl's key is kept: {keys:?}") };
    key.clone()
}

#[test]
fn a_rerun_upstream_that_comes_out_the_same_sends_only_the_missing_item() {
    // #518: with the step in the run, the painter's jobs are planned from what the step makes.
    let mut f = fixture_with_step();
    let key = partial_behind_the_step(&mut f);
    let fox = f.keeper.sent().first().cloned().unwrap();
    f.keeper.set("an owl", Mode::Answer);
    // With caching on, the step already holding this result wouldn't run at all (#91).
    f.session.dispatch("node.cache_set", &json!({"canvas": C, "id": STEP, "enabled": false})).unwrap();
    let q = start_nodes(&mut f, &[STEP, PAINTER]);
    assert_eq!(q["resumable"], json!([PAINTER]), "priced for every item, it may run fewer: {q}");
    drive(&mut f);
    assert!(active(&f).incomplete.is_none(), "the owl completes the result");
    assert_eq!(f.keeper.sent().len(), 3, "the fox isn't sent again: {:?}", f.keeper.sent());
    assert_eq!(f.keeper.sent().last(), Some(&key), "the owl goes under its kept key");
    assert_eq!(f.keeper.billed(), 2, "nothing new is billed");
    assert_eq!((charges_under(&f, &fox), charges_under(&f, &key)), (1, 1), "one charge each in the usage log");
}

#[test]
fn a_rerun_upstream_that_comes_out_different_runs_every_item() {
    let mut f = fixture_with_step();
    partial_behind_the_step(&mut f);
    f.session.dispatch("node.param_set", &json!({"canvas": C, "id": STEP, "name": "find", "value": {"type": "text", "value": "fox"}})).unwrap();
    f.session.dispatch("node.param_set", &json!({"canvas": C, "id": STEP, "name": "replacement", "value": {"type": "text", "value": "hen"}})).unwrap();
    f.keeper.set("an owl", Mode::Answer);
    start_nodes(&mut f, &[STEP, PAINTER]);
    drive(&mut f);
    assert!(active(&f).incomplete.is_none());
    assert_eq!(f.keeper.sent().len(), 2 + 2, "every item of the changed input is sent: {:?}", f.keeper.sent());
}

/// A missing item: its index, why, and the keys kept with their seeds.
type Lost = (u32, Missing, Vec<(String, nodecraft_types::ParamValues)>);
/// A way to stop a run or its card.
type Stop = fn(&mut Fixture);

/// The items of the active partial result that are missing: which, why, and the keys and seeds kept.
fn missing(f: &Fixture) -> Vec<Lost> {
    let items = active(f).incomplete.map(|incomplete| incomplete.missing).unwrap_or_default();
    items.into_iter().map(|item| (item.item, item.why, item.keys.into_iter().map(|sent| (sent.key, sent.seeds)).collect())).collect()
}

/// The fox's, the owl's and the hen's jobs, the last two billed with their replies lost, as a later
/// launch finds them: it has only the partial result to go by. The owl is sent again and followed;
/// the hen waits its turn, or `mute`, was sent again and got no answer. Returns what is missing too.
fn owl_followed_and_hen_not(mute: bool) -> (Fixture, Vec<Lost>) {
    let mut f = fixture_of(seeded_catalog());
    let text = json!({"type": "text", "value": "a fox\nan owl\na hen"});
    f.session.dispatch("node.param_set", &json!({"canvas": C, "id": BATCH, "name": "text", "value": text})).unwrap();
    f.keeper.set("an owl", Mode::LoseReply);
    f.keeper.set("a hen", Mode::LoseReply);
    run(&mut f);
    let before = missing(&f);
    assert!(matches!(before.as_slice(), [(1, _, owl), (2, _, hen)] if owl.len() == 1 && hen.len() == 1 && !hen[0].1.is_empty()), "{before:?}");

    f.keeper.one_at_a_time.store(!mute, std::sync::atomic::Ordering::SeqCst);
    f.keeper.set("an owl", Mode::Swamped);
    f.keeper.set("a hen", if mute { Mode::Mute } else { Mode::Answer });
    let mut f = relaunch_seeded(&f);
    start(&mut f);
    pump_until(&mut f, "the owl was never followed", |f| f.host.jobs().iter().any(|job| job.status() == "Couldn't check on it, retrying"));
    let sent = if mute { 5 } else { 4 };
    pump_until(&mut f, "the hen was never sent", |f| f.keeper.sent().len() >= sent);
    assert_eq!(f.keeper.sent().len(), sent, "the hen waits unless it is mute");
    (f, before)
}

/// A later launch, with only the project of `f`, as on another computer.
fn relaunch_seeded(f: &Fixture) -> Fixture {
    fixture_with(&f.keeper, f.session.document().clone(), UsageLog::default(), seeded_catalog(), 1)
}

/// After `stop`, the owl finishes all the same (its provider refuses to stop it) while the hen
/// doesn't: the new partial result still has the hen's key and seed, and a later launch gets the
/// hen already paid for.
fn hen_survives(what: &str, mut f: Fixture, before: &[Lost], stop: impl Fn(&mut Fixture)) {
    let sent = f.keeper.sent().len();
    let whole = what != "the job";
    if whole {
        // It answers again, or the owl would be given up on soon after the stop.
        f.keeper.set("an owl", Mode::Stubborn);
    }
    stop(&mut f);
    pump_until(&mut f, "the stop was never answered", |f| f.host.jobs().iter().all(|job| job.state.is_final() || job.cancel_refused || !whole));
    f.keeper.set("an owl", Mode::Answer);
    drive(&mut f);
    assert_eq!(f.keeper.sent().len(), sent, "{what}: nothing is sent after the stop");
    let hen = &before[1].2;
    assert_eq!(missing(&f), [(2, Missing::Failed, hen.clone())], "{what}: only the hen is missing, with its key and its seed");

    f.keeper.set("a hen", Mode::Answer);
    let mut f = relaunch_seeded(&f);
    run(&mut f);
    assert!(active(&f).incomplete.is_none(), "{what}");
    assert_eq!((f.keeper.sent().last(), f.keeper.billed()), (Some(&hen[0].0), 3), "{what}: nothing is bought twice");
    let made = active(&f).settings.into_iter().find(|job| job.item == Some(2)).unwrap();
    assert_eq!(made.params.get("seed"), hen[0].1.get("seed"), "{what}");
}

fn cancel_job(f: &mut Fixture, which: impl Fn(&nodecraft_engine::run_jobs::JobView) -> bool) {
    let jobs: Vec<_> = f.host.jobs().into_iter().filter(|job| !job.state.is_final() && which(job)).collect();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    f.host.cancel(jobs[0].key).unwrap();
}

fn stop_by_command(f: &mut Fixture) {
    f.session.dispatch("run.cancel_all", &json!({"accept_loss": true, "canvas": C, "node": PAINTER})).unwrap();
}

#[test]
fn an_item_stopped_before_it_was_sent_again_keeps_its_key_and_its_seed() {
    let stops: [(&str, Stop); 4] = [
        ("the card", |f| assert!(f.host.stop_card(C, PAINTER))),
        ("the card, by command", stop_by_command),
        ("the run", |f| f.host.cancel_all()),
        ("the job", |f| cancel_job(f, |job| job.state == JobState::Queued)),
    ];
    for (what, stop) in stops {
        let (f, before) = owl_followed_and_hen_not(false);
        hen_survives(what, f, &before, stop);
    }
}

/// The same, stopped just as it went out: no reply came, so the job already paid for is as it was.
#[test]
fn an_item_stopped_while_it_was_sent_again_keeps_its_key_and_its_seed() {
    let stops: [(&str, Stop); 3] = [
        ("the card", |f| assert!(f.host.stop_card(C, PAINTER))),
        ("the run", |f| f.host.cancel_all()),
        ("the job", |f| cancel_job(f, |job| job.status() != "Couldn't check on it, retrying")),
    ];
    for (what, stop) in stops {
        let (f, before) = owl_followed_and_hen_not(true);
        hen_survives(what, f, &before, stop);
    }
}

#[path = "batch_keys517/after_a_restart.rs"]
mod after_a_restart;
#[path = "batch_keys517/another_key.rs"]
mod another_key;
#[path = "batch_keys517/another_program.rs"]
mod another_program;
#[path = "batch_keys517/every_item_failed.rs"]
mod every_item_failed;
#[path = "batch_keys517/exact_quotes.rs"]
mod exact_quotes;
#[path = "batch_keys517/free_jobs.rs"]
mod free_jobs;

#[path = "batch_keys517/stop_at.rs"]
mod stop_at;

#[path = "batch_keys517/without_a_price.rs"]
mod without_a_price;

#[path = "batch_keys517/variations_left.rs"]
mod variations_left;

#[path = "batch_keys517/what_it_cost.rs"]
mod what_it_cost;
