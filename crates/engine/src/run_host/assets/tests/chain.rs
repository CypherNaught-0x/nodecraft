//! Paid cards around a picture step that waits for the project's storage (#1256), under the limits a
//! run has (#1239): a step that waited in vain leaves no money behind that nothing was sent for, and
//! going on buys only what is missing.
use super::*;
mod new_key;
mod switched;
use crate::{
    commands::{Registry, Resources},
    generation_catalog::GenerationCatalog,
    run_cmds::RunCatalog,
    run_jobs::is_limit_stop,
};
use nodecraft_exec::cost::{Budgets, Charge};
use nodecraft_nodes::layers;
use nodecraft_types::{Currency, Money, TechniqueId};

const SEA: NodeId = NodeId::from_bytes([1; 16]);
const FIRST: NodeId = NodeId::from_bytes([2; 16]);
/// A Layer Editor with the picture on top of [`FIRST`]'s, so it reads a file from the project's storage.
const LOCAL: NodeId = NodeId::from_bytes([3; 16]);
const SECOND: NodeId = NodeId::from_bytes([4; 16]);
const ASIDE: NodeId = NodeId::from_bytes([5; 16]);
const PLACED: NodeId = NodeId::from_bytes([6; 16]);
const MODEL: &str = "fixture.painter";
const PRICE: u64 = 30_000;
const PRICED: &str = r#"type = "per_call", price = "0.03 USD""#;
/// It says what it cost once it has run.
const METERED: &str = r#"type = "by_usage", currency = "USD""#;

/// Paints or models at once, for [`PRICE`] each, and counts the keys it was sent. With a second number
/// it answers no more than that many until it is 0 again.
#[derive(Default)]
struct Painter(Mutex<Vec<String>>, AtomicUsize);

impl Provider for Painter {
    fn id(&self) -> &str {
        "mock"
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let mut keys = self.0.lock().unwrap();
        assert!(!keys.contains(&job.idempotency_key), "nothing is sent twice");
        keys.push(job.idempotency_key.clone());
        let shade = u8::try_from(keys.len()).unwrap();
        let png = nodecraft_media::encode_png(8, 6, &[shade, 80, 160, 255].repeat(48), &Default::default()).unwrap();
        let (mime, bytes) = match job.model.as_str() {
            "canned-mesh" => ("model/obj", format!("v 0 0 0\nv {shade} 0 0\nv 1 1 0\nf 1 2 3\n").into_bytes()),
            _ => ("image/png", png),
        };
        let nth = keys.len();
        drop(keys);
        let waits = || (1..nth).contains(&self.1.load(Ordering::SeqCst));
        let deadline = Instant::now() + Duration::from_secs(60);
        while waits() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut made = Completed::new(vec![Output::Bytes { mime: mime.into(), bytes: bytes.into() }]);
        made.usage.cost = Some(Money::new(Currency::USD, PRICE));
        Box::pin(async move { Ok(Submission::Finished(made)) })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::NotFound, "it answers at once")) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
}

struct Chain {
    session: Session,
    host: RunHost,
    painter: Arc<Painter>,
    budget: JobBudget,
    notices: Vec<RunNotice>,
    _dir: tempfile::TempDir,
}

/// Where a project's files are while it is open.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kept {
    /// In memory only, as in the browser.
    Memory,
    /// In the private storage every project of the desktop app and the CLI has.
    Unsaved,
    /// There as well, the project saved to its file before the run.
    Saved,
    /// In memory, with a file to save to.
    SavedInMemory,
}

/// [`chain_kept`] in an unsaved project.
fn chain(pricing: &str) -> Chain {
    chain_kept(pricing, Kept::Unsaved)
}

/// Text → [`FIRST`] (paid) → [`LOCAL`] → [`SECOND`] (paid), and [`ASIDE`] (paid) on the text alone.
fn chain_kept(pricing: &str, kept: Kept) -> Chain {
    let catalog = nodecraft_catalog::Catalog::from_toml(&format!(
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
[[model.modes]]
id = "image-to-image"
output = "image"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}, {{ role = "image", modality = "image", min = 1, max = 2 }}]
[[model]]
id = "fixture.sculptor"
provider = "mock"
provider_model = "canned-mesh"
label = "Fixture sculptor"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = {{ {pricing} }}
[[model.modes]]
id = "text-to-mesh"
output = "mesh"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
"#
    ))
    .unwrap();
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = empty();
    for id in [FIRST, SECOND, ASIDE] {
        let model = [("model".into(), Value::Text(MODEL.into()))].into();
        let node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(id, Default::default(), &model).unwrap();
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    let text = [("text".into(), Value::Text("The sea at dusk".into()))].into();
    for (id, kind, values) in [(SEA, "source.text", text), (LOCAL, layers::ID, Default::default())] {
        let node = kinds.get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget { log: Arc::default(), budgets: Arc::default(), session: "chain".into(), wall_clock_ms: Arc::new(|| 0) };
    let mut host = RunHost::new(Threads::new(), budget.clone());
    host.storage_wait = Some(Duration::from_millis(100));
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    if kept == Kept::SavedInMemory {
        session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
    } else if kept != Kept::Memory {
        session.attach_storage(Box::new(nodecraft_format::NativeStorage::new(dir.path().join("recovery")).unwrap())).unwrap();
    }
    let png = nodecraft_media::encode_png(4, 4, &[250, 200, 90, 255].repeat(16), &Default::default()).unwrap();
    import_files(&mut session, C, Position { x: -300., y: 0. }, 200., &[Incoming { name: "sun.png", bytes: &png }], &[IMAGE]).unwrap();
    let wires = [
        (SEA, "out", FIRST, "prompt", 0),
        (SEA, "out", SECOND, "prompt", 0),
        (SEA, "out", ASIDE, "prompt", 0),
        (FIRST, "out", LOCAL, layers::INPUT, 0),
        (IMAGE, "out", LOCAL, layers::INPUT, 1),
        (LOCAL, "image", SECOND, "image", 0),
    ];
    for (n, (from, port, to, into, order)) in (40u8..).zip(wires) {
        let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": port}, "to": {"node": to, "port": into}, "order": order});
        session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }
    if matches!(kept, Kept::Saved | Kept::SavedInMemory) {
        session.dispatch("file.save_as", &json!({"location": dir.path().join("sea.ncraft")})).unwrap();
    }
    let painter = Arc::new(Painter::default());
    host.install(&mut session);
    let mut f = Chain { session, host, painter, budget, notices: Vec::new(), _dir: dir };
    f.route(&[FIRST, SECOND, ASIDE]);
    f
}

impl Chain {
    fn add<const N: usize>(&mut self, id: NodeId, kind: &str, params: [(&str, &str); N]) {
        let params = params.map(|(name, value)| (name.to_owned(), Value::Text(value.into()))).into();
        let node = self.session.kinds().get(kind).unwrap().instantiate_instance(id, Default::default(), &params).unwrap();
        self.session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
    }
    fn wire(&mut self, n: u8, from: (NodeId, &str), to: (NodeId, &str)) {
        self.wire_nth(n, from, to, 0);
    }
    fn wire_nth(&mut self, n: u8, from: (NodeId, &str), to: (NodeId, &str), order: u32) {
        let edge = json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": from.0, "port": from.1}, "to": {"node": to.0, "port": to.1}, "order": order});
        self.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }
    fn route(&mut self, nodes: &[NodeId]) {
        let mut routing = ProviderRouting::new();
        let binding = routing.bind_default(Arc::<Painter>::clone(&self.painter)).unwrap();
        for node in nodes {
            routing.select(*node, "mock", binding.target()).unwrap();
        }
        self.session.set_provider_routing(routing).unwrap();
    }
    fn remove(&mut self, nodes: &[NodeId]) {
        for node in nodes {
            self.session.dispatch("node.remove", &json!({"canvas": C, "id": node})).unwrap();
        }
    }
    /// Makes a Technique of the canvas, which gives what `output` makes, and places it as [`PLACED`].
    fn publish(&mut self, output: NodeId) {
        let version = CanvasId::from_bytes([62; 16]);
        let publish = json!({"canvas": C, "published": version, "seed": NodeId::from_bytes([7; 16]), "technique": TechniqueId::from_bytes([8; 16]),
            "name": "Sun", "inputs": [{"node": SEA, "name": "Subject"}], "outputs": [{"node": output, "name": "Sun"}]});
        self.session.dispatch("technique.publish", &publish).unwrap();
        self.session.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": PLACED, "pos": {"x": 400.0, "y": 0.0}})).unwrap();
        self.wire(60, (SEA, "out"), (PLACED, "subject"));
        let document = self.session.document();
        let expanded = nodecraft_exec::technique::expand(document.canvases(), &document.canvases()[&C], self.session.kinds()).unwrap();
        let inner: Vec<_> = expanded.inner.keys().copied().collect();
        drop(expanded);
        self.route(&inner);
    }
    /// Runs `nodes`, which are to buy `jobs`, for that many prices at most.
    fn start(&mut self, mode: &str, nodes: &[NodeId], jobs: u64) {
        self.start_up_to(mode, nodes, jobs, jobs * PRICE);
    }
    fn start_up_to(&mut self, mode: &str, nodes: &[NodeId], jobs: u64, most: u64) {
        let mut request = json!({"canvas": C, "mode": mode, "nodes": nodes});
        let q = self.session.dispatch("run.quote", &request).unwrap();
        assert_eq!(q["allowed"], true, "{q}");
        request["accept"] = if q["complete"] == true {
            assert_eq!(q["totals"]["USD"]["micros"], jobs * PRICE, "{q}");
            json!({"token": q["token"], "amounts": {"USD": jobs * PRICE}, "partial": false, "unpriced_jobs": 0})
        } else {
            let unpriced: u64 = q["usual"].as_array().unwrap().iter().map(|usual| usual["jobs"].as_u64().unwrap()).sum();
            assert_eq!(unpriced, jobs, "{q}");
            json!({"token": q["token"], "amounts": {}, "partial": true, "unpriced_jobs": jobs, "stop_at": {"USD": most}})
        };
        self.session.dispatch("run.start", &request).unwrap();
    }
    fn until(&mut self, mut ready: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ready(self) {
            self.notices.extend(self.host.pump(&mut self.session));
            assert!(Instant::now() < deadline, "{:?} {:?}", self.notices, self.host.jobs());
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn done(&mut self) {
        self.until(|f| !f.host.is_busy());
    }
    fn hold(&self) -> crate::export::busy::Hold {
        crate::export::busy::Hold::new(self.session.assets())
    }
    /// How many results each of `nodes` has.
    fn results<const N: usize>(&self, nodes: [NodeId; N]) -> [usize; N] {
        nodes.map(|node| self.session.document().canvases()[&C].nodes()[&node].history.len())
    }
    /// How many jobs were sent, and that the log has charged exactly those, with nothing open.
    fn bought(&self) -> usize {
        let log = self.budget.log.lock().unwrap();
        let sent = self.painter.0.lock().unwrap().clone();
        assert_eq!(log.pending().count(), 0, "nothing stays reserved");
        let charged: Vec<_> = log.entries().map(|entry| (entry.idempotency_key.clone(), entry.cost.micros, entry.status)).collect();
        assert_eq!(charged.len(), sent.len(), "{charged:?}");
        assert!(sent.iter().all(|key| charged.contains(&(key.clone(), PRICE, Charge::Actual))), "{charged:?}");
        let spent = log.spent_in("chain", None).session.get(&Currency::USD).map_or(0, |money| money.micros);
        assert_eq!(spent, sent.len() as u64 * PRICE);
        sent.len()
    }
    fn why(&self, node: NodeId) -> &str {
        let said = self.notices.iter().rev().find_map(|notice| match notice {
            RunNotice::Failed { node: failed, reason, .. } if *failed == node => Some(reason.as_str()),
            _ => None,
        });
        said.unwrap_or_else(|| panic!("{:?}", self.notices))
    }
}

/// A local step works from the project as it was when its run began, and a card before it has added to
/// that since. It used to fail with "the input image isn't in this project", with the card before it
/// paid for, wherever the project keeps its files.
#[test]
fn a_picture_step_reads_what_a_paid_card_before_it_made() {
    const SMALL: NodeId = NodeId::from_bytes([9; 16]);
    for kept in [Kept::Memory, Kept::Unsaved, Kept::Saved] {
        let mut f = chain_kept(PRICED, kept);
        // A step behind the step, which reads what that one made.
        f.add(SMALL, "image.resize", []);
        f.wire(50, (LOCAL, "image"), (SMALL, "image"));
        f.start("selected", &[FIRST, LOCAL, SMALL, SECOND], 2);
        f.done();
        assert_eq!((f.bought(), f.results([FIRST, LOCAL, SMALL, SECOND])), (2, [1, 1, 1, 1]), "{kept:?}: {:?}", f.notices);
    }
}

/// A step fed by a card that runs once for each item of a batch runs once for each as well. Every item's
/// file comes while the run is going on, the later ones after the step has read the first.
#[test]
fn every_item_of_a_batch_reads_what_a_paid_card_before_it_made() {
    const PROMPTS: NodeId = NodeId::from_bytes([9; 16]);
    const MODELLED: NodeId = NodeId::from_bytes([10; 16]);
    const CONVERTED: NodeId = NodeId::from_bytes([11; 16]);
    for kept in [Kept::Memory, Kept::Unsaved, Kept::Saved] {
        let mut f = chain_kept(PRICED, kept);
        f.add(PROMPTS, nodecraft_nodes::batch::ID, []);
        f.add(MODELLED, nodecraft_nodes::generation::MESH_KIND, [("model", "fixture.sculptor")]);
        f.add(CONVERTED, nodecraft_nodes::mesh::CONVERT, []);
        let text = json!({"canvas": C, "id": PROMPTS, "name": "text", "value": Value::Text("a cup\na bowl\na plate".into())});
        f.session.dispatch("node.param_set", &text).unwrap();
        f.wire(50, (PROMPTS, "item"), (MODELLED, "prompt"));
        f.wire(51, (MODELLED, "out"), (CONVERTED, "model"));
        f.route(&[FIRST, SECOND, ASIDE, MODELLED]);
        f.start("selected", &[MODELLED, CONVERTED], 3);
        f.done();
        assert_eq!((f.bought(), f.results([MODELLED, CONVERTED])), (3, [1, 1]), "{kept:?}: {:?}", f.notices);
        let made = &f.session.document().canvases()[&C].nodes()[&CONVERTED].history[0].outputs;
        assert!(matches!(&made[..], [Value::List(models)] if models.len() == 3) || made.len() == 3, "{made:?}");
    }
}

/// Past a bypassed card a step reads the file of the paid card before that one, which the same run makes. What
/// is switched, saved or taken off the canvas meanwhile changes nothing for the run: it goes on as it began.
#[test]
fn a_picture_step_reads_past_a_bypassed_card_what_a_paid_card_made() {
    const LAST: NodeId = NodeId::from_bytes([9; 16]);
    let bypass =
        |f: &mut Chain, bypassed: bool| f.session.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [LOCAL], "bypassed": bypassed})).map(|_| ());
    for (mode, nodes) in [("selected", vec![FIRST, LAST]), ("from_here", vec![FIRST])] {
        for kept in [Kept::Memory, Kept::SavedInMemory, Kept::Saved] {
            for meddled in [false, true] {
                let what = format!("{mode} {kept:?} {meddled}");
                let mut f = chain_kept(PRICED, kept);
                f.remove(&[SECOND, ASIDE]);
                f.add(LAST, layers::ID, []);
                f.wire(50, (LOCAL, "image"), (LAST, layers::INPUT));
                bypass(&mut f, true).unwrap();
                f.start(mode, &nodes, 1);
                let (deadline, mut off) = (Instant::now() + Duration::from_secs(20), true);
                while f.host.is_busy() {
                    f.notices.extend(f.host.pump(&mut f.session));
                    if meddled && f.host.is_busy() {
                        off = !off;
                        bypass(&mut f, off).unwrap();
                        if kept != Kept::Memory {
                            f.session.dispatch("file.save", &json!({})).unwrap();
                        }
                        // The paid card goes once its picture is there, and that only the run still reads.
                        if f.session.document().canvases()[&C].nodes().get(&FIRST).is_some_and(|card| !card.history.is_empty()) {
                            f.remove(&[FIRST]);
                        }
                    }
                    assert!(Instant::now() < deadline, "{what}: {:?} {:?}", f.notices, f.host.jobs());
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert_eq!((f.bought(), f.results([LOCAL, LAST])), (1, [0, 1]), "{what}: {:?}", f.notices);
                let last = &f.session.document().canvases()[&C].nodes()[&LAST];
                let [Value::Media(file)] = &last.history[0].outputs[..] else { panic!("{what}: {:?}", last.history[0].outputs) };
                assert!(f.session.assets().contains(&file.hash), "{what}");
            }
        }
    }
}

/// The second paid card was accepted with the first. Nothing of its price stays taken when the step
/// between them gives up, or a cap that has room for exactly both would refuse the rest.
#[test]
fn a_chain_whose_picture_step_gave_up_goes_on_with_what_is_missing() {
    for pricing in [PRICED, METERED] {
        let mut f = chain(pricing);
        if pricing == PRICED {
            let caps = Budgets { session: Some(Money::new(Currency::USD, 2 * PRICE)), ..Budgets::default() };
            f.host.set_budgets(&mut f.session, caps);
        }
        let hold = f.hold();
        f.start("selected", &[FIRST, LOCAL, SECOND], 2);
        f.done();
        assert!(crate::action_exec::is_storage_busy(f.why(LOCAL)), "{}", f.why(LOCAL));
        assert!(crate::run_jobs::is_skipped(f.why(SECOND)), "{}", f.why(SECOND));
        assert!(!is_limit_stop(f.why(LOCAL)) && !is_limit_stop(f.why(SECOND)), "a higher limit wouldn't help");
        assert_eq!((f.bought(), f.results([FIRST, LOCAL, SECOND])), (1, [1, 0, 0]));
        assert!(f.host.held_results().is_empty() && f.host.possibly_charged().is_empty());

        // Storage in use still: giving up again costs nothing.
        f.start("with_upstream", &[SECOND], 1);
        f.done();
        assert_eq!((f.bought(), f.results([FIRST, LOCAL, SECOND])), (1, [1, 0, 0]));

        // What the card's "Run again" does.
        drop(hold);
        f.start("with_upstream", &[SECOND], 1);
        f.done();
        assert_eq!((f.bought(), f.results([FIRST, LOCAL, SECOND])), (2, [1, 1, 1]), "{:?}", f.notices);
    }
}

/// The run's limit ends what costs something; a step that waits goes on, and what it feeds isn't sent.
#[test]
fn a_limit_reached_while_a_step_waits_ends_only_what_costs() {
    let mut f = chain(METERED);
    f.host.storage_wait = None;
    // Without the first card, the step waits from the start.
    f.start("selected", &[FIRST], 1);
    f.done();
    let hold = f.hold();
    f.start_up_to("selected", &[LOCAL, SECOND, ASIDE], 2, PRICE);
    let said = |f: &Chain, node: NodeId| f.host.jobs().iter().rev().find(|job| job.node == node).map(|job| job.status());
    f.until(|f| f.results([ASIDE]) == [1] && said(f, LOCAL).is_some_and(|said| said == "Waiting for the project's storage"));
    assert!(f.host.is_busy());
    drop(hold);
    f.done();
    assert!(is_limit_stop(f.why(SECOND)), "{}", f.why(SECOND));
    assert_eq!((f.bought(), f.results([FIRST, LOCAL, SECOND, ASIDE])), (2, [1, 1, 0, 1]));
    f.start("selected", &[SECOND], 1);
    f.done();
    assert_eq!((f.bought(), f.results([FIRST, LOCAL, SECOND, ASIDE])), (3, [1, 1, 1, 1]));
}

/// Inside a technique the first card's result isn't on any card when the step gives up: it is held, and
/// the next run uses it.
#[test]
fn a_technique_whose_picture_step_gave_up_uses_what_was_paid_for() {
    let mut f = chain(PRICED);
    f.remove(&[ASIDE]);
    f.publish(SECOND);

    let hold = f.hold();
    f.start("selected", &[PLACED], 2);
    f.done();
    assert!(crate::action_exec::is_storage_busy(f.why(PLACED)), "{}", f.why(PLACED));
    assert!(f.why(PLACED).contains("running this card again uses it"), "{}", f.why(PLACED));
    assert_eq!((f.bought(), f.results([PLACED]), f.host.held_results().len()), (1, [0], 1));

    drop(hold);
    // The quote can't know that a held result fits: it names the most the run may cost.
    f.start("selected", &[PLACED], 2);
    f.done();
    assert_eq!((f.bought(), f.results([PLACED]), f.host.held_results().len()), (2, [1], 0), "{:?}", f.notices);
}

/// Writes on a thread of its own, as the desktop app does.
struct Writer;

impl crate::save_runner::SaveRunner for Writer {
    fn spawn(&self, job: crate::save_runner::SaveJob) -> Result<(), crate::save_runner::SaveJob> {
        std::thread::spawn(move || job.run());
        Ok(())
    }
}

/// What an inner step made is on no card until the last one is done. A save let go of it, so a later
/// inner step that reads it as well didn't find what was paid for.
#[test]
fn a_save_while_a_technique_runs_keeps_what_its_later_steps_read() {
    const LAST: NodeId = NodeId::from_bytes([9; 16]);
    for kept in [Kept::SavedInMemory, Kept::Saved] {
        // The last step reads what [`FIRST`] made, and what a step between made of it. Each of the two
        // works here or is paid.
        for (paid_between, paid_last) in [(false, false), (false, true), (true, false), (true, true)] {
            // The desktop app writes on another thread and takes no result in meanwhile; the CLI and
            // the browser write between two pumps.
            for (again, background) in [("file.save", false), ("file.save_as", false), ("file.save", true)] {
                if kept == Kept::Saved && again == "file.save_as" && paid_last {
                    continue; // The disk is slow, and where a save goes makes no difference to who reads.
                }
                let what = format!("{kept:?} {paid_between} {paid_last} {again} {background}");
                let mut f = chain_kept(PRICED, kept);
                f.session.set_save_runner(Arc::new(Writer));
                let between = if paid_between {
                    f.remove(&[LOCAL]);
                    f.wire(50, (FIRST, "out"), (SECOND, "image"));
                    (SECOND, "out")
                } else {
                    f.remove(&[SECOND]);
                    (LOCAL, "image")
                };
                let last = if paid_last {
                    (ASIDE, "image")
                } else {
                    f.remove(&[ASIDE]);
                    f.add(LAST, layers::ID, []);
                    (LAST, layers::INPUT)
                };
                f.wire_nth(51, (FIRST, "out"), last, 0);
                f.wire_nth(52, between, last, 1);
                f.publish(last.0);
                let jobs = 1 + u64::from(paid_between) + u64::from(paid_last);
                let to = |f: &Chain, name: &str| json!({"location": f._dir.path().join(name)});
                f.session.dispatch("file.save_as", &to(&f, "first.ncraft")).unwrap();
                let referred = |f: &Chain| f.session.assets().validate_project_presence(f.session.document()).unwrap();
                let before = referred(&f);

                f.start("selected", &[PLACED], jobs);
                let deadline = Instant::now() + Duration::from_secs(60);
                let (mut kept_for_run, mut saves) = (std::collections::BTreeSet::new(), 0);
                while f.host.is_busy() || saves == 0 {
                    // A finished save is taken in before the results are, as in the app.
                    if let Some(saved) = f.session.poll_file() {
                        saved.unwrap();
                    }
                    f.notices.extend(f.host.pump(&mut f.session));
                    if f.host.is_busy() && !f.session.file_status().saving {
                        saves += 1;
                        // Whoever saves meanwhile, to the same file or to another each time.
                        let mut params = if again == "file.save" { json!({}) } else { to(&f, &format!("copy-{}.ncraft", saves % 3)) };
                        params["background"] = json!(background);
                        f.session.dispatch(again, &params).unwrap();
                        kept_for_run.extend(f.session.assets().hashes().copied().filter(|hash| !referred(&f).contains(hash)));
                    }
                    assert!(Instant::now() < deadline, "{what}: {:?}", f.notices);
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert_eq!((f.bought() as u64, f.results([PLACED])), (jobs, [1]), "{what}: {:?}", f.notices);
                assert!(f.host.held_results().is_empty(), "{what}");

                // Nothing is left of it but what the project refers to, in the session and in its file.
                assert!(!kept_for_run.is_empty(), "{what}: a save came between two steps");
                f.session.dispatch("file.save_as", &to(&f, "last.ncraft")).unwrap();
                let after = referred(&f);
                assert!(after.len() > before.len(), "{what}");
                f.session.dispatch("file.open", &to(&f, "last.ncraft")).unwrap();
                assert_eq!(f.session.assets().hashes().copied().collect::<std::collections::BTreeSet<_>>(), after, "{what}");
            }
        }
    }
}
