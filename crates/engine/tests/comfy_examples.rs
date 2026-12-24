//! The ComfyUI workflows in `examples/comfyui` through the engine's commands: read against a
//! server's nodes, placed as cards, and run. Offline against a small fake server; and, opt-in,
//! against a real ComfyUI (built-in nodes only, no model files, nothing billed):
//! `NODECRAFT_LIVE_COMFYUI=1 [NODECRAFT_COMFYUI_URL=http://127.0.0.1:8188] cargo test -p nodecraft-engine --test it comfy_examples`.
#![cfg(not(target_arch = "wasm32"))]
use nodecraft_engine::{
    Session, comfy_workflow_cmds,
    commands::{Registry, Resources, Services},
    generation_catalog::GenerationCatalog,
    jobs::JobBudget,
    provider_routing::ProviderRouting,
    provider_setup::HostEnv,
    run_host::{RunHost, RunNotice},
    secrets::MemoryStore,
    settings::ProviderSettings,
};
use nodecraft_exec::{
    cost::{Budgets, UsageLog},
    driver::{Runtime, TaskFuture},
    scheduler::RetryPolicy,
};
use nodecraft_graph::{Canvas, Change, Edge, Endpoint, Node, Project};
use nodecraft_nodes::comfy_workflow;
use nodecraft_providers::{BoxFuture, Http, HttpRequest, HttpResponse, ProviderError, ReqwestHttp, comfyui::ComfyProvider};
use nodecraft_types::{AssetRef, CanvasId, EdgeId, Integer, MediaMeta, NodeId, ProjectId, TechniqueId, Unsigned, Value};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const C: CanvasId = CanvasId::from_bytes([0x31; 16]);
const CARD: NodeId = NodeId::from_bytes([0x32; 16]);
const PHOTO: NodeId = NodeId::from_bytes([0x33; 16]);

const RESIZE_PHOTO: &str = include_str!("../../../examples/comfyui/resize-photo.api.json");
const THREE_IMAGES: &str = include_str!("../../../examples/comfyui/three-images.api.json");
const NOISE: &str = include_str!("../../../examples/comfyui/noise-variations.ui.json");
const SOFT_NEGATIVE: &str = include_str!("../../../examples/comfyui/soft-negative.ui.json");
/// ComfyUI's own API export of [`SOFT_NEGATIVE`].
const SOFT_NEGATIVE_API: &str = include_str!("fixtures/comfyui/soft-negative.api.json");
const INT_SEED: &str = include_str!("fixtures/comfyui/int-seed.ui.json");
const NOISE_CLIP: &str = include_str!("../../../examples/comfyui/noise-clip.ui.json");

/// What the examples use of a server's node list, written for this test.
const OBJECT_INFO: &str = r#"{
  "EmptyImage": {"input": {"required": {
    "width": ["INT", {"default": 512, "min": 1, "max": 16384}], "height": ["INT", {"default": 512, "min": 1, "max": 16384}],
    "batch_size": ["INT", {"default": 1, "min": 1, "max": 4096}], "color": ["INT", {"default": 0, "min": 0, "max": 16777215}]}}, "output": ["IMAGE"]},
  "LoadImage": {"input": {"required": {"image": [["photo.png"], {"image_upload": true}]}}, "output": ["IMAGE", "MASK"]},
  "ImageAddNoise": {"input": {"required": {"image": ["IMAGE", {}],
    "seed": ["INT", {"default": 0, "min": 0, "max": 18446744073709551615, "control_after_generate": true}],
    "strength": ["FLOAT", {"default": 0.5, "min": 0.0, "max": 1.0}]}}, "output": ["IMAGE"]},
  "ImageScaleBy": {"input": {"required": {"image": ["IMAGE"], "upscale_method": [["nearest-exact", "lanczos"]],
    "scale_by": ["FLOAT", {"default": 1.0, "min": 0.01, "max": 8.0}]}}, "output": ["IMAGE"]},
  "ImageInvert": {"input": {"required": {"image": ["IMAGE"]}}, "output": ["IMAGE"]},
  "ImageBlend": {"input": {"required": {"image1": ["IMAGE"], "image2": ["IMAGE"], "blend_factor": ["FLOAT", {"default": 0.5, "min": 0.0, "max": 1.0}],
    "blend_mode": [["normal", "multiply"]]}}, "output": ["IMAGE"]},
  "PrimitiveInt": {"input": {"required": {"value": ["INT", {"min": -9223372036854775807, "max": 9223372036854775807, "control_after_generate": "fixed"}]}}, "output": ["INT"]},
  "ResizeImageMaskNode": {"input": {"required": {
    "input": ["COMFY_MATCHTYPE_V3", {"template": {"template_id": "t", "allowed_types": "IMAGE,MASK"}}],
    "resize_type": ["COMFY_DYNAMICCOMBO_V3", {"options": [
      {"key": "scale dimensions", "inputs": {"required": {"width": ["INT", {"min": 0, "max": 16384}], "height": ["INT", {"min": 0, "max": 16384}],
        "crop": ["COMBO", {"options": ["disabled", "center"]}]}}},
      {"key": "scale by multiplier", "inputs": {"required": {"multiplier": ["FLOAT", {"min": 0.01, "max": 8.0}]}}}]}],
    "scale_method": ["COMBO", {"options": ["nearest-exact", "lanczos"]}]}}, "output": ["COMFY_MATCHTYPE_V3"]},
  "BatchImagesNode": {"input": {"required": {
    "images": ["COMFY_AUTOGROW_V3", {"template": {"input": {"required": {"image": ["IMAGE", {}]}}, "prefix": "image", "min": 1, "max": 50}}]}}, "output": ["IMAGE"]},
  "CreateVideo": {"input": {"required": {"images": ["IMAGE", {}], "fps": ["FLOAT", {"default": 30.0, "min": 1.0, "max": 120.0}]}, "optional": {"audio": ["AUDIO", {}]}}, "output": ["VIDEO"]},
  "SaveVideo": {"input": {"required": {"video": ["VIDEO", {}], "filename_prefix": ["STRING", {}],
    "format": ["COMFY_DYNAMICCOMBO_V3", {"options": [
      {"key": "mp4", "inputs": {"required": {"codec": ["COMFY_DYNAMICCOMBO_V3", {"options": [{"key": "auto", "inputs": {"required": {}}}]}]}}}]}]}}, "output": [], "output_node": true},
  "SaveImage": {"input": {"required": {"images": ["IMAGE", {}], "filename_prefix": ["STRING", {}]}}, "output": [], "output_node": true}
}"#;

/// A tokio reactor on its own thread, which a real HTTP client needs.
struct Reactor(tokio::runtime::Handle, Instant);
impl Reactor {
    fn start() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            tx.send(runtime.handle().clone()).unwrap();
            runtime.block_on(std::future::pending::<()>());
        });
        Self(rx.recv().unwrap(), Instant::now())
    }
}
impl Runtime for Reactor {
    fn spawn(&self, task: TaskFuture<()>) {
        self.0.spawn(task);
    }
    fn sleep(&self, ms: u64) -> TaskFuture<()> {
        Box::pin(async move { tokio::time::sleep(Duration::from_millis(ms)).await })
    }
    fn now_ms(&self) -> u64 {
        u64::try_from(self.1.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// A ComfyUI that finishes every prompt at once, saving `images` files; keeps what was queued.
#[derive(Default)]
struct Fake {
    images: usize,
    /// A file whose download is refused as too large.
    oversized: Option<&'static str>,
    /// The second prompt runs, but its history can't be read.
    unreadable: AtomicBool,
    /// The node that adds noise is a partner's, paid with credits.
    paid: bool,
    /// The connection drops while a prompt is sent, before it arrives; what was sent.
    drops: AtomicBool,
    dropped: Mutex<Vec<serde_json::Value>>,
    prompts: Mutex<Vec<serde_json::Value>>,
}
impl Http for Fake {
    fn send(&self, r: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        // The first one only: a random prompt id can hold these digits too.
        let path = r.url.split_once("8188").unwrap_or_default().1.to_owned();
        if self.oversized.is_some_and(|name| path.starts_with("/view?") && path.contains(name)) {
            return Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::TooLarge, "over the limit")) });
        }
        let body = match path.split('?').next().unwrap_or_default() {
            "/object_info" if self.paid => OBJECT_INFO.replace(r#""ImageAddNoise": {"#, r#""ImageAddNoise": {"api_node": true, "#).into_bytes(),
            "/object_info" => OBJECT_INFO.as_bytes().to_vec(),
            "/queue" => br#"{"queue_running":[],"queue_pending":[]}"#.to_vec(),
            "/upload/image" => br#"{"name":"stored.png","subfolder":"in","type":"input"}"#.to_vec(),
            "/view" => nodecraft_media::encode_png(4, 4, &[90; 64], &Default::default()).unwrap(),
            "/prompt" => {
                let sent: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                if self.drops.load(Ordering::SeqCst) {
                    self.dropped.lock().unwrap().push(sent);
                    return Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::Network, "the connection dropped")) });
                }
                let id = sent["prompt_id"].clone();
                self.prompts.lock().unwrap().push(sent);
                json!({"prompt_id": id, "number": 1, "node_errors": {}}).to_string().into_bytes()
            }
            p if p.starts_with("/history/") => {
                let id = p.trim_start_matches("/history/");
                let prompts = self.prompts.lock().unwrap();
                match prompts.iter().find(|sent| sent["prompt_id"] == id) {
                    Some(_) if self.unreadable.load(Ordering::SeqCst) && prompts.get(1).is_some_and(|sent| sent["prompt_id"] == id) => {
                        // A paid prompt is followed through anything but a refused token.
                        let status = if self.paid { 401 } else { 200 };
                        return Box::pin(async move { Ok(HttpResponse { status, headers: vec![], body: b"{".to_vec() }) });
                    }
                    Some(sent) => {
                        let saver = sent["prompt"].as_object().unwrap().iter().find(|(_, n)| n["class_type"] == "SaveImage").unwrap().0;
                        let files: Vec<_> = (0..self.images).map(|n| json!({"filename": format!("r{n}.png"), "subfolder": "", "type": "output"})).collect();
                        json!({id: {"outputs": {saver: {"images": files}}, "status": {"status_str": "success", "completed": true, "messages": []}}})
                            .to_string()
                            .into_bytes()
                    }
                    None => b"{}".to_vec(),
                }
            }
            _ => b"{}".to_vec(),
        };
        Box::pin(async move { Ok(HttpResponse { status: 200, headers: vec![], body }) })
    }
}

struct Studio {
    session: Session,
    host: RunHost,
    imported: serde_json::Value,
    provider: Arc<ComfyProvider>,
}

/// Reads the server's nodes and places `workflow` as a card, both as the app does.
fn studio(url: &str, http: Arc<dyn Http>, workflow: &str) -> Studio {
    let snapshot = GenerationCatalog::builtin().unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([0x30; 16]), "Examples").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    let budget = JobBudget {
        log: Arc::new(Mutex::new(UsageLog::default())),
        budgets: Arc::new(Mutex::new(Budgets::default())),
        session: "examples".into(),
        wall_clock_ms: Arc::new(|| 0),
    };
    let reactor = Reactor::start();
    let handle = reactor.0.clone();
    let host = RunHost::new(Arc::new(reactor), budget).with_retry(RetryPolicy { max_attempts: 1, ..Default::default() });
    let mut services = Services::default();
    host.register(&mut services).unwrap();
    let mut routing = ProviderRouting::new();
    let comfy = ComfyProvider::new(url, None, "examples", http.clone(), Arc::new(|| 0)).unwrap();
    let provider = Arc::new(comfy);
    let binding = routing.bind_default(provider.clone()).unwrap();
    routing.select(CARD, comfy_workflow::PROVIDER, binding.target()).unwrap();
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources).with_services(services);
    session.set_provider_routing(routing).unwrap();
    host.install(&mut session);

    let (tx, rx) = std::sync::mpsc::channel();
    let settings = ProviderSettings::with_comfyui(url, "examples");
    handle.spawn(async move {
        let keys = MemoryStore::default();
        let env = HostEnv { keys: &keys, http, settings: &settings, now_ms: Arc::new(|| 0), progress: None };
        tx.send(comfy_workflow_cmds::fetch(&env).await).unwrap();
    });
    let report = comfy_workflow_cmds::finish(&mut session, 1, rx.recv_timeout(Duration::from_secs(60)).unwrap());
    assert!(report.error.is_none(), "{:?}", report.error);
    let import = json!({"canvas": C, "id": CARD, "pos": {"x": 0, "y": 0}, "workflow": workflow});
    let imported = session.dispatch("comfy.workflow.import", &import).unwrap();
    Studio { session, host, imported, provider }
}

impl Studio {
    fn card(&self) -> &Node {
        &self.session.document().canvases()[&C].nodes()[&CARD]
    }

    /// The names of the card's seed and of the mode beside it.
    fn seed_names(&self) -> (String, String) {
        let mapping = comfy_workflow::mapping(self.card()).unwrap();
        mapping.params.iter().find_map(|p| Some((p.spec.name.clone(), p.seed.as_ref()?.name.clone()))).expect("a seed")
    }

    fn seed(&self) -> Option<&Value> {
        self.card().params.get(&self.seed_names().0)
    }

    fn mode(&self) -> Option<&Value> {
        self.card().params.get(&self.seed_names().1)
    }

    fn set_seed(&mut self, seed: u64) {
        let name = self.seed_names().0;
        self.set(&name, Value::Unsigned(Unsigned(seed)));
    }

    fn set_mode(&mut self, mode: &str) {
        let name = self.seed_names().1;
        self.set(&name, Value::Text(mode.into()));
    }

    fn set(&mut self, name: &str, value: Value) {
        self.session.dispatch("node.param_set", &json!({"canvas": C, "id": CARD, "name": name, "value": value})).unwrap();
    }

    /// Wires a `width`x`height` image into the card's one input.
    fn photo(&mut self, width: u32, height: u32) {
        let port = self.card().inputs[0].name.clone();
        let pixels = vec![120; usize::try_from(width * height * 4).unwrap()];
        let png = nodecraft_media::encode_png(width, height, &pixels, &Default::default()).unwrap();
        let hash = self.session.import_asset(&png).unwrap();
        let asset = Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() });
        let node =
            self.session.kinds().get("source.image").unwrap().instantiate_instance(PHOTO, Default::default(), &[("asset".into(), asset)].into()).unwrap();
        self.session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
        let from = Endpoint { node: PHOTO, port: "out".into() };
        let edge = Edge { id: EdgeId::from_bytes([0x34; 16]), from, to: Endpoint { node: CARD, port }, order: 0 };
        self.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    }

    /// Runs the card and returns the files of its new result.
    fn run(&mut self) -> Vec<AssetRef> {
        let (files, notices) = self.run_with_notices();
        assert!(!notices.iter().any(|n| matches!(n, RunNotice::Partial { .. })), "{notices:?}");
        files
    }

    fn run_with_notices(&mut self) -> (Vec<AssetRef>, Vec<RunNotice>) {
        let before = self.card().history.len();
        self.start(CARD);
        let notices = self.finish();
        assert_eq!(self.card().history.len(), before + 1, "{notices:?}");
        let mut files = Vec::new();
        for output in &self.card().history.last().unwrap().outputs {
            match output {
                Value::List(items) => files.extend(items.iter().filter_map(|item| if let Value::Media(a) = item { Some(a.clone()) } else { None })),
                Value::Media(asset) => files.push(asset.clone()),
                _ => {}
            }
        }
        (files, notices)
    }

    /// Quotes and starts a run of `node`.
    fn start(&mut self, node: NodeId) {
        let quote = self.start_quoted(node);
        assert!(quote["allowed"] == true && quote["complete"] == true, "a card on your own server is free: {quote}");
    }

    /// The same for a card that may cost something nobody can say in advance; its quote.
    fn start_quoted(&mut self, node: NodeId) -> serde_json::Value {
        let request = json!({"canvas": C, "mode": "selected", "nodes": [node]});
        let quote = self.session.dispatch("run.quote", &request).unwrap();
        let mut start = request;
        start["accept"] =
            json!({"token": quote["token"], "partial": quote["complete"] == false, "unpriced_jobs": usize::from(quote["complete"] == false), "amounts": {}});
        self.session.dispatch("run.start", &start).unwrap();
        quote
    }

    /// Waits for every run that was started; none may fail.
    fn finish(&mut self) -> Vec<RunNotice> {
        let notices = self.settle();
        assert!(!notices.iter().any(|n| matches!(n, RunNotice::Failed { .. } | RunNotice::Refused { .. })), "{notices:?}");
        notices
    }

    fn settle(&mut self) -> Vec<RunNotice> {
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut notices = Vec::new();
        loop {
            notices.extend(self.host.pump(&mut self.session));
            if !self.host.is_busy() {
                break;
            }
            assert!(Instant::now() < deadline, "the run never finished: {notices:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
        notices
    }

    /// The seed the last run recorded, and the mode recorded with it.
    fn used_seed(&self) -> (u64, String) {
        let settings = &self.card().history.last().unwrap().settings;
        let [job] = settings.as_slice() else { panic!("one job: {settings:?}") };
        let (seed, mode) = self.seed_names();
        let (Some(Value::Unsigned(Unsigned(seed))), Some(Value::Text(mode))) = (job.params.get(&seed), job.params.get(&mode)) else {
            panic!("the seed used is recorded: {:?}", job.params)
        };
        (*seed, mode.clone())
    }
}

fn fake(images: usize, workflow: &str) -> (Studio, Arc<Fake>) {
    faking(images, None, workflow)
}

fn faking(images: usize, oversized: Option<&'static str>, workflow: &str) -> (Studio, Arc<Fake>) {
    let server = Arc::new(Fake { images, oversized, ..Fake::default() });
    (studio("http://127.0.0.1:8188", server.clone(), workflow), server)
}

#[test]
fn an_input_of_a_dynamic_choice_is_a_parameter_and_reaches_the_server() {
    let (mut studio, server) = fake(1, RESIZE_PHOTO);
    assert_eq!(studio.imported["warnings"], json!([]), "{}", studio.imported);
    studio.photo(8, 4);
    assert_eq!(studio.run().len(), 1);
    let sent = server.prompts.lock().unwrap()[0].clone();
    let resize = &sent["prompt"]["2"]["inputs"];
    assert_eq!(resize, &json!({"input": ["1", 0], "resize_type": "scale by multiplier", "resize_type.multiplier": 2.0, "scale_method": "lanczos"}));
    assert_eq!(sent["prompt"]["1"]["inputs"]["image"], "in/stored.png");
}

#[test]
fn a_growing_input_keeps_every_link() {
    let (mut studio, server) = fake(3, THREE_IMAGES);
    assert_eq!(studio.run().len(), 3);
    let sent = server.prompts.lock().unwrap()[0].clone();
    assert_eq!(sent["prompt"]["4"]["inputs"], json!({"images.image0": ["1", 0], "images.image1": ["2", 0], "images.image2": ["3", 0]}));
}

/// A workflow saved with subgraphs (one inside another, placed twice with their own values and
/// once bypassed) is queued as the very prompt ComfyUI makes of it.
#[test]
fn a_workflow_with_subgraphs_sends_what_comfyui_sends() {
    let (mut studio, server) = fake(1, SOFT_NEGATIVE);
    assert_eq!(studio.imported["warnings"], json!([]), "{}", studio.imported);
    studio.run();
    let mut sent = server.prompts.lock().unwrap()[0]["prompt"].clone();
    let mut wanted: serde_json::Value = serde_json::from_str(SOFT_NEGATIVE_API).unwrap();
    for prompt in [&mut sent, &mut wanted] {
        for node in prompt.as_object_mut().unwrap().values_mut() {
            node.as_object_mut().unwrap().remove("_meta");
        }
    }
    // Whole numbers of a fraction input may be written either way.
    wanted["9:2"]["inputs"]["scale_by"] = json!(2.0);
    sent["9:2"]["inputs"]["scale_by"] = json!(sent["9:2"]["inputs"]["scale_by"].as_f64());
    assert_eq!(sent, wanted);
}

/// One file too large to fetch doesn't cost the others, and the run says where it is.
#[test]
fn files_that_fit_are_kept_when_one_is_too_large() {
    let (mut studio, _) = faking(3, Some("r1.png"), THREE_IMAGES);
    let (files, notices) = studio.run_with_notices();
    assert_eq!(files.len(), 2);
    let said: Vec<_> =
        notices.iter().filter_map(|n| if let RunNotice::Partial { node, reason, .. } = n { Some((*node, reason.clone())) } else { None }).collect();
    let [(CARD, reason)] = said.as_slice() else { panic!("{notices:?}") };
    assert!(reason.contains("r1.png"), "{reason}");
}

/// ComfyUI's "randomize" beside a seed: every run draws its own, and records it so it can be
/// made again; the number on the card stays the user's.
#[test]
fn a_randomised_seed_differs_on_every_run_and_is_recorded() {
    let (mut studio, server) = fake(1, NOISE);
    assert_eq!(studio.imported["warnings"], json!([]), "the mode is on the card, not a warning: {}", studio.imported);
    assert_eq!(studio.mode(), Some(&Value::Text("randomize".into())));
    let mut seen = std::collections::BTreeSet::new();
    for run in 0..3 {
        studio.run();
        let (used, mode) = studio.used_seed();
        assert_eq!(server.prompts.lock().unwrap()[run]["prompt"]["2"]["inputs"]["seed"], json!(used), "what was sent is what is recorded");
        assert_eq!(mode, "fixed", "the recorded settings make the same result again");
        seen.insert(used);
    }
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert_eq!(studio.seed(), Some(&Value::Unsigned(Unsigned(11))));
    let stale = nodecraft_exec::staleness::stale(&studio.session.document().canvases()[&C], studio.session.kinds()).unwrap();
    assert!(stale.is_empty(), "drawing a seed doesn't make its own result out of date");
    // Reusing a result's settings sends its seed again.
    let (used, _) = studio.used_seed();
    studio.set_seed(used);
    studio.set_mode("fixed");
    studio.run();
    assert_eq!(server.prompts.lock().unwrap()[3]["prompt"]["2"]["inputs"]["seed"], json!(used));
}

/// A workflow card's result shows what the card sent, by the names of its settings, and gives it
/// back (#1232): the seed only when asked, since the run drew it.
#[test]
fn a_workflow_results_settings_are_shown_and_put_back() {
    use nodecraft_engine::result_settings::{Chosen, ModelState, Recorded};
    let (mut studio, server) = fake(1, NOISE);
    studio.run();
    let (used, _) = studio.used_seed();
    let result = studio.card().history[0].id;
    let at = json!({"canvas": C, "id": CARD, "generation": result});
    let said = studio.session.result_settings(Recorded { canvas: C, id: CARD, generation: result, call: 0 }).unwrap();
    let model = said.model.unwrap();
    assert_eq!((model.name.as_str(), model.state, said.provider.as_deref()), ("ComfyUI workflow", ModelState::Here, Some("ComfyUI")));
    let seed = said.settings.iter().find(|setting| setting.seed.is_some()).unwrap();
    assert_eq!((seed.value.clone(), seed.seed), (used.to_string(), Some(Chosen::Run)));
    assert!(said.settings.iter().all(|setting| setting.known), "every value has its setting: {:?}", said.settings);

    // Everything else on the card changes, and goes back as it was sent.
    let before = studio.card().params.clone();
    let seeds = studio.seed_names();
    let specs: Vec<_> = comfy_workflow::mapping(studio.card()).unwrap().params.into_iter().map(|param| param.spec).collect();
    let mut changed = 0;
    for spec in specs.iter().filter(|spec| spec.name != seeds.0) {
        let now = before.get(&spec.name).or(spec.default.as_ref()).cloned();
        let other = match now {
            Some(Value::Unsigned(Unsigned(n))) => Value::Unsigned(Unsigned(n.saturating_add(1))),
            Some(Value::Text(text)) if matches!(spec.control, nodecraft_types::ParamControl::Text { .. }) => Value::Text(format!("{text}!")),
            _ => continue,
        };
        let set = json!({"canvas": C, "id": CARD, "name": spec.name, "value": other});
        changed += usize::from(studio.session.dispatch("node.param_set", &set).is_ok());
    }
    assert!(changed > 0, "{specs:?}");
    let done = studio.session.dispatch("history.restore_settings", &at).unwrap();
    assert_eq!(done["left_out"], json!([]));
    let effective = |studio: &Studio| specs.iter().map(|spec| studio.card().params.get(&spec.name).or(spec.default.as_ref()).cloned()).collect::<Vec<_>>();
    let wanted: Vec<_> = specs.iter().map(|spec| before.get(&spec.name).or(spec.default.as_ref()).cloned()).collect();
    assert_eq!(effective(&studio), wanted, "the seed and its mode are the card's own again too");
    assert_eq!(server.prompts.lock().unwrap().len(), 1, "nothing ran");

    let mut seed = at.clone();
    seed["what"] = json!("seed");
    studio.session.dispatch("history.restore_settings", &seed).unwrap();
    assert_eq!((studio.seed(), studio.mode()), (Some(&Value::Unsigned(Unsigned(used))), Some(&Value::Text("fixed".into()))));
    studio.run();
    assert_eq!(server.prompts.lock().unwrap()[1]["prompt"]["2"]["inputs"]["seed"], json!(used));

    // A new card is a copy of this one, without its results.
    let mut copy = at.clone();
    copy["node"] = json!(NodeId::from_bytes([0x55; 16]));
    copy["pos"] = json!({"x": 900.0, "y": 0.0});
    studio.session.dispatch("history.restore_settings", &copy).unwrap();
    let made = &studio.session.document().canvases()[&C].nodes()[&NodeId::from_bytes([0x55; 16])];
    assert!(made.history.is_empty() && made.config == studio.card().config, "{made:?}");
}

#[test]
fn a_counting_seed_goes_on_from_the_last_result() {
    let (mut studio, server) = fake(1, NOISE);
    let sent = |run: usize| server.prompts.lock().unwrap()[run]["prompt"]["2"]["inputs"]["seed"].as_u64();
    studio.set_mode("increment");
    for (run, seed) in [(0, 11), (1, 12), (2, 13)] {
        studio.run();
        assert_eq!(sent(run), Some(seed));
    }
    studio.set_mode("decrement");
    studio.run();
    assert_eq!(sent(3), Some(12), "the other way, from where it was");
    // A number typed on the card starts over from there; below zero it wraps to the largest.
    studio.set_seed(0);
    studio.run();
    studio.run();
    assert_eq!((sent(4), sent(5)), (Some(0), Some(u64::MAX)));
}

/// Going back to an earlier result, which is then all a run is given of the card's history, or
/// starting a run before the last one has finished, doesn't make the same result twice.
#[test]
fn a_counting_seed_never_sends_a_number_twice() {
    let (mut studio, server) = fake(1, NOISE);
    let sent = || server.prompts.lock().unwrap().iter().map(|sent| sent["prompt"]["2"]["inputs"]["seed"].as_u64().unwrap()).collect::<Vec<_>>();
    studio.set_mode("increment");
    studio.run();
    studio.run();
    let first = studio.card().history[0].id;
    studio.session.dispatch("history.select", &json!({"canvas": C, "id": CARD, "generation": first})).unwrap();
    studio.run();
    assert_eq!(sent(), [11, 12, 13], "on from the last result, not from the one shown");
    studio.start(CARD);
    studio.start(CARD);
    studio.finish();
    let mut overlapping = sent().split_off(3);
    overlapping.sort_unstable();
    assert_eq!(overlapping, [14, 15]);

    // The project opened again, with an earlier result shown: only its results say where it was.
    // The two that overlapped were recorded with the later number first.
    let mut results = studio.card().history.clone();
    let name = studio.seed_names().0;
    results[3..].sort_by_key(|result| std::cmp::Reverse(result.settings[0].params[&name] == Value::Unsigned(Unsigned(15))));
    let (mut reopened, server) = fake(1, NOISE);
    reopened.set_mode("increment");
    for generation in &results {
        reopened.session.dispatch("run.record", &json!({"canvas": C, "results": [{"node": CARD, "generation": generation}]})).unwrap();
    }
    reopened.session.dispatch("history.select", &json!({"canvas": C, "id": CARD, "generation": first})).unwrap();
    reopened.run();
    assert_eq!(server.prompts.lock().unwrap()[0]["prompt"]["2"]["inputs"]["seed"], json!(16));
    // Another starting number begins again there.
    reopened.set_seed(5);
    reopened.run();
    assert_eq!(server.prompts.lock().unwrap()[1]["prompt"]["2"]["inputs"]["seed"], json!(5));
}

/// About one prompt id in 4000 holds the server's port number; its history is found all the same.
#[test]
fn the_fake_server_knows_a_prompt_whose_id_holds_its_port() {
    let (_, server) = fake(1, NOISE);
    let id = "e1818818-8188-4188-8188-c81880188188";
    server.prompts.lock().unwrap().push(json!({"prompt_id": id, "prompt": {"4": {"class_type": "SaveImage"}}}));
    let reply = futures::executor::block_on(server.send(HttpRequest::get(format!("http://127.0.0.1:8188/history/{id}")))).unwrap();
    let history: serde_json::Value = serde_json::from_slice(&reply.body).unwrap();
    assert_eq!(history[id]["status"]["completed"], true, "{history}");
}

/// A batch item whose result couldn't be read is asked for again under its old key, and the server
/// answers with the picture it already made: the seed recorded with it is the one that made it.
#[test]
fn a_batch_item_recovered_from_the_server_keeps_its_seed() {
    const BATCH: NodeId = NodeId::from_bytes([0x51; 16]);
    const NOISY_PHOTO: &str = r#"{
      "1": {"class_type": "LoadImage", "inputs": {"image": "photo.png"}},
      "2": {"class_type": "ImageAddNoise", "inputs": {"image": ["1", 0], "seed": 11, "strength": 0.5}},
      "3": {"class_type": "SaveImage", "inputs": {"images": ["2", 0], "filename_prefix": "nc"}}}"#;
    for mode in ["randomize", "increment"] {
        let (mut studio, server) = fake(1, NOISY_PHOTO);
        studio.set_mode(mode);
        studio.photo(8, 4);
        // Two photos, one after the other, through a batch in front of the card.
        let photo = studio.session.document().canvases()[&C].nodes()[&PHOTO].clone();
        let second = Node { id: NodeId::from_bytes([0x52; 16]), ..photo };
        let config = nodecraft_nodes::router::config(nodecraft_types::Modality::Image);
        let batch = studio.session.kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(BATCH, config, &Default::default()).unwrap();
        let port = studio.card().inputs[0].name.clone();
        let wires = [(0x53, PHOTO, "out", BATCH, "in", 0), (0x54, second.id, "out", BATCH, "in", 1), (0x55, BATCH, "item", CARD, port.as_str(), 0)];
        for node in [&second, &batch] {
            studio.session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
        }
        studio.session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([0x34; 16])})).unwrap();
        for (id, from, output, to, input, order) in wires {
            let edge = Edge {
                id: EdgeId::from_bytes([id; 16]),
                from: Endpoint { node: from, port: output.into() },
                to: Endpoint { node: to, port: input.into() },
                order,
            };
            studio.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
        }

        server.unreadable.store(true, Ordering::SeqCst);
        studio.start(CARD);
        let notices = studio.settle();
        assert!(notices.iter().any(|n| matches!(n, RunNotice::Failed { .. })), "{mode}: {notices:?}");
        assert!(studio.card().history.last().is_some_and(|kept| kept.is_partial()), "{mode}: {notices:?}");
        server.unreadable.store(false, Ordering::SeqCst);
        studio.start(CARD);
        studio.finish();

        let sent = |from: usize| -> std::collections::BTreeSet<u64> {
            server.prompts.lock().unwrap()[from..].iter().map(|sent| sent["prompt"]["2"]["inputs"]["seed"].as_u64().unwrap()).collect()
        };
        assert_eq!(server.prompts.lock().unwrap().len(), 2, "{mode}: the server ran each photo once");
        let name = studio.seed_names().0;
        let whole = studio.card().history.last().unwrap();
        assert!(!whole.is_partial(), "{mode}");
        let number = |value: &Value| if let Value::Unsigned(Unsigned(n)) = value { *n } else { panic!("{value:?}") };
        assert_eq!(whole.settings.iter().map(|job| number(&job.params[&name])).collect::<std::collections::BTreeSet<_>>(), sent(0), "{mode}");
        if mode == "increment" {
            assert_eq!(sent(0), [11, 12].into());
            studio.start(CARD);
            studio.finish();
            assert_eq!(sent(2), [13, 14].into(), "the recovered item used up no number");
        }
    }
}

/// A paid card alone keeps no partial result: running it again asks for the job it left at the
/// server, and the seed sent and recorded is that job's, not the one the new run chose.
#[test]
fn a_paid_result_recovered_from_the_server_keeps_its_seed() {
    for mode in ["randomize", "increment"] {
        let server = Arc::new(Fake { images: 1, paid: true, ..Fake::default() });
        let mut studio = studio("http://127.0.0.1:8188", server.clone(), NOISE);
        studio.set_mode(mode);
        let quote = studio.start_quoted(CARD);
        assert_eq!(quote["complete"], false, "it spends credits: {quote}");
        studio.finish();
        server.unreadable.store(true, Ordering::SeqCst);
        studio.start_quoted(CARD);
        let notices = studio.settle();
        assert!(notices.iter().any(|n| matches!(n, RunNotice::Failed { .. })), "{mode}: {notices:?}");
        server.unreadable.store(false, Ordering::SeqCst);
        studio.start_quoted(CARD);
        studio.finish();

        let sent: Vec<_> = server.prompts.lock().unwrap().iter().map(|sent| sent["prompt"]["2"]["inputs"]["seed"].as_u64().unwrap()).collect();
        assert_eq!(sent.len(), 2, "{mode}: not bought again");
        assert_eq!(studio.card().history.len(), 2, "{mode}");
        assert_eq!(studio.used_seed().0, sent[1], "{mode}: the seed that made it");
        studio.start_quoted(CARD);
        studio.finish();
        let next = server.prompts.lock().unwrap()[2]["prompt"]["2"]["inputs"]["seed"].as_u64().unwrap();
        assert!(!sent.contains(&next), "{mode}: {next} after {sent:?}");

        // One that never arrived goes out again as it was: the same prompt, under the same id.
        server.drops.store(true, Ordering::SeqCst);
        studio.start_quoted(CARD);
        studio.settle();
        server.drops.store(false, Ordering::SeqCst);
        studio.start_quoted(CARD);
        studio.finish();
        let (dropped, arrived) = (server.dropped.lock().unwrap()[0].clone(), server.prompts.lock().unwrap()[3].clone());
        assert_eq!((&arrived["prompt_id"], &arrived["prompt"]), (&dropped["prompt_id"], &dropped["prompt"]), "{mode}");
        assert_eq!(json!(studio.used_seed().0), arrived["prompt"]["2"]["inputs"]["seed"], "{mode}");
    }
}

/// A card's own results aren't kept inside a technique, but its seed still counts on.
#[test]
fn a_counting_seed_goes_on_inside_a_technique() {
    let (mut studio, server) = fake(1, NOISE);
    studio.set_mode("increment");
    let (version, placed) = (CanvasId::from_bytes([0x41; 16]), NodeId::from_bytes([0x42; 16]));
    let publish = json!({"canvas": C, "published": version, "seed": NodeId::from_bytes([0x43; 16]), "technique": TechniqueId::from_bytes([0x44; 16]),
        "name": "Noise", "inputs": [], "outputs": [{"node": CARD, "name": "Noise"}]});
    studio.session.dispatch("technique.publish", &publish).unwrap();
    studio.session.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": placed, "pos": {"x": 400.0, "y": 0.0}})).unwrap();
    // Routes are per node, those inside the technique too.
    let canvases = studio.session.document().canvases();
    let inner = nodecraft_exec::technique::expand(canvases, &canvases[&C], studio.session.kinds()).unwrap().inner;
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(studio.provider.clone()).unwrap();
    for node in inner.keys().chain([&CARD]) {
        routing.select(*node, comfy_workflow::PROVIDER, binding.target()).unwrap();
    }
    studio.session.set_provider_routing(routing).unwrap();
    for _ in 0..3 {
        studio.start(placed);
        studio.finish();
    }
    let sent: Vec<_> = server.prompts.lock().unwrap().iter().map(|sent| sent["prompt"]["2"]["inputs"]["seed"].clone()).collect();
    assert_eq!(sent, [11, 12, 13]);
    assert_eq!(studio.session.document().canvases()[&C].nodes()[&placed].history.len(), 3);
}

/// A number node set to "randomize" feeds the seed: it changes from run to run, as in ComfyUI.
#[test]
fn a_randomised_number_wired_into_a_seed_differs_on_every_run() {
    let (mut studio, server) = fake(1, INT_SEED);
    assert_eq!(studio.imported["warnings"], json!([]), "{}", studio.imported);
    assert_eq!(studio.mode(), Some(&Value::Text("randomize".into())));
    for _ in 0..3 {
        studio.run();
    }
    let prompts = server.prompts.lock().unwrap();
    let sent: std::collections::BTreeSet<_> = prompts.iter().map(|sent| sent["prompt"]["2"]["inputs"]["value"].as_u64().expect("not negative")).collect();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(prompts[0]["prompt"]["3"]["inputs"]["seed"], json!(["2", 0]));
    let recorded = &studio.card().history.last().unwrap().settings[0].params[&studio.seed_names().0];
    assert!(matches!(recorded, Value::Integer(Integer(n)) if prompts[2]["prompt"]["2"]["inputs"]["value"] == json!(n)), "{recorded:?}");
}

/// Changing which fields a card shows keeps its seed's mode.
#[test]
fn editing_the_fields_keeps_the_seed_mode() {
    let (mut studio, _) = fake(1, NOISE);
    studio.set_mode("increment");
    let id = json!({"canvas": C, "id": CARD});
    let fields = studio.session.dispatch("comfy.workflow.mapping", &id).unwrap();
    let edit = json!({"canvas": C, "id": CARD, "binding": fields["binding"], "inputs": [{"node": "2", "input": "seed", "name": "Noise seed"}],
        "outputs": [{"node": "4", "label": "Noise"}]});
    studio.session.dispatch("comfy.workflow.mapping_set", &edit).unwrap();
    assert_eq!(studio.mode(), Some(&Value::Text("increment".into())));
    let labels: Vec<_> =
        studio.session.dispatch("comfy.workflow.mapping", &id).unwrap()["inputs"].as_array().unwrap().iter().map(|i| i["name"].clone()).collect();
    assert!(labels.contains(&json!("Noise seed")), "{labels:?}");
    studio.run();
    assert_eq!(studio.used_seed().0, 11);
}

/// The same for a signed number, such as the Int node's: runs after the edit still differ.
#[test]
fn editing_the_fields_keeps_a_signed_numbers_mode() {
    let (mut studio, server) = fake(1, INT_SEED);
    let names = studio.seed_names();
    assert_eq!(studio.mode(), Some(&Value::Text("randomize".into())));
    let fields = studio.session.dispatch("comfy.workflow.mapping", &json!({"canvas": C, "id": CARD})).unwrap();
    let edit = json!({"canvas": C, "id": CARD, "binding": fields["binding"], "inputs": [{"node": "2", "input": "value", "name": "Noise number"}],
        "outputs": [{"node": fields["outputs"][0]["node"], "label": "Noise"}]});
    studio.session.dispatch("comfy.workflow.mapping_set", &edit).unwrap();
    assert_eq!(studio.seed_names(), names, "both parameters keep their names");
    assert_eq!(studio.mode(), Some(&Value::Text("randomize".into())));
    studio.run();
    studio.run();
    let prompts = server.prompts.lock().unwrap();
    assert_ne!(prompts[0]["prompt"]["2"]["inputs"]["value"], prompts[1]["prompt"]["2"]["inputs"]["value"]);
}

/// Nested dynamic choices, read from the UI format.
#[test]
fn a_video_example_is_read() {
    let (studio, _) = fake(1, NOISE_CLIP);
    assert_eq!(studio.imported["warnings"], json!([]), "{}", studio.imported);
    assert_eq!(studio.mode(), Some(&Value::Text("increment".into())));
    let Some(Value::Text(workflow)) = studio.card().config.get(comfy_workflow::WORKFLOW) else { panic!("the stored workflow") };
    let stored: serde_json::Value = serde_json::from_str(workflow).unwrap();
    assert_eq!(stored["4"]["inputs"], json!({"video": ["3", 0], "filename_prefix": "NodeCraft/noise-clip", "format": "mp4", "format.codec": "auto"}));
}

/// The address of a real server, when live tests are asked for.
fn live() -> Option<String> {
    (std::env::var("NODECRAFT_LIVE_COMFYUI").as_deref() == Ok("1"))
        .then(|| std::env::var("NODECRAFT_COMFYUI_URL").unwrap_or_else(|_| "http://127.0.0.1:8188".into()))
}

/// What the app says of a server at `url` when somebody asks for its nodes, over a real connection.
fn check(url: &str) -> Result<bool, String> {
    let settings = ProviderSettings::with_comfyui(url, "examples");
    let env =
        HostEnv { keys: &MemoryStore::default(), http: Arc::new(ReqwestHttp::new().unwrap()), settings: &settings, now_ms: Arc::new(|| 0), progress: None };
    let reactor = Reactor::start();
    reactor.0.block_on(comfy_workflow_cmds::fetch(&env)).map(|fetched| fetched.nodes.contains("KSampler")).map_err(|error| error.message)
}

#[test]
fn an_address_that_isnt_comfyui_is_told_from_one_where_nothing_runs() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let url = format!("http://{address}");
    // Another program's page, for every address it is asked for, and then none at all.
    for reply in [
        "HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: close\r\n\r\n<html></html>",
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ] {
        let listener = listener.try_clone().unwrap();
        let page = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let _ = stream.read(&mut [0; 4096]);
            stream.write_all(reply.as_bytes()).unwrap();
        });
        let said = check(&url).unwrap_err();
        assert!(said.starts_with(&format!("what answers at {url} isn't ComfyUI.")), "{said}");
        page.join().unwrap();
    }
    drop(listener);
    let said = check(&url).unwrap_err();
    assert!(said.starts_with(&format!("nothing answers at {url}. Start ComfyUI, then check again")), "{said}");
}

#[test]
fn live_comfyui_answers_with_its_nodes() {
    let Some(url) = live() else { return };
    assert!(check(&url).unwrap(), "KSampler is a core node");
}

/// The width and height of each PNG file, from its header.
fn sizes(studio: &Studio, files: &[AssetRef]) -> Vec<(u32, u32)> {
    let size = |file: &AssetRef| {
        let png = studio.session.assets().get(&file.hash).expect("the file is kept");
        assert_eq!(png[..8], *b"\x89PNG\r\n\x1a\n");
        let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (number(16), number(20))
    };
    files.iter().map(size).collect()
}

#[test]
fn live_comfyui_runs_every_example() {
    let Some(url) = live() else { return };
    let open = |workflow: &str| studio(&url, Arc::new(ReqwestHttp::new().unwrap()), workflow);

    let mut photo = open(RESIZE_PHOTO);
    photo.photo(40, 24);
    let files = photo.run();
    assert_eq!(sizes(&photo, &files), [(80, 48)], "enlarged twice by resize_type.multiplier");

    let mut three = open(THREE_IMAGES);
    let files = three.run();
    assert_eq!(sizes(&three, &files), [(64, 48); 3]);
    assert!(files[0].hash != files[1].hash && files[1].hash != files[2].hash, "three colours in order");

    let mut negative = open(SOFT_NEGATIVE);
    let files = negative.run();
    assert_eq!(sizes(&negative, &files), [(128, 96), (32, 24), (64, 48)], "each placed subgraph with its own values, and a bypassed one");

    let mut noise = open(NOISE);
    let (first, one) = (noise.run(), noise.used_seed().0);
    let (second, two) = (noise.run(), noise.used_seed().0);
    assert_eq!(sizes(&noise, &first), [(192, 96)], "resized to resize_type.width x height");
    assert!(one != two && first[0].hash != second[0].hash, "each run draws its own seed: {one} {two}");

    let mut number = open(INT_SEED);
    let (first, second) = (number.run(), number.run());
    assert!(first[0].hash != second[0].hash, "a number node's own number is drawn too");

    let mut clip = open(NOISE_CLIP);
    let files = clip.run();
    assert!(matches!(files.as_slice(), [file] if file.mime.essence() == "video/mp4"), "{files:?}");
    assert_eq!(clip.used_seed().0, 100);
}

/// More of ComfyUI's nodes with dynamic inputs than the examples need: growing inputs with
/// numbered and with listed names, values in place of connections, outputs that follow an input's
/// type, choices beside and inside each other, a colour, and a wired file name.
#[test]
fn live_comfyui_runs_the_core_nodes_with_dynamic_inputs() {
    let Some(url) = live() else { return };
    let run = |workflow: &str| {
        let mut studio = studio(&url, Arc::new(ReqwestHttp::new().unwrap()), workflow);
        assert_eq!(studio.imported["warnings"], json!([]), "{}", studio.imported);
        let files = studio.run();
        (studio, files)
    };
    let (studio, files) = run(include_str!("fixtures/comfyui/core-nodes.api.json"));
    assert_eq!(files.len(), 2);
    assert_eq!(sizes(&studio, &files)[0], (48, 48), "40 pixels padded by 4 on each side");
    for (workflow, mime) in [(include_str!("fixtures/comfyui/audio.api.json"), "audio/mpeg"), (include_str!("fixtures/comfyui/video.ui.json"), "video/mp4")] {
        let (_, files) = run(workflow);
        assert!(matches!(files.as_slice(), [file] if file.mime.essence() == mime), "{files:?}");
    }
}
