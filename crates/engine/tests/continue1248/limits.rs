//! Several chosen pictures into an input that takes one (#1248) under the spending limits (#1239): the number
//! of jobs is known before anything is sent, a run that stopped at its limit goes on with what is missing,
//! and a technique's next run uses what the last one paid for. The provider counts what it bills.
use super::*;
use nodecraft_engine::run_jobs::{JobState, is_limit_stop};
use nodecraft_nodes::generation::TEXT_KIND;
use nodecraft_providers::{
    BoxFuture, Completed, ErrorKind as Fault, JobHandle, JobInput, JobProgress, Output, Provider, ProviderError, ProviderJob, Submission,
};
use nodecraft_types::{Currency, Money};

const BY_USAGE: &str = r#"type = "by_usage", currency = "USD""#;
const A_CALL: &str = r#"type = "per_call", price = "0.03 USD""#;
/// Says what is in one picture.
const READER: NodeId = NodeId::from_bytes([0x11; 16]);
/// Turns one picture and a text into a video.
const FILM: NodeId = NodeId::from_bytes([0x12; 16]);
/// The technique made of both, on the canvas.
const TOLD: NodeId = NodeId::from_bytes([0x13; 16]);
const EACH: u64 = 30_000;

/// Bills 0.03 USD for each key it hasn't seen, and says so.
#[derive(Clone, Default)]
struct Meter {
    /// `<model> <picture>` of every job it billed, by its key.
    billed: Arc<Mutex<std::collections::BTreeMap<String, String>>>,
    /// The jobs it refuses.
    fails: Arc<Mutex<Option<String>>>,
}

impl Meter {
    fn billed(&self) -> usize {
        self.billed.lock().unwrap().len()
    }
    fn of(&self, model: &str) -> usize {
        self.billed.lock().unwrap().values().filter(|call| call.starts_with(model)).count()
    }
}

impl Provider for Meter {
    fn id(&self) -> &str {
        "mock"
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let shown = job.inputs.iter().filter_map(|input| match input {
            JobInput::Media { bytes, .. } => (1..=6u8).find(|shade| png(*shade)[..] == bytes[..]),
            JobInput::Text { .. } => None,
        });
        let shown: Vec<u8> = shown.collect();
        assert_eq!(shown.len(), 1, "each job gets one picture");
        let call = format!("{} {}", job.model, shown[0]);
        if self.fails.lock().unwrap().as_ref() == Some(&call) {
            return Box::pin(async { Err(ProviderError::new(Fault::BlockedContent, "the fixture refuses this picture")) });
        }
        self.billed.lock().unwrap().insert(job.idempotency_key.clone(), call.clone());
        let output = if job.model == "reader" { Output::Text(call) } else { Output::Bytes { mime: "video/mp4".into(), bytes: Arc::from(film(shown[0])) } };
        let mut done = Completed::new(vec![output]);
        done.usage.cost = Some(Money::new(Currency::USD, EACH));
        Box::pin(async move { Ok(Submission::Finished(done)) })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(async { Err(ProviderError::new(Fault::NotFound, "nothing is queued here")) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
    fn poll_interval_ms(&self, _: &JobProgress) -> u64 {
        5
    }
}

struct Limited {
    s: Session,
    host: RunHost,
    meter: Meter,
    budget: JobBudget,
}

fn models(pricing: &str) -> Catalog {
    let model = |id: &str, output: &str, inputs: &str| {
        format!(
            "[[model]]\nid = \"fixture.{id}\"\nprovider = \"mock\"\nprovider_model = \"{id}\"\nlabel = \"{id}\"\ndescription = \"Public deterministic test fixture\"\n\
             quality = 1\nlatency_s = 0\npricing = {{ {pricing} }}\n[[model.modes]]\nid = \"from-image\"\noutput = \"{output}\"\n\
             inputs = [{{ role = \"prompt\", modality = \"text\", min = 1, max = 1, inline = true }}, {inputs}]\n"
        )
    };
    let reader = model("reader", "text", "{ role = \"image\", modality = \"image\", min = 1, max = 1 }");
    let film = model("film", "video", "{ role = \"first_frame\", modality = \"image\", min = 1, max = 1 }");
    Catalog::from_toml(&format!("{reader}\n{film}")).unwrap()
}

/// The fox's picture in use goes into a card that says what is in it and one that makes a video of it with
/// what the first one says; `told`, a technique made of both stands there too, and gets the picture instead.
fn limited(pricing: &str, told: bool) -> Limited {
    let meter = Meter::default();
    let snapshot = GenerationCatalog::new(RunCatalog::new(models(pricing)).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([9; 16]), "Limits").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let shots = (1..=6).map(|k| (g(k), vec![asset(&png(k), "image/png")])).collect();
    let card = |id, kind: &str, model: &str| {
        let values = [("model".into(), text(model)), ("prompt".into(), text("A fox in the snow"))].into();
        kinds.get(kind).unwrap().instantiate_instance(id, Default::default(), &values).unwrap()
    };
    let nodes = [
        made(FOX, "Fox", vec![port("out", Modality::Image, false)], shots),
        kinds.get("source.image").unwrap().instantiate_instance(n(0x14), Default::default(), &[("asset".into(), asset(&png(6), "image/png"))].into()).unwrap(),
        card(READER, TEXT_KIND, "fixture.reader"),
        card(FILM, VIDEO_KIND, "fixture.film"),
    ];
    for node in nodes {
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Budgets::default())),
        session: "limits".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let host = RunHost::new(Arc::new(Threads(Instant::now())), budget.clone()).with_retry(RetryPolicy { max_attempts: 1, ..Default::default() });
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut s = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    host.install(&mut s);
    for shade in 1..=6 {
        s.import_asset(&png(shade)).unwrap();
    }
    let giver = if told { n(0x14) } else { FOX };
    wire(&mut s, (giver, "out"), (READER, "image"), 0);
    wire(&mut s, (giver, "out"), (FILM, "first_frame"), 0);
    let says = canvas(&s).nodes()[&READER].outputs[0].name.clone();
    wire(&mut s, (READER, &says), (FILM, "prompt"), 0);
    if told {
        let version = CanvasId::from_bytes([0x15; 16]);
        let publish = json!({"canvas": C, "published": version, "seed": n(0x16), "technique": nodecraft_types::TechniqueId::from_bytes([0x17; 16]),
            "name": "Told", "inputs": [{"node": n(0x14), "name": "Picture"}], "outputs": [{"node": FILM, "name": "Film"}]});
        s.dispatch("technique.publish", &publish).unwrap();
        s.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": TOLD, "pos": {"x": 900, "y": 0}})).unwrap();
        let into = canvas(&s).nodes()[&TOLD].inputs[0].name.clone();
        wire(&mut s, (FOX, "out"), (TOLD, &into), 0);
    }
    let canvases = s.document().canvases();
    let inner: Vec<NodeId> = nodecraft_exec::technique::expand(canvases, &canvases[&C], s.kinds()).unwrap().inner.keys().copied().collect();
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(meter.clone())).unwrap();
    for card in inner.iter().chain([&READER, &FILM]) {
        routing.select(*card, "mock", binding.target()).unwrap();
    }
    s.set_provider_routing(routing).unwrap();
    Limited { s, host, meter, budget }
}

impl Limited {
    /// Runs `nodes` as their quote says, up to `stop_at`, and answers how many jobs were billed.
    fn run(&mut self, nodes: &[NodeId], stop_at: Option<u64>) -> usize {
        let quoted = quote(&mut self.s, nodes);
        assert_eq!(quoted["allowed"], true, "{quoted}");
        let known = quoted["totals"]["USD"]["micros"].as_u64();
        let mut accept = json!({"token": quoted["token"], "partial": quoted["complete"] != true, "amounts": {}});
        // What the dialog accepts: the jobs the quote counted, and no more.
        let unpriced = quoted["steps"].as_array().unwrap().iter().filter(|step| step["unpriced"].is_string());
        accept["unpriced_jobs"] = json!(unpriced.map(|step| step["jobs"].as_u64().unwrap()).sum::<u64>());
        if let Some(known) = known {
            accept["amounts"] = json!({"USD": known});
        }
        if let Some(most) = stop_at {
            accept["stop_at"] = json!({"USD": most});
        }
        let before = self.meter.billed();
        self.s.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": nodes, "accept": accept})).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.host.is_busy() {
            self.host.pump(&mut self.s);
            assert!(Instant::now() < deadline, "the run never finished");
            std::thread::sleep(Duration::from_millis(1));
        }
        self.host.pump(&mut self.s);
        self.meter.billed() - before
    }
    fn spent(&self) -> u64 {
        self.budget.log.lock().unwrap().entries().map(|entry| entry.cost.micros).sum()
    }
    /// Which items the result in use of `node` has.
    fn has(&self, node: NodeId) -> Vec<bool> {
        let card = &canvas(&self.s).nodes()[&node];
        let result = card.history.iter().find(|result| Some(result.id) == card.active).unwrap();
        let missing: Vec<usize> = result.incomplete.iter().flat_map(|partial| partial.missing.iter().map(|gap| gap.item as usize)).collect();
        (0..result.items.len()).map(|item| !missing.contains(&item)).collect()
    }
}

/// The jobs of `node` in a quote.
fn jobs(quoted: &Json, node: NodeId) -> u64 {
    quoted["steps"].as_array().unwrap().iter().find(|step| step["node"] == json!(node)).unwrap()["jobs"].as_u64().unwrap()
}

#[test]
fn a_chain_over_the_chosen_pictures_is_priced_whole_and_charged_that() {
    let mut f = limited(A_CALL, false);
    let answer = go(&mut f.s, chosen(FOX, &[2, 4, 5]));
    assert!(answer["feeds"].as_array().unwrap().iter().all(|feed| feed["takes"] == "each"), "{answer}");
    let both = [READER, FILM];
    let quoted = quote(&mut f.s, &both);
    // The video cards' texts aren't written yet, and still each of its jobs is counted.
    assert_eq!((jobs(&quoted, READER), jobs(&quoted, FILM)), (3, 3), "{quoted}");
    assert_eq!((&quoted["complete"], &quoted["estimated"], &quoted["totals"]["USD"]["micros"]), (&json!(true), &json!([]), &json!(6 * EACH)));
    // A session limit below that refuses all of it before the first job.
    let limit = |micros| Budgets { session: Some(Money::new(Currency::USD, micros)), ..Budgets::default() };
    f.host.set_budgets(&mut f.s, limit(6 * EACH - 1));
    assert_eq!(quote(&mut f.s, &both)["allowed"], false);
    f.host.set_budgets(&mut f.s, limit(6 * EACH));
    assert_eq!(f.run(&both, None), 6);
    assert_eq!((f.spent(), f.has(FILM)), (6 * EACH, vec![true; 3]), "exactly the quote");
}

#[test]
fn a_run_that_stopped_at_its_limit_goes_on_with_the_pictures_it_left_out() {
    let mut f = limited(BY_USAGE, false);
    f.s.dispatch("edge.disconnect", &json!({"canvas": C, "id": canvas(&f.s).edges().values().find(|e| e.to.port == "prompt").unwrap().id})).unwrap();
    go(&mut f.s, chosen(FOX, &[1, 2, 3, 4, 5]));
    let quoted = quote(&mut f.s, &[FILM]);
    assert_eq!((&quoted["usual"][0]["jobs"], &quoted["complete"]), (&json!(5), &json!(false)), "{quoted}");
    // Three make 0.09; a fourth would make it 0.12.
    assert_eq!(f.run(&[FILM], Some(100_000)), 3);
    assert_eq!((f.spent(), f.has(FILM).iter().filter(|there| **there).count()), (3 * EACH, 3));
    let stopped = f.host.jobs().iter().filter(|job| matches!(&job.state, JobState::Failed { reason, .. } if is_limit_stop(reason))).count();
    assert_eq!(stopped, 2, "the card offers to continue with a higher limit");
    // Going on counts, runs and charges the other two alone.
    let quoted = quote(&mut f.s, &[FILM]);
    assert_eq!((&quoted["usual"][0]["jobs"], &quoted["usual"][0]["each"]["micros"]), (&json!(2), &json!(EACH)), "{quoted}");
    assert_eq!(f.run(&[FILM], Some(100_000)), 2);
    assert_eq!((f.spent(), f.has(FILM)), (5 * EACH, vec![true; 5]));
}

/// Its price isn't known, and neither is what the card before it will say: its jobs are counted all the same.
#[test]
fn a_chain_without_a_price_stops_at_the_amount_and_goes_on() {
    let mut f = limited(BY_USAGE, false);
    go(&mut f.s, chosen(FOX, &[1, 2, 3]));
    let quoted = quote(&mut f.s, &[READER, FILM]);
    assert_eq!((jobs(&quoted, READER), jobs(&quoted, FILM), &quoted["estimated"]), (3, 3, &json!([])), "{quoted}");
    assert_eq!(f.run(&[READER, FILM], Some(4 * EACH)), 4);
    assert_eq!((f.meter.of("reader"), f.meter.of("film")), (3, 1));
    assert_eq!(f.run(&[FILM], None), 2, "no text is written again");
    assert_eq!((f.spent(), f.has(FILM)), (6 * EACH, vec![true; 3]));
}

#[test]
fn a_technique_uses_what_was_paid_for_when_it_goes_on_with_chosen_pictures() {
    let mut f = limited(BY_USAGE, true);
    let answer = go(&mut f.s, chosen(FOX, &[1, 2, 3]));
    assert_eq!(answer["feeds"][0]["node"], json!(TOLD), "{answer}");
    let quoted = quote(&mut f.s, &[TOLD]);
    assert_eq!(quoted["allowed"], true, "{quoted}");
    // Its own step sends nothing, and isn't counted.
    let counted: u64 = quoted["steps"].as_array().unwrap().iter().filter_map(|step| step["jobs"].as_u64()).sum();
    assert_eq!(counted, 6, "{quoted}");
    // All three are read, and one of them is filmed.
    assert_eq!(f.run(&[TOLD], Some(4 * EACH)), 4);
    assert_eq!(f.has(TOLD).iter().filter(|there| **there).count(), 1);
    let held = f.host.held_results();
    assert_eq!(held.iter().map(|view| view.outputs).sum::<usize>(), 2, "{held:?}");
    assert!(held.iter().all(|view| view.paid && view.reuse && view.node == TOLD), "{held:?}");
    // A higher limit: the other two videos alone are bought.
    assert_eq!(f.run(&[TOLD], Some(4 * EACH)), 2);
    assert_eq!((f.meter.of("reader"), f.meter.of("film"), f.spent()), (3, 3, 6 * EACH), "nothing is bought twice");
    assert_eq!(f.has(TOLD), vec![true; 3]);
    assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
}

#[test]
fn a_picture_the_provider_refused_is_the_only_one_tried_again() {
    let mut f = limited(A_CALL, true);
    go(&mut f.s, chosen(FOX, &[1, 2]));
    *f.meter.fails.lock().unwrap() = Some("film 2".into());
    assert_eq!(f.run(&[TOLD], None), 3);
    assert_eq!(f.has(TOLD), [true, false]);
    *f.meter.fails.lock().unwrap() = None;
    assert_eq!(f.run(&[TOLD], None), 1, "what is in it was paid for already");
    assert_eq!((f.has(TOLD), f.meter.billed()), (vec![true, true], 4));
}

/// A second Batch on an input for one file would give each job two: refused before anything is sent.
#[test]
fn a_second_batch_on_the_same_input_is_refused_before_it_costs_anything() {
    let mut f = limited(A_CALL, false);
    go(&mut f.s, chosen(FOX, &[1, 2]));
    wire(&mut f.s, (FOX, "out"), (READER, "image"), 1);
    let mut again = request(chosen(FOX, &[3, 4]));
    again["id"] = json!(n(0xab));
    f.s.dispatch("history.continue", &again).unwrap();
    let quoted = quote(&mut f.s, &[READER]);
    assert_eq!(quoted["allowed"], false, "{quoted}");
    assert_eq!(f.meter.billed(), 0);
}
