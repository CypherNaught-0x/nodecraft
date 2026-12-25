//! A request whose reply was lost at a provider that doesn't keep its keys may have been charged, and
//! running its card again buys it a second time. The agent doesn't do that on its own, in either mode: the
//! run waits for a person, and the step says what they agree to.
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_agent::{Agent, Config, Effects, Focus, Impact, Mode, Next, StepKind, ToolStatus, Toolbox};
use nodecraft_catalog::Catalog;
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    provider_routing::ProviderRouting,
    run_cmds::RunCatalog,
    run_host::RunHost,
};
use nodecraft_exec::{
    cost::{Budgets, Charge, UsageLog},
    driver::{Runtime, TaskFuture},
};
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_providers::llm::{ChatResponse, Message, Part, Role, StopReason, Tool};
use nodecraft_providers::{BoxFuture, Completed, ErrorKind, JobHandle, JobProgress, Output, Provider, ProviderError, ProviderJob, Submission, Usage};
use nodecraft_types::{CanvasId, Currency, EdgeId, Error, NodeId, ProjectId, Value as Typed};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const WRITER: NodeId = NodeId::from_bytes([2; 16]);
/// The text the writer works on, and the card that goes on with what it wrote.
const NOTES: NodeId = NodeId::from_bytes([4; 16]);
const EDITOR: NodeId = NodeId::from_bytes([5; 16]);

/// Takes every request and bills it; the first reply is lost. It would bill a key it knows once more.
#[derive(Default)]
struct Forgetful(Mutex<Vec<String>>);
impl Provider for Forgetful {
    fn id(&self) -> &str {
        "mock"
    }
    fn retry_ambiguous_submit(&self) -> bool {
        false
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let mut billed = self.0.lock().unwrap();
        billed.push(job.idempotency_key.clone());
        let answer = if billed.len() == 1 {
            Err(ProviderError::new(ErrorKind::Network, "the connection dropped"))
        } else {
            Ok(Submission::Finished(Completed::new(vec![Output::Text("The sea.".into())])))
        };
        Box::pin(async move { answer })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(async { Err(ProviderError::new(ErrorKind::NotFound, "no such job")) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
}

struct Threads(Instant);
impl Runtime for Threads {
    fn spawn(&self, task: TaskFuture<()>) {
        std::thread::spawn(move || futures::executor::block_on(task));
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
        u64::try_from(self.0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// The engine's commands as the agent's tools, on an open project with one paid card.
struct Desk {
    session: Session,
    host: RunHost,
    provider: Arc<Forgetful>,
    budget: JobBudget,
}

impl Toolbox for Desk {
    fn tools(&self) -> Vec<Tool> {
        ["run.quote", "run.start", "run.from_here", "node.bypass_set"]
            .map(|name| Tool { name: name.into(), description: "a command".into(), input_schema: json!({"type": "object"}), strict: false })
            .into()
    }
    fn impact(&mut self, name: &str, input: &Value) -> Result<Impact, Error> {
        self.session.impact(name, input)
    }
    fn call(&mut self, name: &str, input: &Value) -> Result<Value, Error> {
        self.session.dispatch(name, input).map(|_| Value::Null)
    }
}

impl Desk {
    fn new() -> Self {
        let catalog = Catalog::from_toml(
            r#"[[model]]
id = "fixture.writer"
provider = "mock"
provider_model = "mock-text"
label = "Fixture writer"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.01 USD" }
[[model.modes]]
id = "text-to-text"
output = "text"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
"#,
        )
        .unwrap();
        let snapshot = GenerationCatalog::new(RunCatalog::new(catalog).unwrap()).unwrap();
        let kinds = snapshot.registry().unwrap();
        let mut project = Project::new(ProjectId::from_bytes([3; 16]), "Paying again").unwrap();
        Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
        let params = [("model".into(), Typed::Text("fixture.writer".into())), ("prompt".into(), Typed::Text("Describe the sea".into()))].into();
        for (id, kind, params) in [
            (WRITER, nodecraft_nodes::generation::TEXT_KIND, &params),
            (EDITOR, nodecraft_nodes::generation::TEXT_KIND, &params),
            (NOTES, "source.text", &[("text".into(), Typed::Text("Waves at dusk".into()))].into()),
        ] {
            let node = kinds.get(kind).unwrap().instantiate_instance(id, Default::default(), params).unwrap();
            Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
        }
        let mut resources = Resources::default();
        resources.insert(snapshot.clone());
        resources.insert(snapshot.run_catalog());
        let budget = JobBudget {
            log: Arc::new(Mutex::new(UsageLog::default())),
            budgets: Arc::new(Mutex::new(Budgets::default())),
            session: "paying-again".into(),
            wall_clock_ms: Arc::new(|| 0),
        };
        let host = RunHost::new(Arc::new(Threads(Instant::now())), budget.clone());
        let mut services = Services::default();
        host.register(&mut services).unwrap();
        let provider = Arc::new(Forgetful::default());
        let mut routing = ProviderRouting::new();
        let binding = routing.bind_default(provider.clone()).unwrap();
        for card in [WRITER, EDITOR] {
            routing.select(card, "mock", binding.target()).unwrap();
        }
        let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
        session.set_provider_routing(routing).unwrap();
        host.install(&mut session);
        for (n, from, to) in [(6, NOTES, WRITER), (7, WRITER, EDITOR)] {
            let out = session.document().canvases()[&C].nodes()[&from].outputs[0].name.clone();
            let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": out}, "to": {"node": to, "port": "prompt"}, "order": 0});
            session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
        }
        Self { session, host, provider, budget }
    }

    /// `run.start` at the price of now, as the model would call it after `run.quote`.
    fn start(&mut self) -> Value {
        self.start_as("selected")
    }

    /// The same in `mode`, from the writer.
    fn start_as(&mut self, mode: &str) -> Value {
        let mut run = json!({"canvas": C, "mode": mode, "nodes": [WRITER]});
        let quote = self.session.dispatch("run.quote", &run).unwrap();
        run["accept"] = json!({"token": quote["token"], "amounts": {"USD": quote["totals"]["USD"]["micros"]}});
        run
    }

    /// Until nothing runs any more.
    fn finish(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            self.host.pump(&mut self.session);
            if !self.host.is_busy() {
                return;
            }
            assert!(Instant::now() < deadline, "the run never ended");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn billed(&self) -> usize {
        self.provider.0.lock().unwrap().len()
    }
}

fn wants(id: &str, input: Value) -> Result<ChatResponse, ProviderError> {
    calls(id, "run.start", input)
}

fn calls(id: &str, command: &str, input: Value) -> Result<ChatResponse, ProviderError> {
    let message = Message { role: Role::Assistant, parts: vec![Part::ToolUse { id: id.into(), name: command.into(), input }] };
    Ok(ChatResponse { text: message.text(), message, stop: StopReason::ToolUse, usage: Usage::default() })
}

/// What the step that waits for a yes would do.
fn asked(agent: &Agent) -> Effects {
    let waiting = agent.timeline().find_map(|step| match &step.kind {
        StepKind::Tool(tool) if tool.status == ToolStatus::Planned => tool.impact.clone(),
        _ => None,
    });
    let Some(Impact::Run(run)) = waiting else { panic!("a run waits: {waiting:?}") };
    assert_eq!(run.pays_again, 1);
    run.effects
}

#[test]
fn the_agent_doesnt_buy_a_possibly_charged_request_again_without_a_yes() {
    for mode in [Mode::Auto, Mode::Assist] {
        let mut desk = Desk::new();
        let mut agent = Agent::new(Config { model: "fixture".into(), mode, budget: BTreeMap::from([(Currency::USD, 1_000_000)]), max_tokens: None });
        let Next::Send(ticket, _) = agent.ask("Write it", &Focus::default(), &desk).unwrap() else { panic!("it asks the model") };
        let start = desk.start();
        let mut next = agent.on_reply(ticket, wants("1", start), &mut desk);
        if mode == Mode::Assist {
            assert_eq!(next, Next::Approval);
            next = agent.approve(&mut desk);
        }
        let Next::Send(ticket, _) = next else { panic!("{mode:?}: the first run starts: {next:?}") };
        desk.finish();
        assert_eq!(desk.billed(), 1, "{mode:?}");

        // Well within the budget, and the model says nothing of it.
        let start = desk.start();
        assert_eq!(agent.on_reply(ticket, wants("2", start), &mut desk), Next::Approval, "{mode:?}");
        desk.finish();
        assert_eq!(desk.billed(), 1, "{mode:?}: nothing is bought before the yes");
        let said: Vec<_> = asked(&agent).lines.into_iter().map(|line| line.text).collect();
        let warned = "Buys 1 request again that may already have been charged. It was sent in the last run and brought no result";
        assert_eq!(said, ["Runs 1 card: Generate text", warned], "{mode:?}");

        assert!(matches!(agent.approve(&mut desk), Next::Send(..)), "{mode:?}");
        desk.finish();
        assert_eq!(desk.billed(), 2, "{mode:?}");
        let charges: Vec<_> = desk.budget.log.lock().unwrap().entries().map(|entry| entry.status).collect();
        assert_eq!(charges, [Charge::Unresolved, Charge::Actual], "{mode:?}: each with a charge of its own");
    }
}

/// Past the card nothing is bought twice and a run needs no yes in auto mode; once the agent switches it back,
/// the run from it does.
#[test]
fn a_bypass_and_a_run_from_here_are_no_way_round_the_yes() {
    let mut desk = Desk::new();
    let budget = BTreeMap::from([(Currency::USD, 1_000_000)]);
    let mut agent = Agent::new(Config { model: "fixture".into(), mode: Mode::Auto, budget, max_tokens: None });
    let Next::Send(ticket, _) = agent.ask("Write it", &Focus::default(), &desk).unwrap() else { panic!("it asks the model") };
    let start = desk.start_as("from_here");
    let Next::Send(ticket, _) = agent.on_reply(ticket, wants("1", start), &mut desk) else { panic!("the first run starts") };
    desk.finish();
    assert_eq!(desk.billed(), 1, "the writer's reply is lost, and the editor waits for it");

    let bypass = |on: bool| json!({"canvas": C, "nodes": [WRITER], "bypassed": on});
    let Next::Send(ticket, _) = agent.on_reply(ticket, calls("2", "node.bypass_set", bypass(true)), &mut desk) else { panic!("an edit") };
    let start = desk.start_as("from_here");
    let Next::Send(ticket, _) = agent.on_reply(ticket, wants("3", start), &mut desk) else { panic!("the editor alone runs without a yes") };
    desk.finish();
    assert_eq!(desk.billed(), 2);

    let Next::Send(ticket, _) = agent.on_reply(ticket, calls("4", "node.bypass_set", bypass(false)), &mut desk) else { panic!("an edit") };
    let look = json!({"canvas": C, "nodes": [WRITER]});
    let Next::Send(ticket, _) = agent.on_reply(ticket, calls("5", "run.from_here", look), &mut desk) else { panic!("a price is only read") };
    let start = desk.start_as("from_here");
    assert_eq!(agent.on_reply(ticket, wants("6", start), &mut desk), Next::Approval);
    let said: Vec<_> = asked(&agent).lines.into_iter().map(|line| line.text).collect();
    assert!(said[0].starts_with("Runs 2 cards: ") && said[1].starts_with("Buys 1 request again that may already have been charged."), "{said:?}");
    assert_eq!((said.len(), desk.billed()), (2, 2), "nothing is bought before the yes");
    assert!(matches!(agent.approve(&mut desk), Next::Send(..)));
    desk.finish();
    assert_eq!(desk.billed(), 4);
}
