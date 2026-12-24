//! What a Technique's form says of a result after a real run of it over a batch: one that ends short of all it was
//! asked for has made something too, and may have been billed for it.
use super::*;
use nodecraft_providers::{BoxFuture, ErrorKind, JobHandle, JobProgress, ProviderError, ProviderJob, Submission};
use nodecraft_types::TechniqueId;
use std::sync::atomic::AtomicBool;

mod limits;

const PLACED: NodeId = NodeId::from_bytes([0x50; 16]);
const SUBJECT: NodeId = NodeId::from_bytes([0x51; 16]);
const BATCH: NodeId = NodeId::from_bytes([0x52; 16]);
const EARLIER: &str = "The result below is from an earlier run.";
const PARTLY: &str = "What it did finish is below.";

/// Makes pictures, but refuses a "bad" one and never ends a "slow" one by itself.
#[derive(Clone)]
struct Choosy(MockProvider, Arc<AtomicBool>);

impl nodecraft_providers::Provider for Choosy {
    fn id(&self) -> &str {
        self.0.id()
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let asks = |word: &str| job.inputs.iter().any(|input| matches!(input, nodecraft_providers::JobInput::Text { text, .. } if text.contains(word)));
        if asks("bad") {
            return Box::pin(async { Err(ProviderError::new(ErrorKind::UnsupportedInput, "it doesn't draw this")) });
        }
        if asks("slow") {
            return Box::pin(async { Ok(Submission::Queued(JobHandle { remote_id: "slow".into(), data: serde_json::Value::Null })) });
        }
        self.0.submit(job)
    }
    fn poll<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        if handle.remote_id != "slow" {
            return self.0.poll(handle);
        }
        let stopped = self.1.load(Ordering::SeqCst);
        Box::pin(async move {
            Ok(if stopped {
                JobProgress::Failed(ProviderError::new(ErrorKind::Cancelled, "it was stopped"))
            } else {
                JobProgress::Running { fraction: None, message: None, partial: None }
            })
        })
    }
    fn cancel<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        if handle.remote_id != "slow" {
            return self.0.cancel(handle);
        }
        self.1.store(true, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn poll_interval_ms(&self, _: &JobProgress) -> u64 {
        2
    }
}

/// The form of a Technique that draws each of these `subjects`.
fn form(subjects: &str) -> Harness<'static, NodeCraftApp> {
    let choosy = Choosy(image(MockModel::new(MockOutput::Image)), Arc::default());
    let mut h =
        scene(Box::new(move |adapter, _| if adapter == "mock" { Ok(Arc::new(choosy.clone())) } else { Err(Readiness::NotSetUp("not in this test".into())) }));
    placed(&mut h, subjects, &[(N, "Drawing")]);
    h
}

/// Opens the form of a Technique that has each of `steps` draw each of these `subjects`, a result of its own each.
fn placed(h: &mut Harness<'static, NodeCraftApp>, subjects: &str, steps: &[(NodeId, &str)]) {
    let session = &mut h.state_mut().session;
    let mut ask = |command: &str, params: serde_json::Value| session.dispatch(command, &params).unwrap();
    ask("node.create", json!({"canvas": C, "id": SUBJECT, "kind": "source.text", "pos": {"x": -300.0, "y": 420.0}}));
    ask("node.param_set", json!({"canvas": C, "id": SUBJECT, "name": "text", "value": Value::Text("a hill".into())}));
    let wire = |id: u8, from: (NodeId, &str), to: (NodeId, &str)| json!({"canvas": C, "edge": {"id": EdgeId::from_bytes([id; 16]), "from": {"node": from.0, "port": from.1}, "to": {"node": to.0, "port": to.1}, "order": 0}});
    for (id, (step, _)) in (1..).zip(steps) {
        ask("edge.connect", wire(id, (SUBJECT, "out"), (*step, "prompt")));
    }
    let version = CanvasId::from_bytes([0x71; 16]);
    let outputs: Vec<_> = steps.iter().map(|(node, name)| json!({"node": node, "name": name})).collect();
    ask(
        "technique.publish",
        json!({"canvas": C, "published": version, "seed": NodeId::from_bytes([40; 16]), "technique": TechniqueId::from_bytes([0x7e; 16]),
            "name": "Draw", "inputs": [{"node": SUBJECT, "name": "Subject"}], "outputs": outputs, "params": []}),
    );
    ask("technique.place", json!({"canvas": C, "version": version, "id": PLACED, "pos": {"x": 700.0, "y": 120.0}}));
    ask("node.create", json!({"canvas": C, "id": BATCH, "kind": nodecraft_nodes::batch::ID, "pos": {"x": 300.0, "y": 620.0}}));
    ask("node.param_set", json!({"canvas": C, "id": BATCH, "name": "text", "value": Value::Text(subjects.into())}));
    ask("edge.connect", wire(9, (BATCH, "item"), (PLACED, "subject")));
    opened(h);
}

fn opened(h: &mut Harness<'static, NodeCraftApp>) {
    h.state_mut().open_app_mode(PLACED);
    crate::app::tests::pictures(h);
    h.run_steps(6);
}

fn results(app: &NodeCraftApp) -> &[nodecraft_graph::Generation] {
    &app.session.document().canvases()[&C].nodes()[&PLACED].history
}

fn says(h: &Harness<'static, NodeCraftApp>, words: &str) -> bool {
    h.query_all_by(|node| node.label().or(node.value()).is_some_and(|said| said.contains(words))).next().is_some()
}

/// Presses the form's Run and accepts what it costs.
fn run(h: &mut Harness<'static, NodeCraftApp>) {
    crate::app::tests::pictures(h);
    let at = h.query_all_by_role_and_label(Role::Button, "Run").last().unwrap().rect().center();
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    frames(h, |app| app.run_confirm.is_some());
    let accept = h.get_by_label_contains("Refresh for").accesskit_node().label().unwrap_or_default();
    press(h, Role::Button, &accept);
}

/// Frames until `done`; what runs keeps the form moving, so it is stepped and not settled.
fn frames(h: &mut Harness<'static, NodeCraftApp>, done: impl Fn(&NodeCraftApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(h.state()) {
        assert!(Instant::now() < deadline, "never got there; notice: {:?}", h.state().notice);
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    crate::app::tests::pictures(h);
    h.run_steps(6);
}

fn subjects(h: &mut Harness<'static, NodeCraftApp>, text: &str) {
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": C, "id": BATCH, "name": "text", "value": Value::Text(text.into())})).unwrap();
    h.run_steps(6);
}

#[test]
fn what_a_run_finished_before_it_failed_is_not_from_an_earlier_one() {
    let mut h = form("a fox\nbad\nan owl");
    run(&mut h);
    frames(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, PLACED).is_some()));
    assert_eq!(results(h.state()).len(), 1, "what finished is kept");
    assert!(results(h.state())[0].incomplete.is_some());
    assert!(says(&h, "1 of 3 items didn't finish") && says(&h, "Not all items have a result: 1 failed"));
    assert!(says(&h, PARTLY) && !says(&h, "earlier run"), "it is this run's own");

    // The next one makes nothing at all: now it is from an earlier run.
    subjects(&mut h, "bad\nbad too");
    run(&mut h);
    frames(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, PLACED).is_some_and(|why| !why.contains("didn't finish"))));
    assert_eq!(results(h.state()).len(), 1);
    assert!(says(&h, EARLIER) && !says(&h, PARTLY));
}

#[test]
fn what_a_run_finished_before_it_was_stopped_is_not_from_an_earlier_one() {
    let mut h = form("a fox\nan owl");
    run(&mut h);
    frames(&mut h, |app| idle(app) && results(app).len() == 1);
    assert!(!says(&h, EARLIER) && !says(&h, PARTLY), "nothing went wrong");

    subjects(&mut h, "a hare\nslow");
    run(&mut h);
    frames(&mut h, |app| {
        let mine = |job: &&nodecraft_engine::run_jobs::JobView| job.node == PLACED && !job.state.is_final();
        app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().filter(mine).count() == 1 && runs.jobs().iter().filter(mine).all(|job| job.sent))
    });
    assert!(says(&h, "The result below is from before this run."));
    // Stopped in the queue, the one drawing alone: the other is kept.
    let runs = h.state_mut().runs.as_mut().unwrap();
    let slow = runs.jobs().iter().find(|job| job.node == PLACED && !job.state.is_final()).unwrap().key;
    runs.cancel(slow).unwrap();
    frames(&mut h, idle);
    let runs = h.state().runs.as_ref().unwrap();
    assert!(runs.failure(C, PLACED).is_some_and(|why| why.contains("cancelled")), "{:?} {:?}", runs.failure(C, PLACED), runs.stopped(C, PLACED));
    assert_eq!(results(h.state()).len(), 2, "what finished is kept");
    assert!(says(&h, "Not all items have a result"));
    assert!(says(&h, PARTLY) && !says(&h, EARLIER));

    // The one from before it, looked at, is from an earlier run.
    let older = h.query_all_by(|node| node.label().is_some_and(|name| name.starts_with("Result 1 of 2,"))).last().unwrap();
    older.scroll_to_me();
    h.run_steps(20);
    let at = h.query_all_by(|node| node.label().is_some_and(|name| name.starts_with("Result 1 of 2,"))).last().unwrap().rect().center();
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.run_steps(6);
    assert!(says(&h, EARLIER) && !says(&h, PARTLY));
}
