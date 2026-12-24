//! The CLI's runs against the mock provider: nothing here reads the keychain or calls a real one.
use super::*;
use nodecraft_engine::commands::{Registry, Resources};
use nodecraft_engine::generation_catalog::GenerationCatalog;
use nodecraft_engine::provider_setup::Readiness;
use nodecraft_engine::run_cmds::RunCatalog;
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_provider_testkit::mock::{MockFailure, MockModel, MockOutput, MockProvider};
use nodecraft_providers::{BoxFuture, JobHandle, Provider, ProviderError, Submission};
use nodecraft_types::ProjectId;

const C: CanvasId = CanvasId::from_bytes([91; 16]);
const N: NodeId = NodeId::from_bytes([92; 16]);

const MOCK_IMAGE: &str = r#"
[[model]]
id = "mock-square"
provider = "mock"
provider_model = "mock-image"
label = "Mock image"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.04 USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
"#;

/// A session with one image card on the mock model, routed and ready to run.
fn scene(model: MockModel) -> (Session, Runner) {
    scene_with(model, None)
}

/// [`scene`], its runner held to `spend` when given.
fn scene_with(model: MockModel, spend: Option<&Spend>) -> (Session, Runner) {
    scene_on(Arc::new(MockProvider::new("mock", [("mock-image".to_owned(), model)])), spend)
}

/// [`scene`] with `provider` in the mock's place.
fn scene_on(provider: Arc<dyn Provider>, spend: Option<&Spend>) -> (Session, Runner) {
    let catalog = nodecraft_catalog::Catalog::from_toml(MOCK_IMAGE).unwrap();
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([93; 16]), "Runs").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut node = kinds
        .get(nodecraft_nodes::generation::KIND)
        .unwrap()
        .instantiate_instance(
            N,
            Default::default(),
            &[("model".into(), Output::Text("mock-square".into())), ("prompt".into(), Output::Text("A red square".into()))].into(),
        )
        .unwrap();
    node.title = "Red square!".into();
    Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let mut services = Services::default();
    let runner = match spend {
        Some(spend) => Runner::with_spend(&mut services, "cli-test".into(), spend).unwrap(),
        None => Runner::new(&mut services, "cli-test".into()).unwrap(),
    };
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    let mut maker = move |adapter: &str| -> Result<Arc<dyn Provider>, Readiness> {
        if adapter == "mock" { Ok(Arc::clone(&provider)) } else { Err(Readiness::NotSetUp("not in this test".into())) }
    };
    crate::quote::prepare(&mut session, C, &[N], &mut maker).unwrap();
    runner.install(&mut session);
    (session, runner)
}

#[test]
fn a_paid_run_needs_consent_then_runs_and_exports_its_result() {
    let (mut session, mut runner) = scene(MockModel::new(MockOutput::Image));
    let quote = crate::quote::quote(&mut session, C, &[N]).unwrap();
    let refused = runner.run(&mut session, C, &[N], &quote, Consent::default()).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Budget);
    assert!(refused.message.contains("--yes"), "{}", refused.message);

    let steps = runner.run(&mut session, C, &[N], &quote, Consent { spend: true }).unwrap();
    assert_eq!(steps, [json!({"node": N, "status": "recorded"})]);
    let dir = tempfile::tempdir().unwrap();
    let out = out_folder(dir.path()).unwrap();
    let written = export(&mut session, C, &[N], &out).unwrap();
    let [result] = written.as_slice() else { panic!("{written:?}") };
    let path = PathBuf::from(result["path"].as_str().unwrap());
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("red-square-") && name.ends_with("-out-1.png"), "{name}");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), result["bytes"].as_u64().unwrap());

    assert!(result.get("old_recipe").is_none(), "{result}");

    // A second export never replaces the first: it takes the next free name. A recipe file there
    // whose image was moved away is left, and said.
    std::fs::write(dir.path().join(name.replace("-out-1.png", "-out-1-2.png.recipe.json")), r#"{"nodecraft_recipe": 1}"#).unwrap();
    let again = export(&mut session, C, &[N], &out).unwrap();
    assert_eq!(again[0]["old_recipe"], "left", "{again:?}");
    assert!(report_text(&json!({"results": again})).contains("it may describe another image"));
    let second = again[0]["path"].as_str().unwrap();
    assert!(second.ends_with("-out-1-2.png") && std::fs::metadata(&path).is_ok(), "{again:?}");
    assert_eq!(out_folder(&dir.path().join("nowhere")).unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(out_folder(&path).unwrap_err().kind, ErrorKind::InvalidInput);
}

#[test]
fn a_failed_step_is_reported_not_raised() {
    let mut refusing = MockModel::new(MockOutput::Image);
    refusing.fail = Some(MockFailure::Submit(nodecraft_providers::ErrorKind::UnsupportedInput));
    let (mut session, mut runner) = scene(refusing);
    let quote = crate::quote::quote(&mut session, C, &[N]).unwrap();
    let steps = runner.run(&mut session, C, &[N], &quote, Consent { spend: true }).unwrap();
    let [step] = steps.as_slice() else { panic!("{steps:?}") };
    assert_eq!(step["status"], "failed", "{step}");
    assert!(report_text(&json!({"steps": steps})).contains("failed"));
}

/// Paints a real picture at once.
struct Painter;

impl Provider for Painter {
    fn id(&self) -> &str {
        "mock"
    }
    fn submit<'a>(&'a self, _: &'a nodecraft_providers::ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let png = include_bytes!("../../../../assets/app-icon/hicolor/16x16/apps/io.github.cyphernaught0x.nodecraft.png");
        let made = nodecraft_providers::Completed::new(vec![nodecraft_providers::Output::Bytes { mime: "image/png".into(), bytes: png.as_slice().into() }]);
        Box::pin(async move { Ok(Submission::Finished(made)) })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<nodecraft_providers::JobProgress, ProviderError>> {
        Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::NotFound, "it answers at once")) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
}

/// The step's picture didn't exist when the run began: it failed, with the picture before it paid for.
#[test]
fn a_picture_step_reads_what_the_run_generated() {
    let editor = NodeId::from_bytes([94; 16]);
    let (mut session, mut runner) = scene_on(Arc::new(Painter), None);
    let dir = tempfile::tempdir().unwrap();
    session.attach_storage(Box::new(nodecraft_format::NativeStorage::new(dir.path().join("recovery")).unwrap())).unwrap();
    session.dispatch("file.save_as", &json!({"location": dir.path().join("square.ncraft")})).unwrap();
    let node = json!({"canvas": C, "id": editor, "kind": nodecraft_nodes::layers::ID, "pos": {"x": 400.0, "y": 0.0}});
    session.dispatch("node.create", &node).unwrap();
    let ends = json!({"id": nodecraft_types::EdgeId::from_bytes([95; 16]), "from": {"node": N, "port": "out"}, "to": {"node": editor, "port": nodecraft_nodes::layers::INPUT}, "order": 0});
    session.dispatch("edge.connect", &json!({"canvas": C, "edge": ends})).unwrap();
    let quote = crate::quote::quote(&mut session, C, &[N, editor]).unwrap();
    let steps = runner.run(&mut session, C, &[N, editor], &quote, Consent { spend: true }).unwrap();
    assert_eq!(steps, [json!({"node": N, "status": "recorded"}), json!({"node": editor, "status": "recorded"})]);
}

/// What the paid step of a Technique made is on no card while the step after it still has to read it,
/// and whoever saves meanwhile (an agent on the same session) must not take it away.
#[test]
fn a_save_between_two_steps_of_a_technique_loses_nothing() {
    let [between, editor, placed] = [93, 94, 96].map(|n| NodeId::from_bytes([n; 16]));
    let version = CanvasId::from_bytes([97; 16]);
    let (mut session, mut runner) = scene_on(Arc::new(Painter), None);
    let dir = tempfile::tempdir().unwrap();
    session.attach_storage(Box::new(nodecraft_format::NativeStorage::new(dir.path().join("recovery")).unwrap())).unwrap();
    for id in [between, editor] {
        session.dispatch("node.create", &json!({"canvas": C, "id": id, "kind": nodecraft_nodes::layers::ID, "pos": {"x": 400.0, "y": 0.0}})).unwrap();
    }
    // The last step reads the painted picture too, once the one between is done with it.
    let wires = [(N, "out", between, 0), (between, "image", editor, 0), (N, "out", editor, 1)];
    for (n, (from, port, to, order)) in (100u8..).zip(wires) {
        let edge = json!({"id": nodecraft_types::EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": port}, "to": {"node": to, "port": nodecraft_nodes::layers::INPUT}, "order": order});
        session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }
    let publish = json!({"canvas": C, "published": version, "seed": NodeId::from_bytes([98; 16]), "technique": nodecraft_types::TechniqueId::from_bytes([99; 16]),
        "name": "Square", "inputs": [], "outputs": [{"node": editor, "name": "Square"}]});
    session.dispatch("technique.publish", &publish).unwrap();
    session.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": placed, "pos": {"x": 800.0, "y": 0.0}})).unwrap();
    session.dispatch("file.save_as", &json!({"location": dir.path().join("square.ncraft")})).unwrap();
    let mut maker = |_: &str| -> Result<Arc<dyn Provider>, Readiness> { Ok(Arc::new(Painter)) };
    crate::quote::prepare(&mut session, C, &[placed], &mut maker).unwrap();
    runner.install(&mut session);

    let quote = crate::quote::quote(&mut session, C, &[placed]).unwrap();
    let accept = accept(&quote, Consent { spend: true }).unwrap();
    session.dispatch("run.start", &json!({"canvas": C, "mode": "with_upstream", "nodes": [placed], "accept": accept})).unwrap();
    let (mut told, started) = (Vec::new(), Instant::now());
    while told.is_empty() || runner.host.is_busy() {
        told.extend(runner.host.pump(&mut session));
        session.dispatch("file.save", &json!({})).unwrap();
        assert!(started.elapsed() < Duration::from_secs(60), "{told:?}");
        std::thread::sleep(PUMP_EVERY);
    }
    assert!(told.iter().any(|notice| matches!(notice, RunNotice::Recorded { node, .. } if *node == placed)), "{told:?}");
}

/// A result that lacks a file is kept, and the report says so beside it.
#[test]
fn a_recorded_step_says_what_is_missing_from_it() {
    let other = NodeId::from_bytes([94; 16]);
    let unaccounted = NodeId::from_bytes([95; 16]);
    let mut steps = vec![
        json!({"node": N, "status": "recorded"}),
        json!({"node": other, "status": "recorded"}),
        json!({"node": N, "status": "failed", "reason": "no"}),
        json!({"node": unaccounted, "status": "unaccounted", "reason": "the charge couldn't be recorded"}),
    ];
    tell_partial(&mut steps, &[(N, "one file was too large".into()), (unaccounted, "one file was too large".into())]);
    assert_eq!(steps[0], json!({"node": N, "status": "recorded", "reason": "one file was too large"}));
    assert_eq!(steps[1], json!({"node": other, "status": "recorded"}));
    assert_eq!(steps[2]["reason"], "no", "a failure keeps its own reason");
    assert_eq!(steps[3]["reason"], "the charge couldn't be recorded; one file was too large");
    let text = report_text(&json!({"quote": {}, "steps": steps, "results": []}));
    assert!(text.contains("recorded: one file was too large"), "{text}");
}

#[test]
fn a_result_cut_short_is_kept_and_reported_as_such() {
    let reason = "the mock stopped before the end";
    let (mut session, mut runner) = scene(MockModel { cut_short: Some(reason), ..MockModel::new(MockOutput::Image) });
    let quote = crate::quote::quote(&mut session, C, &[N]).unwrap();
    let steps = runner.run(&mut session, C, &[N], &quote, Consent { spend: true }).unwrap();
    assert_eq!(steps, [json!({"node": N, "status": "recorded"}), json!({"node": N, "status": "cut_short", "reason": reason})]);
    assert!(report_text(&json!({"steps": steps})).contains(&format!("cut_short: {reason}")));
    let dir = tempfile::tempdir().unwrap();
    let written = export(&mut session, C, &[N], &out_folder(dir.path()).unwrap()).unwrap();
    assert!(written[0]["path"].is_string(), "{written:?}");
}

#[test]
fn a_stale_or_unreadable_quote_is_refused() {
    let (mut session, mut runner) = scene(MockModel::new(MockOutput::Image));
    let mut quote = crate::quote::quote(&mut session, C, &[N]).unwrap();
    quote["token"] = json!("not the quote's token");
    assert!(runner.run(&mut session, C, &[N], &quote, Consent { spend: true }).is_err());
    assert!(accept(&json!({}), Consent { spend: true }).is_err());
    assert!(accept(&json!({"token": "t", "allowed": false, "blocks": ["over budget"]}), Consent { spend: true }).unwrap_err().message.contains("over budget"));
    let full =
        |blocks: Value| accept(&json!({"token": "t", "allowed": false, "blocks": blocks, "no_room": "no room for more"}), Consent { spend: true }).unwrap_err();
    assert_eq!((full(json!([])).kind, full(json!([])).message.as_str()), (ErrorKind::Conflict, "the run isn't allowed: no room for more"));
    assert_eq!(full(json!(["over budget"])).kind, ErrorKind::Budget);
    let free = json!({"token": "t", "allowed": true, "complete": true, "steps": [], "steps_total": 0, "totals": {}});
    assert_eq!(accept(&free, Consent::default()).unwrap(), json!({"token": "t", "amounts": {}}));
    let partial = json!({"token": "t", "allowed": true, "complete": false, "steps": [{"unpriced": "no price", "jobs": 2}], "steps_total": 1, "totals": {}});
    assert!(accept(&partial, Consent::default()).is_err());
    assert_eq!(accept(&partial, Consent { spend: true }).unwrap(), json!({"token": "t", "amounts": {}, "partial": true, "unpriced_jobs": 2}));
}

#[test]
fn file_names_are_safe_and_distinct() {
    let id = NodeId::from_bytes([0xab; 16]);
    assert_eq!(stem("../My  Fox/étude", "image", id), format!("my-fox-tude-{}", &id.to_string()[..8]));
    assert_eq!(stem("  ", "text", id), format!("text-{}", &id.to_string()[..8]));
    assert_eq!(name("fox", "../im age", Some(0)), "fox-im-age-1");
    assert_eq!(name("fox", "étude", None), "fox-tude");
    assert_eq!(name("fox", "日本", None), "fox-out");
    assert_eq!(extension("application/x-unknown"), "bin");
}

#[test]
fn an_unanswered_estimate_wait_has_a_defensive_deadline_and_keeps_its_id() {
    let (mut session, mut runner) = scene(MockModel::new(MockOutput::Image));
    let started = Instant::now();
    let result = runner.wait_estimate(&mut session, 12_345, Duration::ZERO);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(result["request"], 12_345);
    assert_eq!(result["status"], "not_estimated");
    assert!(result["reason"].as_str().is_some_and(|reason| !reason.is_empty()));
}

#[test]
fn runners_sharing_a_spend_are_held_to_its_budget_together() {
    let spend = Spend::default();
    let usd = nodecraft_types::Currency::try_from("USD".to_owned()).unwrap();
    spend.budgets.lock().unwrap().project = Some(nodecraft_types::Money { currency: usd, micros: 50_000 });
    let (mut session, mut runner) = scene_with(MockModel::new(MockOutput::Image), Some(&spend));
    let quote = crate::quote::quote(&mut session, C, &[N]).unwrap();
    let steps = runner.run(&mut session, C, &[N], &quote, Consent { spend: true }).unwrap();
    assert_eq!(steps[0]["status"], "recorded", "{steps:?}");

    // A second runner, as the next served run gets: its 0.04 would bring the total past 0.05.
    let (mut session, mut runner) = scene_with(MockModel::new(MockOutput::Image), Some(&spend));
    let quote = crate::quote::quote(&mut session, C, &[N]).unwrap();
    let outcome = runner.run(&mut session, C, &[N], &quote, Consent { spend: true });
    let refused = match &outcome {
        Err(error) => error.message.to_lowercase(),
        Ok(steps) => steps[0].to_string().to_lowercase(),
    };
    assert!(outcome.as_ref().map_or(true, |steps| steps[0]["status"] != "recorded"), "{outcome:?}");
    assert!(refused.contains("budget"), "{refused}");
}

#[test]
fn a_run_past_its_deadline_is_cancelled_and_reported_as_timed_out() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let (mut session, mut runner) = scene(slow);
    let quote = crate::quote::quote(&mut session, C, &[N]).unwrap();
    let started = Instant::now();
    let ran = runner.run_within(&mut session, C, &[N], &quote, Consent { spend: true }, Some(started)).unwrap();
    assert!(ran.timed_out && ran.made().is_empty() && ran.held.is_empty(), "{:?}", ran.steps);
    assert_eq!(ran.status(&[]), "timed_out");
    assert!(TIMED_OUT.contains("may still be charged"));
    assert!(started.elapsed() < CANCEL_GRACE, "the cancelled job stopped without waiting out the grace");
}

const MOCK_SPEECH: &str = r#"
[[model]]
id = "mock-speech"
provider = "mock"
provider_model = "mock-audio"
label = "Mock speech"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.01 USD" }
[[model.modes]]
id = "text-to-audio"
output = "audio"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
"#;

/// The start of an MP3 file, `len` bytes long.
fn mp3(len: usize) -> nodecraft_providers::Output {
    let mut bytes = b"ID3\x04\0\0\0\0\0\0\xFF\xFB\x90\x64".to_vec();
    bytes.resize(len, 7);
    nodecraft_providers::Output::Bytes { mime: "audio/mpeg".into(), bytes: bytes.into() }
}

/// A speech card on a mock model that sends three previews and then keeps running (#1070), until
/// the run's deadline cancels it.
#[test]
fn a_streaming_sound_reports_how_much_has_arrived() {
    let catalog = nodecraft_catalog::Catalog::from_toml(MOCK_SPEECH).unwrap();
    let snapshot = GenerationCatalog::new(RunCatalog::new(catalog).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([94; 16]), "Speech").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let values = [("model".into(), Output::Text("mock-speech".into())), ("prompt".into(), Output::Text("Hello from a paper boat".into()))].into();
    let node = kinds.get(nodecraft_nodes::generation::AUDIO_KIND).unwrap().instantiate_instance(N, Default::default(), &values).unwrap();
    Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let mut services = Services::default();
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let told = Arc::clone(&lines);
    let mut runner =
        Runner::with_progress(&mut services, "cli-test".into(), &Spend::default(), Box::new(move |line| told.lock().unwrap().push(line.to_owned()))).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    let mut model = MockModel::new(MockOutput::Audio);
    model.polls = u32::MAX;
    let mock = MockProvider::new("mock", [("mock-audio".to_owned(), model)]).with_previews("mock-audio", [mp3(4 * 1024), mp3(8 * 1024), mp3(12 * 1024)]);
    let mut maker = move |adapter: &str| -> Result<Arc<dyn Provider>, Readiness> {
        if adapter == "mock" { Ok(Arc::new(mock.clone())) } else { Err(Readiness::NotSetUp("not in this test".into())) }
    };
    crate::quote::prepare(&mut session, C, &[N], &mut maker).unwrap();
    runner.install(&mut session);
    let quote = crate::quote::quote(&mut session, C, &[N]).unwrap();
    let deadline = Instant::now() + Duration::from_millis(1500);
    let ended = runner.run_within(&mut session, C, &[N], &quote, Consent { spend: true }, Some(deadline)).unwrap();
    assert!(ended.timed_out);
    let lines = lines.lock().unwrap().clone();
    assert!(!lines.is_empty(), "the sound so far was reported");
    assert!(lines.iter().all(|line| line.starts_with(&format!("{N}: ")) && line.ends_with(" KiB of sound so far")), "{lines:?}");
    // Told at once, then at most once more within the second and a half, and only as it grew.
    assert!(lines.len() <= 2, "{lines:?}");
    assert!(lines.windows(2).all(|pair| pair[0] != pair[1]), "{lines:?}");
}

#[test]
fn progress_is_told_at_once_then_at_most_once_a_second_and_only_as_it_grows() {
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    assert!(due(None, 0, start), "the first preview is told at once");
    assert!(!due(Some((4096, start)), 8192, at(999)), "not again within the second");
    assert!(due(Some((4096, start)), 8192, at(1000)), "a second later, as it grew");
    assert!(!due(Some((8192, start)), 8192, at(5000)), "never while it doesn't grow");
    assert!(!due(Some((8192, at(10))), 9000, start), "a clock that went back is not a second later");
}

/// Image cards, one per model, each on a model of its own; and what the provider was asked.
fn cards(models: &[MockModel], spend: &Spend) -> (Session, Runner, MockProvider, Vec<NodeId>) {
    let toml: String = (0..models.len())
        .map(|n| MOCK_IMAGE.replace("\"mock-square\"", &format!("\"mock-square-{n}\"")).replace("\"mock-image\"", &format!("\"mock-image-{n}\"")))
        .collect();
    let snapshot = GenerationCatalog::new(RunCatalog::new(nodecraft_catalog::Catalog::from_toml(&toml).unwrap()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([95; 16]), "Cards").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut ids = Vec::new();
    for n in 0..models.len() {
        let id = NodeId::from_bytes([100 + u8::try_from(n).unwrap(); 16]);
        let values = [("model".into(), Output::Text(format!("mock-square-{n}"))), ("prompt".into(), Output::Text("A red square".into()))].into();
        let node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
        ids.push(id);
    }
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let mut services = Services::default();
    let runner = Runner::with_spend(&mut services, "cli-test".into(), spend).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    let mock = MockProvider::new("mock", models.iter().enumerate().map(|(n, model)| (format!("mock-image-{n}"), *model)));
    let provider = mock.clone();
    let mut maker = move |_: &str| -> Result<Arc<dyn Provider>, Readiness> { Ok(Arc::new(provider.clone())) };
    crate::quote::prepare(&mut session, C, &ids, &mut maker).unwrap();
    runner.install(&mut session);
    (session, runner, mock, ids)
}

#[test]
fn a_run_past_its_deadline_returns_what_had_finished() {
    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let (mut session, mut runner, _, ids) = cards(&[MockModel::new(MockOutput::Image), slow], &Spend::default());
    let quote = crate::quote::quote(&mut session, C, &ids).unwrap();
    let deadline = Instant::now() + Duration::from_millis(1500);
    let ran = runner.run_within(&mut session, C, &ids, &quote, Consent { spend: true }, Some(deadline)).unwrap();
    assert!(ran.timed_out);
    assert!(ran.steps.contains(&json!({"node": ids[0], "status": "recorded"})), "{:?}", ran.steps);
    assert_eq!(ran.made(), [ids[0]]);
    let dir = tempfile::tempdir().unwrap();
    let written = export(&mut session, C, &ran.made(), &out_folder(dir.path()).unwrap()).unwrap();
    assert!(written.len() == 1 && written[0]["path"].is_string(), "{written:?}");
}

#[test]
fn a_job_that_wont_stop_is_reported_unfinished_and_its_charge_kept() {
    let mut stubborn = MockModel::new(MockOutput::Image);
    stubborn.polls = u32::MAX;
    stubborn.fail = Some(MockFailure::Cancel(nodecraft_providers::ErrorKind::UnsupportedInput));
    let spend = Spend::default();
    let (mut session, runner, mock, ids) = cards(&[stubborn], &spend);
    let mut runner = runner.with_grace(Duration::from_millis(200));
    let quote = crate::quote::quote(&mut session, C, &ids).unwrap();
    let deadline = Instant::now() + Duration::from_millis(800);
    let ran = runner.run_within(&mut session, C, &ids, &quote, Consent { spend: true }, Some(deadline)).unwrap();
    assert!(ran.timed_out);
    assert_eq!(mock.billed(), 1);
    let [step] = ran.steps.as_slice() else { panic!("{:?}", ran.steps) };
    assert_eq!(step["status"], "unfinished", "{step}");
    assert!(step["reason"].as_str().unwrap().contains("charge for it"), "{step}");
    let log = spend.log.lock().unwrap();
    let charges: Vec<_> = log.entries().map(|entry| (entry.status, entry.cost.micros)).collect();
    assert_eq!(charges, [(nodecraft_exec::cost::Charge::Unresolved, 40_000)], "budgets still count it");
}

/// A result cut short that can't go on its card either: what is held never passes for a whole one.
#[test]
fn a_held_result_that_was_cut_short_still_says_so() {
    let cut = MockModel { cut_short: Some("the mock stopped before the end"), ..MockModel::new(MockOutput::Video) };
    let (mut session, mut runner, _, ids) = cards(&[cut], &Spend::default());
    let quote = crate::quote::quote(&mut session, C, &ids).unwrap();
    let ran = runner.run_within(&mut session, C, &ids, &quote, Consent { spend: true }, None).unwrap();
    let held = keep(&session, C, &ran.held, None);
    let [result] = held.as_slice() else { panic!("{held:?}") };
    let reason = result["reason"].as_str().unwrap();
    assert!(reason.contains("the mock stopped before the end"), "{reason}");
}

#[test]
fn a_paid_result_that_doesnt_fit_its_card_is_written_beside_the_others() {
    // The model returns a video, which an image card can't take.
    let (mut session, mut runner, _, ids) = cards(&[MockModel::new(MockOutput::Video)], &Spend::default());
    let quote = crate::quote::quote(&mut session, C, &ids).unwrap();
    let ran = runner.run_within(&mut session, C, &ids, &quote, Consent { spend: true }, None).unwrap();
    assert_eq!(ran.status(&[]), "partial");
    let reason = ran.steps[0]["reason"].as_str().unwrap();
    assert!(ran.steps[0]["status"] == "failed" && !reason.contains("queue panel") && reason.contains("`held`"), "{reason}");
    let dir = tempfile::tempdir().unwrap();
    let out = out_folder(dir.path()).unwrap();
    let held = keep(&session, C, &ran.held, Some(&out));
    let [result] = held.as_slice() else { panic!("{held:?}") };
    let path = PathBuf::from(result["outputs"][0]["path"].as_str().unwrap());
    assert!(path.file_name().unwrap().to_str().unwrap().ends_with("-held-1.mp4"), "{path:?}");
    let [made] = ran.held[0].outputs.as_slice() else { panic!("{:?}", ran.held) };
    let nodecraft_providers::Output::Bytes { bytes, .. } = made else { panic!("{made:?}") };
    assert_eq!(std::fs::read(&path).unwrap(), bytes.as_ref(), "exactly what the provider returned");
    // Never over a file already there.
    let again = keep(&session, C, &ran.held, Some(&out));
    assert!(again[0]["outputs"][0]["path"].as_str().unwrap().ends_with("-held-1-2.mp4"), "{again:?}");
    let told = report_text(&json!({"status": "partial", "steps": ran.steps, "results": [], "held": held}));
    assert!(told.contains(path.to_str().unwrap()) && !told.contains("queue panel"), "{told}");

    // Without a folder it can't be kept, and the report says so rather than that it is held.
    let lost = keep(&session, C, &ran.held, None);
    assert_eq!(lost[0]["outputs"][0]["status"], "not_kept", "{lost:?}");
    assert!(report_text(&json!({"steps": [], "held": lost})).contains("--out"));
}
