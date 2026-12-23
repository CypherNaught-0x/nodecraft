use super::*;
use crate::commands::{Context, Effect, Phase};
use crate::{Session, import};
use nodecraft_catalog::Catalog;
use nodecraft_graph::{Canvas, CatalogEntry, Change, ItemKey, JobInput, Node, Port, Position, Project};
use nodecraft_types::{AssetRef, CanvasId, GenerationId, ItemId, NodeId, ParamValues, PortType, ProjectId, ProviderInstanceId};
use serde_json::{Value as Json, json};

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const CARD: NodeId = NodeId::from_bytes([2; 16]);
const RESULT: GenerationId = GenerationId::from_bytes([3; 16]);
const NEW: NodeId = NodeId::from_bytes([9; 16]);

fn catalog_text(steps_max: u32) -> String {
    format!(
        r##"[[model]]
id = "fixture.painter"
provider = "mock"
provider_model = "mock-image"
label = "Fixture painter"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = {{ type = "free" }}
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
[[model.modes]]
id = "edit"
output = "image"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}, {{ role = "image", modality = "image", min = 1, max = 8 }}]
[[model.params.params]]
name = "steps"
label = "Steps"
control = {{ type = "unsigned", min = "1", max = "{steps_max}" }}
default = {{ type = "unsigned", value = "20" }}
[[model.params.params]]
name = "seed"
label = "Seed"
control = {{ type = "seed" }}
[[model.params.params]]
name = "strength"
label = "Strength"
control = {{ type = "slider", min = 0.0, max = 1.0, step = 0.1 }}
default = {{ type = "number", value = 0.5 }}
[[model.params.params]]
name = "size"
label = "Size"
control = {{ type = "choice", options = [{{ value = "square", label = "Square" }}, {{ value = "wide", label = "Wide" }}] }}
default = {{ type = "text", value = "square" }}
[[model.params.params]]
name = "checkpoint"
label = "Checkpoint"
control = {{ type = "text", multiline = false, max_bytes = 512 }}
default = {{ type = "text", value = "base.safetensors" }}
[[model.params.params]]
name = "deployment"
label = "Deployment"
control = {{ type = "text", multiline = false, max_bytes = 512 }}
default = {{ type = "text", value = "" }}
"##
    )
}

pub(crate) fn catalog(steps_max: u32) -> GenerationCatalog {
    GenerationCatalog::new(crate::run_cmds::RunCatalog::new(Catalog::from_toml(&catalog_text(steps_max)).unwrap()).unwrap()).unwrap()
}

pub(crate) fn asset(bytes: &[u8], mime: &str) -> AssetRef {
    AssetRef { hash: Blake3::from_bytes(*blake3::hash(bytes).as_bytes()), mime: mime.parse().unwrap(), meta: Default::default() }
}
pub(crate) fn png(shade: u8) -> Vec<u8> {
    nodecraft_media::encode_png(2, 2, &[shade; 16], &Default::default()).unwrap()
}
pub(crate) fn jpeg() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    nodecraft_media::image::DynamicImage::new_rgb8(2, 2).write_to(&mut out, nodecraft_media::image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}
/// A WebP with `text` in its EXIF data, where ComfyUI puts its workflow.
fn webp(text: &str) -> Vec<u8> {
    let mut image = std::io::Cursor::new(Vec::new());
    nodecraft_media::image::DynamicImage::new_rgb8(2, 2).write_to(&mut image, nodecraft_media::image::ImageFormat::WebP).unwrap();
    let mut body = b"WEBPVP8X\x0a\0\0\0\x08\0\0\0\x01\0\0\x01\0\0".to_vec();
    body.extend_from_slice(&image.into_inner()[12..]);
    let text = format!("prompt:{text}{}", if text.len().is_multiple_of(2) { " " } else { "" });
    body.extend_from_slice(b"EXIF");
    body.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    [b"RIFF".as_slice(), &u32::try_from(body.len()).unwrap().to_le_bytes(), &body].concat()
}
fn text(value: &str) -> Value {
    Value::Text(value.into())
}

/// The settings a run of the fixture model records.
pub(crate) fn job(prompt: &str) -> JobSettings {
    JobSettings {
        provider: "mock".into(),
        instance: None,
        model: "mock-image".into(),
        catalog: Some(CatalogEntry {
            model: "fixture.painter".into(),
            version: catalog(50).version(nodecraft_nodes::generation::KIND, "fixture.painter").unwrap(),
        }),
        params: [
            ("steps".into(), Value::Unsigned(Unsigned(12))),
            ("seed".into(), Value::Unsigned(Unsigned(u64::MAX - 1))),
            ("strength".into(), Value::Number(nodecraft_types::Number::new(0.7).unwrap())),
            ("size".into(), text("wide")),
        ]
        .into(),
        inputs: vec![JobInput { role: "prompt".into(), value: text(prompt) }],
        item: None,
        billable_units: None,
        execution_ms: None,
        cut_short: false,
        drawn: None,
    }
}
fn result(output: Value, settings: Vec<JobSettings>) -> Generation {
    let mut result = Generation::new(RESULT, vec![output]);
    result.settings = settings;
    result
}
/// A project whose card holds `result`, on the fixture catalog.
fn session(result: Generation, files: &[&[u8]], catalog: GenerationCatalog) -> Session {
    let mut project = Project::new(ProjectId::from_bytes([4; 16]), "Recipes").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut node = Node::new(CARD, nodecraft_nodes::generation::KIND);
    node.title = "Take".into();
    node.outputs = vec![Port { name: "out".into(), port_type: PortType { modality: nodecraft_types::Modality::Image, many: false } }];
    node.active = Some(result.id);
    node.history.push(result);
    Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    let kinds = catalog.registry().unwrap();
    let mut resources = crate::commands::Resources::default();
    resources.insert(catalog.run_catalog());
    resources.insert(catalog);
    let mut session = Session::with_registries(project, crate::commands::Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
    for file in files {
        session.import_asset(file).unwrap();
    }
    session
}
fn preview(session: &mut Session) -> Json {
    session.dispatch("export.recipe_preview", &json!({"canvas": C, "id": CARD, "generation": RESULT})).unwrap()
}
fn save(session: &mut Session, path: &std::path::Path, extra: Json) -> Result<Json, Error> {
    let mut params = json!({"canvas": C, "id": CARD, "generation": RESULT, "path": path, "recipe": true});
    params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    session.dispatch("history.export", &params)
}
fn found(bytes: &[u8]) -> Option<Found> {
    find(&mut std::io::Cursor::new(bytes)).unwrap()
}
fn nodes(session: &Session) -> &BTreeMap<NodeId, Node> {
    session.document().canvases().get(&C).unwrap().nodes()
}

#[test]
fn a_png_keeps_its_recipe_and_the_preview_shows_exactly_what_it_keeps() {
    let image = png(10);
    let mut s = session(result(Value::Media(asset(&image, "image/png")), vec![job("a red fox")]), &[&image], catalog(50));
    let shown = preview(&mut s);
    assert_eq!((&shown["stored"], &shown["left_out"], &shown["reason"]), (&json!("in_image"), &json!([]), &Json::Null));
    let expected = json!({"nodecraft_recipe": 1, "app": crate::build_info::VERSION, "jobs": [{
        "kind": "generation.image", "provider": "mock", "model": "fixture.painter", "provider_model": "mock-image",
        "catalog_version": job("").catalog.unwrap().version,
        "params": {"seed": u64::MAX - 1, "size": "wide", "steps": 12, "strength": 0.7},
        "inputs": [{"role": "prompt", "text": "a red fox"}]}]});
    assert_eq!(shown["recipe"], expected);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fox.png");
    let revision = s.revision();
    let saved = save(&mut s, &path, json!({})).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(saved, json!({"bytes": bytes.len(), "recipe": {"state": "embedded"}}));
    assert_eq!(s.revision(), revision, "exporting changes nothing in the project");
    let Some(Found::Recipe(_, text)) = found(&bytes) else { panic!("a recipe") };
    assert_eq!(serde_json::from_str::<Json>(&text).unwrap(), expected);
    assert_eq!(shown["bytes"], text.len());
    // The picture is the same one.
    let decode = |bytes: &[u8]| nodecraft_media::decode_image(bytes, &Default::default()).unwrap().1.to_rgba8().into_raw();
    assert_eq!(decode(&bytes), decode(&image));

    // Without the choice the file is the stored one, byte for byte.
    let plain = dir.path().join("plain.png");
    let saved = s.dispatch("history.export", &json!({"canvas": C, "id": CARD, "generation": RESULT, "path": plain})).unwrap();
    assert_eq!(saved, json!({"bytes": image.len()}));
    assert_eq!(std::fs::read(&plain).unwrap(), image);
}

/// Everything a result records that isn't on the list stays out, whatever it holds.
#[test]
fn only_listed_fields_reach_a_recipe() {
    let secret = "CANARY";
    let image = png(10);
    let mut taken = job(&format!("a fox at https://{secret}.example/x and /Users/{secret}/fox.png by {secret}@example.com"));
    taken.instance = Some(ProviderInstanceId::from_bytes([7; 16]));
    taken.params.extend(ParamValues::from([
        ("deployment".into(), text(secret)),
        ("checkpoint".into(), text(&format!("/models/{secret}/x.safetensors"))),
        ("api_key".into(), text(secret)),
        ("voice".into(), text(secret)),
        ("size".into(), text(secret)),
        ("strength".into(), Value::List(vec![text(secret)])),
        ("steps".into(), Value::Media(asset(b"x", "image/png"))),
    ]));
    taken.inputs.extend([
        JobInput { role: "account".into(), value: text(secret) },
        JobInput { role: "image".into(), value: Value::List(vec![text(secret)]) },
        JobInput { role: "image".into(), value: Value::Media(asset(b"cat", "image/png")) },
    ]);
    let built = build("generation.image", &result(Value::Media(asset(&image, "image/png")), vec![taken]), None, Some(&catalog(50))).unwrap();
    assert!(!built.text.contains(secret), "{}", built.text);
    assert!(!built.text.contains(&ProviderInstanceId::from_bytes([7; 16]).to_string()));
    let recipe: Json = serde_json::from_str(&built.text).unwrap();
    assert_eq!(recipe["jobs"][0]["params"], json!({"seed": u64::MAX - 1, "checkpoint": "[removed]"}));
    assert_eq!(recipe["jobs"][0]["inputs"][0]["text"], "a fox at [removed] and [removed] by [removed]");
    assert_eq!(recipe["jobs"][0]["inputs"][1], json!({"role": "image", "blake3": asset(b"cat", "image/png").hash, "type": "image/png"}));
    let said = built.left_out.join("; ");
    for words in ["which account or server", "Deployment", "api_key", "Size", "an input", "in the prompt", "“Checkpoint”"] {
        assert!(said.contains(words), "{words}: {said}");
    }
    assert!(!said.contains(secret), "{said}");
}

#[test]
fn a_result_without_settings_says_so_and_is_still_exported() {
    let image = png(10);
    let mut s = session(result(Value::Media(asset(&image, "image/png")), Vec::new()), &[&image], catalog(50));
    let shown = preview(&mut s);
    assert_eq!(shown["recipe"], Json::Null);
    assert!(shown["reason"].as_str().unwrap().contains("no settings were recorded"));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fox.png");
    let saved = save(&mut s, &path, json!({})).unwrap();
    assert_eq!(saved["recipe"]["state"], "not_recorded");
    assert_eq!(std::fs::read(&path).unwrap(), image);

    // A result recorded before the catalog version was kept has a recipe without one; a model
    // the catalog doesn't have, and an imported workflow, have none.
    let of = |job: JobSettings| build("generation.image", &result(text(""), vec![job]), None, Some(&catalog(50)));
    let old = of(JobSettings { catalog: None, ..job("x") }).unwrap();
    assert!(old.text.contains("\"fixture.painter\"") && !old.text.contains("catalog_version"));
    let unknown = of(JobSettings { catalog: None, model: "arn:aws:123456789012".into(), ..job("x") }).unwrap_err();
    assert!(unknown.contains("isn't in the catalog"), "{unknown}");
    let mut workflow = job("x");
    workflow.inputs.push(JobInput { role: comfy_workflow::WORKFLOW_ROLE.into(), value: text("{}") });
    assert!(of(workflow).unwrap_err().contains("ComfyUI workflow"));
    // A prompt too long to carry is said, not cut.
    assert!(of(job(&"word ".repeat(20_000))).unwrap_err().contains("64 KiB"));
}

#[test]
fn a_batch_item_keeps_only_its_own_call() {
    let (first, second) = (png(10), png(200));
    let mut taken = result(
        Value::List(vec![Value::Media(asset(&first, "image/png")), Value::Media(asset(&second, "image/png"))]),
        vec![JobSettings { item: Some(0), ..job("first") }, JobSettings { item: Some(1), ..job("second") }],
    );
    taken.items = (1..=2).map(|i| vec![ItemKey { batch: CARD, item: ItemId::from_bytes([i; 16]) }]).collect();
    let mut s = session(taken, &[&first, &second], catalog(50));
    let shown = s.dispatch("export.recipe_preview", &json!({"canvas": C, "id": CARD, "generation": RESULT, "item": 1})).unwrap();
    assert_eq!(shown["recipe"]["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(shown["recipe"]["jobs"][0]["inputs"][0]["text"], "second");

    // The folder saves pick the same call for the same item.
    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().unwrap();
        let host = crate::local_export::ExportHost::authorize(dir.path()).unwrap();
        let sources = json!([{"node": CARD, "port": "out", "item": 0}, {"node": CARD, "port": "out", "item": 1}]);
        let params = json!({"canvas": C, "sources": sources, "destination": dir.path(), "template": "{index}", "recipe": true});
        let plan = crate::local_export::dispatch_with_host(&mut s, &host, "export.local_plan", &params).unwrap();
        assert_eq!(plan["entries"][1]["recipe"], true);
        let done = crate::local_export::dispatch_with_host(&mut s, &host, "export.local_run", &params).unwrap();
        for (index, prompt) in ["first", "second"].iter().enumerate() {
            let entry = &done["entries"][index];
            assert_eq!(entry["recipe"], json!({"state": "embedded"}), "{done}");
            let bytes = std::fs::read(dir.path().join(entry["file"].as_str().unwrap())).unwrap();
            assert_eq!(entry["bytes"], bytes.len());
            let Some(Found::Recipe(_, text)) = found(&bytes) else { panic!("a recipe") };
            assert!(text.contains(prompt), "{text}");
        }
    }
}

#[test]
fn another_image_gets_a_file_beside_it_that_replaces_only_a_recipe() {
    let image = jpeg();
    let mut s = session(result(Value::Media(asset(&image, "image/jpeg")), vec![job("a red fox")]), &[&image], catalog(50));
    assert_eq!(preview(&mut s)["stored"], "beside_image");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fox.jpg");
    let beside = dir.path().join("fox.jpg.recipe.json");
    let saved = save(&mut s, &path, json!({})).unwrap();
    assert_eq!(saved["recipe"], json!({"state": "sidecar", "file": "fox.jpg.recipe.json"}));
    assert_eq!(std::fs::read(&path).unwrap(), image, "the image itself is untouched");
    assert!(is_recipe(&std::fs::read_to_string(&beside).unwrap()));

    // Replacing the image replaces its recipe, but never a file that isn't one.
    std::fs::write(&beside, "{\"nodecraft_recipe\": 1}").unwrap();
    assert_eq!(save(&mut s, &path, json!({"overwrite": true})).unwrap()["recipe"]["state"], "sidecar");
    assert!(parse(&std::fs::read_to_string(&beside).unwrap()).is_ok());
    for mine in ["my notes", "{\"recipe\": \"soup\"}"] {
        std::fs::write(&beside, mine).unwrap();
        let saved = save(&mut s, &path, json!({"overwrite": true})).unwrap();
        assert_eq!(saved["recipe"]["state"], "not_saved");
        assert!(saved["recipe"]["reason"].as_str().unwrap().contains("already there"), "{saved}");
        assert_eq!(std::fs::read_to_string(&beside).unwrap(), mine);
        assert_eq!(std::fs::read(&path).unwrap(), image);
    }
}

#[cfg(unix)]
#[test]
fn folder_saves_put_recipes_beside_other_images_and_keep_what_is_there() {
    let image = jpeg();
    let mut s = session(result(Value::Media(asset(&image, "image/jpeg")), vec![job("a red fox")]), &[&image], catalog(50));
    let dir = tempfile::tempdir().unwrap();
    let host = crate::local_export::ExportHost::authorize(dir.path()).unwrap();
    let run = |s: &mut Session, collision: &str| {
        let params = json!({"canvas": C, "sources": [{"node": CARD, "port": "out"}], "destination": dir.path(), "template": "fox", "on_collision": collision, "recipe": true});
        crate::local_export::dispatch_with_host(s, &host, "export.local_run", &params).unwrap()["entries"][0].clone()
    };
    let first = run(&mut s, "skip");
    assert_eq!(first["recipe"]["state"], "sidecar", "{first}");
    let beside = dir.path().join(first["recipe"]["file"].as_str().unwrap());
    assert!(is_recipe(&std::fs::read_to_string(&beside).unwrap()));
    assert_eq!(run(&mut s, "overwrite")["recipe"]["state"], "sidecar", "its own recipe is replaced with the image");
    std::fs::write(&beside, "my notes").unwrap();
    let kept = run(&mut s, "overwrite");
    assert_eq!((kept["state"].as_str(), kept["recipe"]["state"].as_str()), (Some("written"), Some("not_saved")), "{kept}");
    assert_eq!(std::fs::read_to_string(&beside).unwrap(), "my notes");
    // A link planted under the recipe's name is never followed.
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("target.json");
    std::fs::write(&target, "{\"nodecraft_recipe\": 1}").unwrap();
    std::fs::remove_file(&beside).unwrap();
    std::os::unix::fs::symlink(&target, &beside).unwrap();
    assert_eq!(run(&mut s, "overwrite")["recipe"]["state"], "not_saved");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"nodecraft_recipe\": 1}");
}

#[test]
fn hostile_recipes_are_refused() {
    let good = build("generation.image", &result(text(""), vec![job("x")]), None, Some(&catalog(50))).unwrap();
    assert_eq!(parse(&good.text).unwrap(), good.recipe);
    let edit = |change: &dyn Fn(&mut Json)| {
        let mut recipe: Json = serde_json::from_str(&good.text).unwrap();
        change(&mut recipe);
        parse(&recipe.to_string())
    };
    // Fields this version doesn't know are ignored, never kept.
    let extra = edit(&|r| r["jobs"][0]["later"] = json!({"a": [1]})).unwrap();
    assert_eq!(extra, good.recipe);
    assert_eq!(edit(&|r| r["nodecraft_recipe"] = json!(2)).unwrap_err().kind, ErrorKind::Unsupported);
    for change in [
        (&|r: &mut Json| r["jobs"] = json!([])) as &dyn Fn(&mut Json),
        &|r| r["jobs"] = Json::Array(vec![r["jobs"][0].clone(); MAX_JOBS + 1]),
        &|r| r["nodecraft_recipe"] = json!("1"),
        &|r| r["app"] = json!("a\u{7}b"),
        &|r| r["jobs"][0]["model"] = json!("x".repeat(MAX_NAME + 1)),
        &|r| r["jobs"][0]["provider"] = json!(""),
        &|r| r["jobs"][0]["params"]["seed"] = json!([1]),
        &|r| r["jobs"][0]["params"]["seed"] = json!({"a": 1}),
        &|r| r["jobs"][0]["inputs"][0] = json!({"role": "image"}),
        &|r| r["jobs"][0]["inputs"][0] = json!({"role": "image", "blake3": "zz", "type": "image/png"}),
        &|r| r["jobs"][0]["inputs"][0] = json!({"role": "image", "blake3": "0b".repeat(32), "type": "not a type"}),
        &|r| r["jobs"][0]["inputs"] = json!(vec![json!({"role": "prompt", "text": "x"}); MAX_INPUTS + 1]),
    ] {
        assert!(edit(change).is_err());
    }
    let deep = format!("{{\"nodecraft_recipe\":1,\"x\":{}{}}}", "[".repeat(30_000), "]".repeat(30_000));
    for bad in ["", "{}", "[]", "null", "{\"nodecraft_recipe\":1}", deep.as_str(), &"x".repeat(MAX_BYTES + 1)] {
        assert!(parse(bad).is_err());
    }
    // Every cut and every changed byte is an answer.
    for at in 0..good.text.len() {
        let _ = parse(&good.text[..at]);
        let mut bytes = good.text.clone().into_bytes();
        bytes[at] ^= 0x11;
        if let Ok(text) = String::from_utf8(bytes) {
            let _ = parse(&text);
        }
    }
}

#[test]
fn a_recipe_comes_back_as_one_undoable_card_wired_to_the_file_it_used() {
    let (image, reference) = (png(10), png(99));
    let mut taken = job("a red fox");
    taken.inputs.push(JobInput { role: "image".into(), value: Value::Media(asset(&reference, "image/png")) });
    let recipe = build("generation.image", &result(text(""), vec![taken]), None, Some(&catalog(50))).unwrap().text;

    // A project that has the reference, as a dropped picture.
    let mut s = session(result(Value::Media(asset(&image, "image/png")), Vec::new()), &[&image], catalog(50));
    let source = NodeId::from_bytes([5; 16]);
    import::import_files(&mut s, C, Position { x: 0.0, y: 0.0 }, 300.0, &[import::Incoming { name: "ref.png", bytes: &reference }], &[source]).unwrap();
    let before = s.document().clone();
    let request = json!({"canvas": C, "id": NEW, "at": {"x": 100, "y": 50}, "recipe": recipe});
    let done = s.dispatch("recipe.rebuild", &request).unwrap();
    assert_eq!(done["placed"], json!([{"id": NEW, "kind": "generation.image", "model": "fixture.painter"}]));
    assert_eq!(done["notes"], json!([]));
    let canvas = s.document().canvases().get(&C).unwrap();
    let card = canvas.nodes().get(&NEW).unwrap();
    assert_eq!(card.params.get("prompt"), Some(&text("a red fox")));
    for (name, value) in job("").params {
        assert_eq!(card.params.get(&name), Some(&value), "{name}");
    }
    assert!(card.history.is_empty(), "nothing ran");
    assert_eq!(canvas.edges().len(), 1);
    let edge = canvas.edges().values().next().unwrap().clone();
    assert_eq!((edge.to.node, edge.to.port.as_str()), (NEW, "image"));
    assert_eq!(
        canvas.nodes().get(&edge.from.node).unwrap().params.get("asset").and_then(|v| if let Value::Media(a) = v { Some(a.hash) } else { None }),
        Some(asset(&reference, "image/png").hash)
    );
    assert_eq!(done["sources"], json!([edge.from.node]));
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before, "one undo step");
    // The same request makes the same cards.
    s.dispatch("recipe.rebuild", &request).unwrap();
    assert!(s.document().canvases().get(&C).unwrap().edges().contains_key(&edge.id));
    assert_eq!(s.dispatch("recipe.rebuild", &request).unwrap_err().kind, ErrorKind::Conflict);
}

#[test]
fn a_rebuild_says_what_it_could_not_restore() {
    let mut taken = job("a red fox");
    taken.params.insert("steps".into(), Value::Unsigned(Unsigned(40)));
    taken.inputs.push(JobInput { role: "image".into(), value: Value::Media(asset(b"gone", "image/png")) });
    let built = build("generation.image", &result(text(""), vec![taken]), None, Some(&catalog(50))).unwrap().text;
    // The model has since lowered its limit, and one call names a model this catalog never had.
    let mut recipe: Json = serde_json::from_str(&built).unwrap();
    let mut other = recipe["jobs"][0].clone();
    other["model"] = json!("nowhere.else");
    other["provider_model"] = json!("else");
    recipe["jobs"][0]["params"]["brightness"] = json!(3);
    recipe["jobs"].as_array_mut().unwrap().push(other.clone());
    let image = png(1);
    let mut s = session(result(Value::Media(asset(&image, "image/png")), Vec::new()), &[&image], catalog(30));
    let request = |recipe: &Json| json!({"canvas": C, "id": NEW, "at": {"x": 0, "y": 0}, "recipe": recipe.to_string()});
    let done = s.dispatch("recipe.rebuild", &request(&recipe)).unwrap();
    assert_eq!(done["placed"].as_array().unwrap().len(), 1);
    let notes = done["notes"].to_string();
    for words in ["has changed since", "“Steps”", "“brightness”", "“image”", "nowhere.else"] {
        assert!(notes.contains(words), "{words}: {notes}");
    }
    let card = nodes(&s).get(&NEW).unwrap();
    assert_eq!(card.params.get("size"), Some(&text("wide")), "the settings that fit stay");
    assert_eq!(card.params.get("steps"), Some(&Value::Unsigned(Unsigned(20))), "the one that doesn't is at its default");

    recipe["jobs"] = json!([other]);
    let refused = s
        .dispatch("recipe.rebuild", &json!({"canvas": C, "id": NodeId::from_bytes([8; 16]), "at": {"x": 0, "y": 0}, "recipe": recipe.to_string()}))
        .unwrap_err();
    assert!(refused.message.contains("nowhere.else"), "{}", refused.message);
    for bad in [
        json!({}),
        json!({"recipe": "{}", "asset": asset(&image, "image/png").hash}),
        json!({"asset": asset(&image, "image/png").hash}),
        json!({"asset": asset(b"gone", "image/png").hash}),
    ] {
        let mut params = json!({"canvas": C, "id": NodeId::from_bytes([8; 16]), "at": {"x": 0, "y": 0}});
        params.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        assert!(s.dispatch("recipe.rebuild", &params).is_err());
    }
}

const WORKFLOW: &str =
    r#"{"1": {"class_type": "CLIPTextEncode", "inputs": {"text": "a red fox"}}, "2": {"class_type": "SaveImage", "inputs": {"images": ["1", 0]}}}"#;

/// `image` with `text` stored under `keyword`, as ComfyUI's own save node writes it.
fn with_text(image: &[u8], keyword: &str, text: &str) -> Vec<u8> {
    use std::io::Write;
    let mut out = nodecraft_media::PngTextWriter::new(Vec::new(), keyword, text).unwrap();
    out.write_all(image).unwrap();
    out.finish().unwrap().0
}

#[test]
fn a_dropped_png_offers_its_recipe_or_its_comfyui_workflow() {
    let recipe = build("generation.image", &result(text(""), vec![job("a red fox")]), None, Some(&catalog(50))).unwrap().text;
    let plain = png(1);
    let made = with_text(&png(2), KEYWORD, &recipe);
    let comfy = with_text(&png(3), "prompt", WORKFLOW);
    let both = with_text(&with_text(&png(4), KEYWORD, &recipe), "prompt", WORKFLOW);
    let damaged = with_text(&png(5), KEYWORD, "{\"nodecraft_recipe\": 1}");
    let elsewhere = with_text(&png(6), "prompt", "a red fox, 35mm");
    let bare = with_text(&png(7), "prompt", "{\"a\": NaN}");
    let drawn = with_text(&bare, "workflow", r#"{"nodes": [], "links": [], "version": 0.4}"#);
    let files = [
        ("plain.png", plain.as_slice()),
        ("made.png", &made),
        ("comfy.png", &comfy),
        ("both.png", &both),
        ("damaged.png", &damaged),
        ("elsewhere.png", &elsewhere),
        ("drawn.png", &drawn),
        ("fox.jpg.recipe.json", recipe.as_bytes()),
        ("future.recipe.json", b"{\"nodecraft_recipe\": 7}"),
    ];
    let mut s = session(result(Value::Media(asset(&plain, "image/png")), Vec::new()), &[&plain], catalog(50));
    let incoming: Vec<_> = files.iter().map(|(name, bytes)| import::Incoming { name, bytes }).collect();
    let ids: Vec<_> = (0..files.len()).map(|i| NodeId::from_bytes([u8::try_from(40 + i).unwrap(); 16])).collect();
    let imported = import::import_files(&mut s, C, Position { x: 0.0, y: 0.0 }, 300.0, &incoming, &ids).unwrap();
    assert_eq!(imported.skipped, []);
    assert_eq!(imported.nodes.len(), 7, "every picture is still added, and a recipe file isn't a card");
    let offers: Vec<_> = imported.offers.iter().map(|offer| (offer.name.as_str(), offer.node, &offer.what)).collect();
    let offered = Ok(Rebuildable::Recipe { text: recipe.clone(), models: vec!["fixture.painter".into()], calls: 1, sources: 0 });
    assert_eq!(offers[0], ("made.png", Some(ids[1]), &offered));
    assert_eq!(offers[1], ("comfy.png", Some(ids[2]), &Ok(Rebuildable::Workflow(WORKFLOW.into()))));
    assert_eq!(offers[2], ("both.png", Some(ids[3]), &offered));
    assert!(matches!(offers[3], ("damaged.png", Some(_), Err(why)) if why.contains("damaged")));
    assert!(matches!(offers[4], ("drawn.png", Some(_), Ok(Rebuildable::Workflow(_)))));
    assert_eq!(offers[5], ("fox.jpg.recipe.json", None, &offered));
    assert!(matches!(offers[6], ("future.recipe.json", None, Err(why)) if why.contains("newer")));
    assert_eq!(offers.len(), 7);

    // The same through the commands, from the stored picture.
    let read = |s: &mut Session, bytes: &[u8]| s.dispatch("recipe.read", &json!({"asset": asset(bytes, "image/png").hash}));
    assert_eq!(read(&mut s, &plain).unwrap(), json!({"found": null}));
    assert_eq!(read(&mut s, &made).unwrap()["recipe"]["jobs"][0]["model"], "fixture.painter");
    assert_eq!(read(&mut s, &comfy).unwrap()["found"], "comfyui_workflow");
    assert!(read(&mut s, &damaged).is_err());
    let rebuild = |bytes: &[u8]| json!({"canvas": C, "id": NEW, "at": {"x": 0, "y": 0}, "asset": asset(bytes, "image/png").hash});
    let unread = s.dispatch("recipe.rebuild", &rebuild(&comfy)).unwrap_err();
    assert!(unread.message.contains("comfy.nodes.refresh"), "{}", unread.message);
    let info = br#"{"CLIPTextEncode": {"input": {"required": {"text": ["STRING", {"multiline": true}]}}, "output": ["IMAGE"]},
        "SaveImage": {"input": {"required": {"images": ["IMAGE", {}]}}, "output": [], "output_node": true}}"#;
    let nodes_read = nodecraft_comfy::NodeCatalog::parse(info).unwrap().0;
    crate::comfy_workflow_cmds::finish(&mut s, 1, Ok(std::sync::Arc::new(nodes_read).into()));
    let done = s.dispatch("recipe.rebuild", &rebuild(&comfy)).unwrap();
    assert_eq!(done["placed"][0]["kind"], comfy_workflow::ID);
    assert_eq!(nodes(&s).get(&NEW).unwrap().kind, comfy_workflow::ID);
    s.dispatch("edit.undo", &json!({})).unwrap();
    s.dispatch("recipe.rebuild", &rebuild(&made)).unwrap();
    assert_eq!(nodes(&s).get(&NEW).unwrap().kind, "generation.image");
}

/// ComfyUI writes a bare `NaN` for a node that always runs again, which isn't JSON.
#[test]
fn a_comfyui_workflow_with_numbers_json_has_no_word_for_is_still_found() {
    let written = r#"{"1": {"class_type": "CLIPTextEncode", "inputs": {"text": "a \"NaN\" sign, -Infinity\\"}, "is_changed": [NaN, -Infinity,Infinity]},
        "2": {"class_type": "SaveImage", "inputs": {"images": ["1", 0]}}}"#;
    let Some(Found::Workflow(text)) = found(&with_text(&png(3), "prompt", written)) else { panic!("a workflow") };
    let read: Json = serde_json::from_str(&text).unwrap();
    assert_eq!(read["1"]["inputs"]["text"], "a \"NaN\" sign, -Infinity\\", "quoted text is left alone");
    assert_eq!(read["1"]["is_changed"], json!([null, null, null]));
    let info = br#"{"CLIPTextEncode": {"input": {"required": {"text": ["STRING", {}]}}, "output": ["IMAGE"]},
        "SaveImage": {"input": {"required": {"images": ["IMAGE", {}]}}, "output": [], "output_node": true}}"#;
    let mut s = session(result(Value::Media(asset(&png(1), "image/png")), Vec::new()), &[&png(1)], catalog(50));
    crate::comfy_workflow_cmds::finish(&mut s, 1, Ok(std::sync::Arc::new(nodecraft_comfy::NodeCatalog::parse(info).unwrap().0).into()));
    s.dispatch("comfy.workflow.import", &json!({"canvas": C, "id": NEW, "pos": {"x": 0, "y": 0}, "workflow": text})).unwrap();
    assert_eq!(nodes(&s).get(&NEW).unwrap().kind, comfy_workflow::ID);
    for odd in ["NaN", "\"NaN", "gr\u{f6}\u{df}e NaN\u{1f600}Infinity-", "\\\"NaN"] {
        let _ = json_numbers(odd);
    }
}

/// The preview must not call an image clean when another program's text goes along with it, also
/// when that text is of no use to NodeCraft or stands behind a recipe.
#[test]
fn the_preview_says_what_the_stored_file_already_holds() {
    let recipe = build("generation.image", &result(text(""), vec![job("a red fox")]), None, Some(&catalog(50))).unwrap().text;
    let padded = |bytes: usize| WORKFLOW.replace("a red fox", &"x".repeat(bytes));
    for (image, settings, already) in [
        (png(10), vec![job("a red fox")], json!([])),
        (with_text(&png(11), "prompt", WORKFLOW), vec![job("a red fox")], json!(["comfyui_workflow"])),
        (with_text(&png(12), "prompt", WORKFLOW), Vec::new(), json!(["comfyui_workflow"])),
        (with_text(&png(13), KEYWORD, &recipe), Vec::new(), json!(["recipe"])),
        (with_text(&png(14), KEYWORD, "{\"nodecraft_recipe\": 7}"), Vec::new(), json!(["recipe"])),
        (with_text(&with_text(&png(15), KEYWORD, &recipe), "prompt", WORKFLOW), Vec::new(), json!(["recipe", "comfyui_workflow"])),
        // Too large to rebuild, and too large to read.
        (with_text(&png(16), "prompt", &padded(import::MAX_DROP_TEXT_BYTES + 1)), Vec::new(), json!(["comfyui_workflow"])),
        (with_text(&png(17), "prompt", &padded(import::MAX_DROP_TEXT_BYTES * 2 + 1)), Vec::new(), json!(["text"])),
        (with_text(&png(18), "prompt", "a red fox, 35mm"), Vec::new(), json!(["text"])),
        (with_text(&png(19), "parameters", "a red fox, Steps: 20"), Vec::new(), json!(["text"])),
        (png(20)[..40].to_vec(), Vec::new(), json!(["unread"])),
        // Never passed off as clean: another format isn't looked into.
        (jpeg(), vec![job("a red fox")], json!(["unchecked"])),
        (webp(WORKFLOW), Vec::new(), json!(["unchecked"])),
    ] {
        let none = settings.is_empty();
        let mime = nodecraft_media::image::guess_format(&image).unwrap().to_mime_type();
        let mut s = session(result(Value::Media(asset(&image, mime)), settings), &[&image], catalog(50));
        let shown = preview(&mut s);
        assert_eq!((&shown["already"], shown["recipe"].is_null()), (&already, none));
        // It is true: the export keeps the file as it is.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fox.png");
        s.dispatch("history.export", &json!({"canvas": C, "id": CARD, "generation": RESULT, "path": path})).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), image);
    }
}

/// A recipe file describes the image it stands beside. Replacing that image without a new recipe
/// file takes the old one away; it never touches a file that isn't a recipe.
#[test]
fn replacing_an_image_never_leaves_the_old_ones_recipe_beside_it() {
    let (image, picture) = (jpeg(), png(10));
    let old = build("generation.image", &result(text(""), vec![job("the old one")]), None, Some(&catalog(50))).unwrap().text;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fox.jpg");
    let beside = dir.path().join("fox.jpg.recipe.json");
    for (bytes, mime, settings, recipe, state) in [
        (&image, "image/jpeg", vec![job("new")], false, Json::Null),
        (&image, "image/jpeg", Vec::new(), true, json!("not_recorded")),
        (&picture, "image/png", vec![job("new")], true, json!("embedded")),
    ] {
        let mut s = session(result(Value::Media(asset(bytes, mime)), settings), &[bytes], catalog(50));
        let mut run = |extra: Json| save(&mut s, &path, extra).unwrap();
        std::fs::write(&path, "the old image").unwrap();
        std::fs::write(&beside, &old).unwrap();
        let saved = run(json!({"overwrite": true, "recipe": recipe}));
        assert_eq!((&saved["old_recipe"], &saved["recipe"]["state"]), (&json!("removed"), &state), "{saved}");
        assert!(!beside.exists());
        // Nothing there, and nothing of ours there.
        assert_eq!(run(json!({"overwrite": true, "recipe": recipe}))["old_recipe"], Json::Null);
        std::fs::write(&beside, "my notes").unwrap();
        assert_eq!(run(json!({"overwrite": true, "recipe": recipe}))["old_recipe"], Json::Null);
        assert_eq!(std::fs::read_to_string(&beside).unwrap(), "my notes");
        std::fs::remove_file(&path).unwrap();
        // Where no image is replaced nothing is removed, also when replacing one was allowed: the
        // file may belong to a picture that was moved. It is said, as it isn't this image's.
        std::fs::write(&beside, &old).unwrap();
        for overwrite in [false, true] {
            assert_eq!(run(json!({"recipe": recipe, "overwrite": overwrite}))["old_recipe"], "left");
            assert_eq!(std::fs::read_to_string(&beside).unwrap(), old);
            std::fs::remove_file(&path).unwrap();
        }
    }
}

/// A recipe file whose image was moved away isn't replaced by another image's either.
#[test]
fn a_recipe_file_without_its_image_is_left_for_the_person() {
    let image = jpeg();
    let old = build("generation.image", &result(text(""), vec![job("the moved one")]), None, Some(&catalog(50))).unwrap().text;
    let mut s = session(result(Value::Media(asset(&image, "image/jpeg")), vec![job("new")]), &[&image], catalog(50));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fox.jpg");
    let beside = dir.path().join("fox.jpg.recipe.json");
    std::fs::write(&beside, &old).unwrap();
    let saved = save(&mut s, &path, json!({"overwrite": true})).unwrap();
    assert_eq!((&saved["recipe"]["state"], &saved["old_recipe"]), (&json!("not_saved"), &json!("left")), "{saved}");
    assert_eq!(std::fs::read_to_string(&beside).unwrap(), old);
    // This image's own recipe, left from an earlier save, is right as it is.
    std::fs::remove_file(&beside).unwrap();
    save(&mut s, &path, json!({"overwrite": true})).unwrap();
    std::fs::remove_file(&path).unwrap();
    let saved = save(&mut s, &path, json!({})).unwrap();
    assert_eq!((&saved["recipe"]["state"], &saved["old_recipe"]), (&json!("sidecar"), &Json::Null), "{saved}");
}

#[cfg(unix)]
#[test]
fn a_folder_save_that_replaces_an_image_takes_its_old_recipe_away() {
    let image = jpeg();
    let dir = tempfile::tempdir().unwrap();
    let host = crate::local_export::ExportHost::authorize(dir.path()).unwrap();
    let run = |s: &mut Session, recipe: bool| {
        let params = json!({"canvas": C, "sources": [{"node": CARD, "port": "out"}], "destination": dir.path(), "template": "fox", "on_collision": "overwrite", "recipe": recipe});
        crate::local_export::dispatch_with_host(s, &host, "export.local_run", &params).unwrap()["entries"][0].clone()
    };
    let mut s = session(result(Value::Media(asset(&image, "image/jpeg")), vec![job("a red fox")]), &[&image], catalog(50));
    let first = run(&mut s, true);
    assert_eq!((&first["recipe"]["state"], &first["old_recipe"]), (&json!("sidecar"), &Json::Null));
    let beside = dir.path().join(first["recipe"]["file"].as_str().unwrap());
    let old = std::fs::read(&beside).unwrap();
    assert_eq!(run(&mut s, false)["old_recipe"], "removed", "the switch is off");
    assert!(!beside.exists());

    std::fs::write(&beside, &old).unwrap();
    let mut unrecorded = session(result(Value::Media(asset(&image, "image/jpeg")), Vec::new()), &[&image], catalog(50));
    let done = run(&mut unrecorded, true);
    assert_eq!((&done["recipe"]["state"], &done["old_recipe"]), (&json!("not_recorded"), &json!("removed")));
    assert!(!beside.exists());

    // Its image was moved: nothing is replaced, so the recipe stays and is reported.
    std::fs::write(&beside, &old).unwrap();
    std::fs::remove_file(dir.path().join("fox.jpg")).unwrap();
    assert_eq!(run(&mut s, false)["old_recipe"], "left");
    std::fs::remove_file(dir.path().join("fox.jpg")).unwrap();
    let done = run(&mut unrecorded, true);
    assert_eq!((&done["recipe"]["state"], &done["old_recipe"]), (&json!("not_recorded"), &json!("left")));
    assert_eq!(std::fs::read(&beside).unwrap(), old);
    std::fs::remove_file(&beside).unwrap();

    // A link under the name stays, and so does what it points to.
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("target.json");
    std::fs::write(&target, &old).unwrap();
    std::os::unix::fs::symlink(&target, &beside).unwrap();
    assert_eq!(run(&mut s, false)["old_recipe"], Json::Null);
    assert!(beside.symlink_metadata().is_ok() && target.exists());
}

/// The recipe file's name is longer than its image's, which has its own limit.
#[cfg(unix)]
#[test]
fn the_longest_file_name_still_gets_its_recipe_file() {
    let image = jpeg();
    let mut s = session(result(Value::Media(asset(&image, "image/jpeg")), vec![job("a red fox")]), &[&image], catalog(50));
    let dir = tempfile::tempdir().unwrap();
    let host = crate::local_export::ExportHost::authorize(dir.path()).unwrap();
    let longest = nodecraft_format::export::MAX_NAME_BYTES - ".jpg".len();
    let params = json!({"canvas": C, "sources": [{"node": CARD, "port": "out"}], "destination": dir.path(), "template": "f".repeat(longest), "recipe": true});
    let done = crate::local_export::dispatch_with_host(&mut s, &host, "export.local_run", &params).unwrap()["entries"][0].clone();
    assert_eq!(done["file"].as_str().unwrap().len(), nodecraft_format::export::MAX_NAME_BYTES, "{done}");
    assert_eq!(done["recipe"]["state"], "sidecar", "{done}");
    assert!(dir.path().join(done["recipe"]["file"].as_str().unwrap()).exists());
}

/// Files past the most one drop offers are said, not lost without a word.
#[test]
fn a_drop_of_many_recipes_says_which_it_does_not_offer() {
    let recipe = build("generation.image", &result(text(""), vec![job("a red fox")]), None, Some(&catalog(50))).unwrap().text;
    let pictures: Vec<_> = (0..u8::try_from(import::MAX_OFFERS).unwrap() + 2).map(|n| with_text(&png(n), KEYWORD, &recipe)).collect();
    let mut files: Vec<_> = pictures.iter().map(|bytes| import::Incoming { name: "made.png", bytes }).collect();
    files.push(import::Incoming { name: "last.recipe.json", bytes: recipe.as_bytes() });
    let ids: Vec<_> = (0..files.len()).map(|i| NodeId::from_bytes([u8::try_from(40 + i).unwrap(); 16])).collect();
    let first = png(200);
    let mut s = session(result(Value::Media(asset(&first, "image/png")), Vec::new()), &[&first], catalog(50));
    let imported = import::import_files(&mut s, C, Position { x: 0.0, y: 0.0 }, 300.0, &files, &ids).unwrap();
    assert_eq!((imported.nodes.len(), imported.offers.len(), imported.unoffered), (pictures.len(), import::MAX_OFFERS, 2));
    assert!(matches!(imported.skipped.as_slice(), [(name, why)] if name == "last.recipe.json" && why.contains("at most 8 recipes")), "{:?}", imported.skipped);
}

/// What a person agrees to when an agent asks: the cards a rebuild adds, that an export tells how
/// the image was made, and that a replaced image's recipe file goes.
#[test]
fn an_agents_step_says_what_it_does_with_recipes() {
    use crate::impact::Impact;
    let image = png(3);
    let made = |prompt: &str| session(result(Value::Media(asset(&image, "image/png")), vec![job(prompt)]), &[&image], catalog(50));
    let s = made("a red fox");
    let effects = |s: &Session, id: &str, params: &Json| match s.impact(id, params).unwrap() {
        Impact::Edit(effects) | Impact::Host(effects) => effects,
        other => panic!("{id}: {other:?}"),
    };
    let lines = |id: &str, params: &Json| effects(&s, id, params).lines.into_iter().map(|line| line.text).collect::<Vec<_>>().join("\n");
    let (tells, takes) = ("Includes how the images were made", "Replaces or removes the recipe file of a replaced image");
    let save = |recipe: bool, overwrite: bool| json!({"canvas": C, "id": CARD, "generation": RESULT, "path": std::env::temp_dir().join("fox.png"), "recipe": recipe, "overwrite": overwrite});
    for (recipe, overwrite) in [(false, false), (true, false), (false, true), (true, true)] {
        let said = lines("history.export", &save(recipe, overwrite));
        assert_eq!((said.contains(tells), said.contains(takes)), (recipe, overwrite), "{said}");
    }
    // Agreeing to one recipe doesn't cover another.
    let kept = save(true, false);
    assert_ne!(effects(&s, "history.export", &kept), effects(&made("a grey wolf"), "history.export", &kept));

    let recipe = build("generation.image", &result(text(""), vec![job("a red fox")]), None, Some(&catalog(50))).unwrap().text;
    let said = lines("recipe.rebuild", &json!({"canvas": C, "id": NEW, "at": {"x": 0, "y": 0}, "recipe": recipe}));
    assert!(said.contains("Adds"), "{said}");
    for (id, params) in
        [("export.recipe_preview", json!({"canvas": C, "id": CARD, "generation": RESULT})), ("recipe.read", json!({"asset": asset(&image, "image/png").hash}))]
    {
        assert_eq!(s.impact(id, &params).unwrap(), Impact::Read, "{id}");
    }

    #[cfg(unix)]
    {
        let mut s = made("a red fox");
        let dir = tempfile::tempdir().unwrap();
        s.swap_resource(Some(crate::local_export::ExportHost::authorize(dir.path()).unwrap()));
        let params = json!({"canvas": C, "sources": [{"node": CARD, "port": "out"}], "destination": dir.path(), "recipe": true, "on_collision": "overwrite"});
        let said = effects(&s, "export.local_run", &params).lines.into_iter().map(|line| line.text).collect::<Vec<_>>().join("\n");
        assert!(said.contains(tells) && said.contains(takes), "{said}");
    }
}

/// A result its provider cut short is exported as it is, without settings that ask for all of it.
#[test]
fn a_result_cut_short_gets_no_recipe() {
    let (image, other) = (png(5), png(6));
    let short = JobSettings { cut_short: true, ..job("a red fox") };
    let mut s = session(result(Value::Media(asset(&image, "image/png")), vec![short.clone()]), &[&image], catalog(50));
    let shown = preview(&mut s);
    assert_eq!((&shown["recipe"], &shown["reason"]), (&Json::Null, &json!("the provider stopped before this result was finished")));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fox.png");
    assert_eq!(save(&mut s, &path, json!({})).unwrap()["recipe"]["state"], "not_recorded");
    assert_eq!(std::fs::read(&path).unwrap(), image);

    // Of several items, only the one that was cut short.
    let mut fanned = result(
        Value::List(vec![Value::Media(asset(&image, "image/png")), Value::Media(asset(&other, "image/png"))]),
        vec![JobSettings { item: Some(0), ..short }, JobSettings { item: Some(1), ..job("second") }],
    );
    fanned.items = (1..=2).map(|i| vec![ItemKey { batch: CARD, item: ItemId::from_bytes([i; 16]) }]).collect();
    assert!(build("generation.image", &fanned, Some(0), Some(&catalog(50))).is_err());
    assert!(build("generation.image", &fanned, Some(1), Some(&catalog(50))).is_ok());
}

/// The project of `s` as an opened file has it, its images not checked against their hashes yet.
#[cfg(not(target_arch = "wasm32"))]
fn on_disk(s: &Session, dir: &std::path::Path) -> nodecraft_format::AssetStore {
    use nodecraft_format::asset_source::{AssetRange, MemorySource};
    use std::io::Write;
    // As a large project is written: opening one leaves its images for when they are used.
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("project.json", stored).unwrap();
    zip.write_all(&serde_json::to_vec(&json!({"version": 4, "epoch": 0, "project": s.document()})).unwrap()).unwrap();
    for (hash, bytes) in s.assets().iter() {
        zip.start_file(format!("assets/{hash}"), stored).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let file = zip.finish().unwrap().into_inner();
    let length = file.len() as u64;
    let file = AssetRange::new(std::sync::Arc::new(MemorySource::new(file.into())), 0, length).unwrap();
    let index = nodecraft_format::zip_index::ArchiveIndex::read(&file, &Default::default(), &Default::default()).unwrap();
    let storage = nodecraft_format::NativeStorage::new(dir.join("recovery")).unwrap();
    let assets = nodecraft_format::decode_indexed(&index, nodecraft_format::ProjectStorage::asset_context(&storage).unwrap()).unwrap().assets;
    assert!(assets.iter().next().is_none(), "nothing of it is in memory");
    assets
}

/// What `command` does in `phase` with the project's images in `assets`.
#[cfg(not(target_arch = "wasm32"))]
fn effect(s: &Session, assets: &nodecraft_format::AssetStore, phase: Phase, command: &str, params: &Json) -> Result<Effect, Error> {
    let context = Context { assets, ..s.context(phase) };
    let spec = context.commands.get(command)?;
    (spec.enabled)(&context, params)?;
    (spec.run)(&context, params)
}

/// Storage in use by a large import says nothing about an image: reading its recipe waits a
/// moment, and says to try again after that, never that the image can't be read or has none.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn busy_storage_is_waited_for_and_never_called_unreadable() {
    use crate::export::busy::while_busy;
    use std::time::{Duration, Instant};
    let recipe = build("generation.image", &result(text(""), vec![job("a red fox")]), None, Some(&catalog(50))).unwrap().text;
    let image = with_text(&png(7), KEYWORD, &recipe);
    let s = session(result(Value::Media(asset(&image, "image/png")), vec![job("a red fox")]), &[&image], catalog(50));
    let hash = asset(&image, "image/png").hash;
    let commands = [
        ("export.recipe_preview", json!({"canvas": C, "id": CARD, "generation": RESULT})),
        ("recipe.read", json!({"asset": hash})),
        ("recipe.rebuild", json!({"canvas": C, "id": NEW, "at": {"x": 0.0, "y": 0.0}, "asset": hash})),
    ];
    let answers = |command: &str, answer: Effect| match (command, answer) {
        ("export.recipe_preview", Effect::None { result }) => assert_eq!(result["already"], json!(["recipe"])),
        ("recipe.read", Effect::None { result }) => assert_eq!(result["found"], "recipe"),
        ("recipe.rebuild", Effect::Edit { result, .. }) => assert_eq!(result["placed"][0]["id"], json!(NEW)),
        (command, _) => panic!("{command}"),
    };
    for (command, params) in &commands {
        let dir = tempfile::tempdir().unwrap();
        let assets = on_disk(&s, dir.path());
        // Asking whether it is possible answers at once, and busy storage doesn't rule it out.
        while_busy(&assets, None, || {
            let asked = Instant::now();
            effect(&s, &assets, Phase::Preview, command, params).unwrap();
            assert!(asked.elapsed() < Duration::from_secs(2), "{command} doesn't wait");
            match effect(&s, &assets, Phase::Dispatch, command, params) {
                Ok(Effect::None { result }) => assert_eq!((*command, &result["already"]), ("export.recipe_preview", &json!(["busy"]))),
                Ok(_) => panic!("{command}"),
                Err(error) => assert_eq!(error, crate::export::storage_busy(), "{command}"),
            }
        });
        // Freed soon enough, the answer is the usual one.
        answers(command, while_busy(&assets, Some(Duration::from_millis(300)), || effect(&s, &assets, Phase::Dispatch, command, params)).unwrap());
    }
}

/// Saving to a file or a folder waits as well, and the image gets its recipe.
#[cfg(unix)]
#[test]
fn an_export_with_a_recipe_waits_for_busy_storage() {
    use crate::export::busy::while_busy;
    let wait = Some(std::time::Duration::from_millis(300));
    let image = png(8);
    let mut s = session(result(Value::Media(asset(&image, "image/png")), vec![job("a red fox")]), &[&image], catalog(50));
    let dir = tempfile::tempdir().unwrap();
    let assets = on_disk(&s, dir.path());
    let path = dir.path().join("fox.png");
    let params = json!({"canvas": C, "id": CARD, "generation": RESULT, "path": path, "recipe": true});
    let Ok(Effect::Export { what, .. }) = effect(&s, &assets, Phase::Dispatch, "history.export", &params) else { panic!("an export") };
    let saved = while_busy(&assets, wait, || crate::export::write(&assets, &what, &path, false)).unwrap();
    assert_eq!(saved["recipe"], json!({"state": "embedded"}));
    assert!(found(&std::fs::read(&path).unwrap()).is_some());

    let again = tempfile::tempdir().unwrap();
    let assets = on_disk(&s, again.path());
    let folder = again.path().join("pictures");
    std::fs::create_dir(&folder).unwrap();
    let host = crate::local_export::ExportHost::authorize(&folder).unwrap();
    s.swap_resource(Some(host.clone()));
    let params = json!({"canvas": C, "sources": [{"node": CARD, "port": "out"}], "destination": folder, "template": "fox", "recipe": true});
    let Ok(Effect::LocalExport { plan, .. }) = effect(&s, &assets, Phase::Dispatch, "export.local_run", &params) else { panic!("an export") };
    let done = while_busy(&assets, wait, || crate::local_export::run(&assets, &plan, &host)).unwrap();
    assert_eq!(json!(done.entries[0].recipe), json!({"state": "embedded"}));
    assert!(found(&std::fs::read(folder.join("fox.png")).unwrap()).is_some());

    // Cancelled while it waits, it says so instead of failing, and leaves nothing behind.
    let last = tempfile::tempdir().unwrap();
    let assets = on_disk(&s, last.path());
    std::fs::remove_file(folder.join("fox.png")).unwrap();
    let done = while_busy(&assets, None, || {
        let cancel = host.cancel().clone();
        let press = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            cancel.cancel();
        });
        let done = crate::local_export::run(&assets, &plan, &host).unwrap();
        press.join().unwrap();
        done
    });
    assert!(done.cancelled);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
}
