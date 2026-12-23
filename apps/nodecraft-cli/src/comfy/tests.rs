use super::*;
const CATALOG: &str = r#"{
 "LoadImage":{"input":{"required":{"image":[["sample.png"],{"image_upload":true}]}},"output":["IMAGE","MASK"]},
 "SaveImage":{"input":{"required":{"images":["IMAGE",{}],"filename_prefix":["STRING",{}]}},"output":[],"output_node":true}
}"#;
const FLOW: &str = r#"{"1":{"class_type":"LoadImage","inputs":{"image":"sample.png"}},"2":{"class_type":"SaveImage","inputs":{"images":["1",0],"filename_prefix":"NodeCraft"}}}"#;
fn fetched() -> Result<workflow::Fetched, Error> {
    Ok(Arc::new(workflow::NodeCatalog::parse(CATALOG.as_bytes()).unwrap().0).into())
}
fn arguments(dir: &Path) -> ImportArgs {
    let workflow = dir.join("workflow.json");
    std::fs::write(&workflow, FLOW).unwrap();
    ImportArgs {
        workflow,
        out: dir.join("imported.ncraft"),
        project: None,
        canvas: None,
        server: Some("GPU".into()),
        title: Some("Comfy workflow".into()),
        params: Vec::new(),
        json: true,
    }
}
fn settings() -> ProviderSettings {
    ProviderSettings { comfyui: vec![nodecraft_engine::settings::ComfyServer::new("GPU", "http://127.0.0.1:8188")], ..Default::default() }
}
#[test]
fn cli97_comfy_import_uses_engine_commands_pins_selected_server_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let args = arguments(dir.path());
    let result = import(&args, &settings(), fetched).unwrap();
    let project = crate::project::open_with_assets(&args.out).unwrap();
    let canvas: CanvasId = result["canvas"].as_str().unwrap().parse().unwrap();
    let id: NodeId = result["node"].as_str().unwrap().parse().unwrap();
    let node = &project.document().canvases()[&canvas].nodes()[&id];
    assert_eq!(node.kind, "generation.comfy_workflow");
    assert_eq!(node.title, "Comfy workflow");
    assert_eq!(node.config[nodecraft_engine::provider_setup::COMFY_SERVER_CONFIG], nodecraft_types::Value::Text("GPU".into()));
    assert_eq!(result["import"]["ports"].as_array().unwrap().len(), 1);
    let original = std::fs::read(&args.out).unwrap();
    assert!(import(&args, &settings(), || panic!("existing output must be refused before network")).is_err());
    assert_eq!(std::fs::read(&args.out).unwrap(), original);
    assert_eq!(owned_entries(dir.path()), 2, "owned staging and native asset folders are retired");
}
#[test]
fn cli97_comfy_failed_fetch_or_conversion_publishes_no_project_and_preserves_input() {
    let dir = tempfile::tempdir().unwrap();
    let args = arguments(dir.path());
    assert!(import(&args, &settings(), || Err(invalid("fixture unavailable"))).is_err());
    assert!(!args.out.exists());
    std::fs::write(&args.workflow, r#"{"1":{"class_type":"MissingClass","inputs":{}}}"#).unwrap();
    assert!(import(&args, &settings(), fetched).is_err());
    assert!(!args.out.exists());
    assert_eq!(owned_entries(dir.path()), 1);
    for values in [vec!["flow.json", "--out", "a", "--out", "b"], vec!["flow.json", "--out"], vec!["flow.json", "--wat", "x"], vec!["flow.json"]] {
        assert!(import_args(&values.into_iter().map(String::from).collect::<Vec<_>>()).is_err());
    }
}
#[test]
fn cli97_new_project_publication_preserves_large_indexed_assets_without_system_temp() {
    use nodecraft_types::{AssetRef, MediaMeta, Value as Typed};
    let dir = tempfile::tempdir().unwrap();
    let canvas = CanvasId::from_bytes([1; 16]);
    let mut project = Project::new(ProjectId::from_bytes([97; 16]), "Large CLI fixture").unwrap();
    Change::AddCanvas { canvas: Canvas::new(canvas, "Video") }.apply(&mut project).unwrap();
    let context = crate::project::native_context(dir.path()).unwrap();
    let mut session =
        Session::with_storage(Snapshot { project, assets: AssetStore::with_context(context), epoch: 0 }, crate::project::ephemeral(dir.path()).unwrap())
            .unwrap();
    let mut movie = include_bytes!("../../../../crates/providers/src/fal/fixtures/blue.mp4").to_vec();
    let padding = 17 * 1024 * 1024u32;
    movie.extend_from_slice(&padding.to_be_bytes());
    movie.extend_from_slice(b"free");
    movie.resize(movie.len() + padding as usize - 8, 0);
    let hash = session.import_asset_reader(&mut std::io::Cursor::new(&movie), &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    let node = NodeId::from_bytes([2; 16]);
    session.dispatch("node.create", &json!({"canvas":canvas,"id":node,"kind":"source.video","pos":{"x":0,"y":0}})).unwrap();
    session.dispatch("node.param_set",&json!({"canvas":canvas,"id":node,"name":"asset","value":Typed::Media(AssetRef { hash,mime:"video/mp4".parse().unwrap(),meta:MediaMeta::default() })})).unwrap();
    let original = dir.path().join("large.ncraft");
    Destination::new(&original).unwrap().save(&session).unwrap();
    drop(session);
    let mut args = arguments(dir.path());
    args.project = Some(original.clone());
    let before = std::fs::read(&original).unwrap();
    import(&args, &settings(), fetched).unwrap();
    let context = crate::project::native_context(dir.path()).unwrap();
    let restored = crate::project::snapshot_in_context(&args.out, context).unwrap();
    let asset = &restored.project.canvases()[&canvas].nodes()[&node].params["asset"];
    let Typed::Media(asset) = asset else { panic!("media reference retained") };
    let mut copied = Vec::new();
    restored.assets.copy_verified_to(asset, &mut copied, &TransferCancel::default(), &StreamMetrics::default()).unwrap();
    assert_eq!(copied, movie);
    assert_eq!(std::fs::read(&original).unwrap(), before);
    drop(restored);
    assert_eq!(owned_entries(dir.path()), 3, "only source, workflow and imported output remain");
}

fn owned_entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().filter(|e| e.as_ref().unwrap().file_name() != ".nodecraft-assets-v1.lock").count()
}

#[test]
fn cli97_comfy_workflow_size_and_command_envelope_are_refused_before_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let args = arguments(dir.path());
    for size in [MAX_WORKFLOW_BYTES, MAX_WORKFLOW_BYTES + 1] {
        let mut text = FLOW.to_owned();
        text.push_str(&" ".repeat(size - FLOW.len()));
        std::fs::write(&args.workflow, text).unwrap();
        let error = import(&args, &settings(), || panic!("oversized workflow cannot contact the server")).unwrap_err();
        assert!(error.message.contains("limit"), "{error:?}");
        assert!(!args.out.exists());
    }
    assert_eq!(owned_entries(dir.path()), 1, "failed envelope validation cleans its private staging");
}
#[test]
fn cli97_comfy_url_display_never_echoes_credentials_or_invalid_url_text() {
    let raw = "http://fixture-user:fixture-password@127.0.0.1:8188/comfy?token=fixture-query#fixture-fragment";
    assert_eq!(shown_url(raw).as_deref(), Some("http://127.0.0.1:8188/comfy"));
    for raw in ["invalid fixture-secret", "file:///fixture-secret", "data:fixture-secret"] {
        assert_eq!(shown_url(raw), None);
    }
}

/// The example workflows imported and run as `comfy import` and `run` do, against a real server
/// (built-in nodes only, nothing billed). Opt-in: `NODECRAFT_LIVE_COMFYUI=1`, with its address in
/// `NODECRAFT_COMFYUI_URL` unless it is ComfyUI's own. Keys come from an empty store, never from
/// the keychain.
#[test]
fn live_comfyui_imports_and_runs_the_examples() {
    if std::env::var("NODECRAFT_LIVE_COMFYUI").as_deref() != Ok("1") {
        return;
    }
    let url = std::env::var("NODECRAFT_COMFYUI_URL").unwrap_or_else(|_| "http://127.0.0.1:8188".into());
    let settings =
        ProviderSettings { comfyui: vec![nodecraft_engine::settings::ComfyServer::new("GPU", &url)], install_salt: "cli-live".into(), ..Default::default() };
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/comfyui");
    let dir = tempfile::tempdir().unwrap();
    // The photo workflow needs a picture wired in, so it is only imported here.
    for (name, files) in [
        ("resize-photo.api", &[][..]),
        ("three-images.api", &["png"; 3]),
        ("soft-negative.ui", &["png"; 3]),
        ("noise-variations.ui", &["png"]),
        ("noise-clip.ui", &["mp4"]),
    ] {
        let args = ImportArgs { workflow: examples.join(format!("{name}.json")), out: dir.path().join(format!("{name}.ncraft")), ..arguments(dir.path()) };
        let fetch = fetcher_with(nodecraft_engine::secrets::MemoryStore::default(), settings.clone(), "GPU").unwrap();
        let imported = import(&args, &settings, fetch).unwrap();
        assert_eq!(imported["import"]["warnings"], json!([]), "{name}: {imported}");
        if files.is_empty() {
            continue;
        }
        let mut services = nodecraft_engine::commands::Services::default();
        let mut runner = crate::run::Runner::new(&mut services, "cli-live".into()).unwrap();
        let mut session = crate::project::open_with_assets(&args.out).unwrap().with_services(services);
        let canvas = crate::quote::canvas_of(&session, None).unwrap();
        let targets = crate::quote::targets(&session, canvas, &[]).unwrap();
        let mut maker = crate::providers::maker_with(nodecraft_engine::secrets::MemoryStore::default(), settings.clone()).unwrap();
        // As `quote::prepare`, from this test's settings instead of the ones saved on this computer.
        crate::quote::Routing::new(settings.clone()).prepare(&mut session, canvas, &targets, &mut maker, true).unwrap();
        session.swap_resource(Some(nodecraft_engine::run_cmds::BudgetState { budgets: Default::default(), spent: Default::default() }));
        runner.install(&mut session);
        let quoted = crate::quote::quote(&mut session, canvas, &targets).unwrap();
        // Your own server is free, so no consent is needed.
        let steps = runner.run(&mut session, canvas, &targets, &quoted, crate::run::Consent::default()).unwrap();
        assert_eq!(steps, [json!({"node": imported["node"], "status": "recorded"})], "{name}");
        let out = dir.path().join(name);
        std::fs::create_dir(&out).unwrap();
        let written = crate::run::export(&mut session, canvas, &targets, &out).unwrap();
        let kinds: Vec<_> = written.iter().map(|r| Path::new(r["path"].as_str().unwrap()).extension().unwrap().to_str().unwrap().to_owned()).collect();
        assert_eq!(kinds, files, "{name}: {written:?}");
    }
}
