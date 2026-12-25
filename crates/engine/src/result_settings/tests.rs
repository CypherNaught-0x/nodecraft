use super::*;
use crate::Session;
use crate::commands::{Phase, Registry, Resources};
use crate::recipe::tests::{asset, job, png};
use crate::run_cmds::RunCatalog;
use nodecraft_catalog::Catalog;
use nodecraft_graph::{Canvas, CatalogEntry, Change, Edge, Endpoint, ItemKey, JobInput, Project};
use nodecraft_nodes::generation::KIND;
use nodecraft_types::{EdgeId, ItemId, ParamValues, ProjectId, ProviderInstanceId, Unsigned};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const CARD: NodeId = NodeId::from_bytes([2; 16]);
const TEXT: NodeId = NodeId::from_bytes([5; 16]);
const PHOTO: NodeId = NodeId::from_bytes([6; 16]);
const NEW: NodeId = NodeId::from_bytes([9; 16]);
const OLD: GenerationId = GenerationId::from_bytes([3; 16]);
const LATE: GenerationId = GenerationId::from_bytes([4; 16]);
const KEY: &str = "nodecraft:07070707070707070707070707070707:1";

/// The recipe tests' painter, a second model with other settings, and one switched off long ago.
fn catalog(steps_max: u32) -> GenerationCatalog {
    let mut models: Vec<_> = crate::recipe::tests::catalog(steps_max).run_catalog().catalog().models().cloned().collect();
    let other = r##"[[model]]
id = "fixture.sketcher"
provider = "mock"
provider_model = "mock-sketch"
label = "Fixture sketcher"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "free" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
[[model.params.params]]
name = "noise"
label = "Noise seed"
control = { type = "seed", max = "1000" }
[[model.params.params]]
name = "lines"
label = "Lines"
control = { type = "unsigned", min = "1", max = "9" }
default = { type = "unsigned", value = "3" }
"##;
    models.extend(Catalog::from_toml(other).unwrap().models().cloned());
    let mut retired = models.iter().find(|model| model.id == "fixture.painter").unwrap().clone();
    retired.id = "fixture.retired".into();
    retired.label = "Fixture retired".into();
    retired.provider_model = "mock-retired".into();
    retired.retires = Some(serde_json::from_value(json!({"on": "2001-01-01", "replacement": "fixture.painter"})).unwrap());
    models.push(retired);
    GenerationCatalog::new(RunCatalog::new(Catalog::from_models(models).unwrap()).unwrap()).unwrap()
}

/// Puts the picture `png(shade)` into the project.
fn import(session: &mut Session, shade: u8) -> nodecraft_types::AssetRef {
    session.import_asset(&png(shade)).unwrap();
    asset(&png(shade), "image/png")
}
fn text(value: &str) -> Value {
    Value::Text(value.into())
}
fn whole(n: u64) -> Value {
    Value::Unsigned(Unsigned(n))
}
fn result(id: GenerationId, settings: Vec<JobSettings>) -> Generation {
    let mut result = Generation::new(id, vec![Value::Media(asset(&png(10), "image/png"))]);
    result.settings = settings;
    result
}
/// Settings whose seed was set on the card, unless `drawn` says the run drew it.
fn made(prompt: &str, drawn: bool) -> JobSettings {
    JobSettings { drawn: Some(if drawn { vec!["seed".into()] } else { vec![] }), ..job(prompt) }
}

/// A canvas with an image card on `model`, holding `results`, and nothing wired in.
fn session(model: &str, params: &[(&str, Value)], results: Vec<Generation>, catalog: &GenerationCatalog) -> Session {
    session_with(model, params, results, None, catalog)
}
/// [`session`] with another card beside it.
fn session_with(model: &str, params: &[(&str, Value)], results: Vec<Generation>, beside: Option<Node>, catalog: &GenerationCatalog) -> Session {
    let mut project = Project::new(ProjectId::from_bytes([4; 16]), "Settings").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let kinds = catalog.registry().unwrap();
    let mut values: ParamValues = params.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
    values.insert("model".into(), text(model));
    let mut node = kinds.get(KIND).unwrap().instantiate_instance(CARD, BTreeMap::new(), &values).unwrap();
    node.title = "Fox".into();
    node.active = results.last().map(|result| result.id);
    node.history = results;
    for node in beside.into_iter().chain([node]) {
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    let mut resources = Resources::default();
    resources.insert(catalog.run_catalog());
    resources.insert(catalog.clone());
    let mut session = Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources);
    session.import_asset(&png(10)).unwrap();
    session
}
fn add(session: &mut Session, id: NodeId, kind: &str, value: (&str, Value)) {
    session.dispatch("node.create", &json!({"canvas": C, "id": id, "kind": kind, "pos": {"x": -400.0, "y": 0.0}})).unwrap();
    session.dispatch("node.param_set", &json!({"canvas": C, "id": id, "name": value.0, "value": value.1})).unwrap();
}
fn wire(session: &mut Session, from: NodeId, port: &str) {
    let edge = Edge {
        id: EdgeId::from_bytes([from.as_bytes()[0].wrapping_add(0x40); 16]),
        from: Endpoint { node: from, port: "out".into() },
        to: Endpoint { node: CARD, port: port.into() },
        order: 0,
    };
    session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
}
fn card(session: &Session, id: NodeId) -> &Node {
    session.document().canvases().get(&C).unwrap().nodes().get(&id).unwrap()
}
fn read(session: &mut Session, generation: GenerationId, call: usize) -> Details {
    let said = session.dispatch("history.settings", &json!({"canvas": C, "id": CARD, "generation": generation, "call": call})).unwrap();
    let said = serde_json::from_value(said).unwrap();
    assert_eq!(session.result_settings(Recorded { canvas: C, id: CARD, generation, call }).unwrap(), said, "the app is told what the command says");
    said
}
fn ask(extra: Json) -> Json {
    let mut params = json!({"canvas": C, "id": CARD, "generation": OLD});
    params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    params
}
fn restore(session: &mut Session, extra: Json) -> Result<Restored, Error> {
    session.dispatch("history.restore_settings", &ask(extra)).map(|done| serde_json::from_value(done).unwrap())
}
fn setting<'a>(details: &'a Details, name: &str) -> &'a Setting {
    details.settings.iter().find(|setting| setting.name == name).unwrap()
}

#[test]
fn details_name_everything_that_was_recorded() {
    let settings = JobSettings {
        instance: Some(ProviderInstanceId::from_bytes([0xcd; 16])),
        execution_ms: Some(4210),
        billable_units: Some(serde_json::from_value(json!("1.5")).unwrap()),
        inputs: vec![
            JobInput { role: "prompt".into(), value: text("a red fox\nin the snow") },
            JobInput { role: "image".into(), value: Value::Media(asset(&png(20), "image/png")) },
            JobInput { role: "image".into(), value: Value::Media(asset(&png(30), "image/png")) },
        ],
        ..made("", false)
    };
    let mut traced = result(OLD, vec![settings]);
    traced.job_keys = Some(vec![KEY.into()]);
    let mut s = session("fixture.painter", &[], vec![traced, result(LATE, vec![])], &catalog(50));
    let photo = import(&mut s, 20);
    add(&mut s, PHOTO, "source.image", ("asset", Value::Media(photo.clone())));
    s.dispatch("node.title", &json!({"canvas": C, "id": PHOTO, "title": "Winter photo"})).unwrap();

    let said = read(&mut s, OLD, 0);
    assert_eq!((said.index, said.count, said.active, said.recorded, said.calls), (1, 2, false, true, 1));
    assert_eq!((said.label.as_str(), said.provider.as_deref()), ("Fox", Some("mock")));
    let model = said.model.clone().unwrap();
    assert_eq!((model.name.as_str(), model.id.as_deref(), model.state), ("Fixture painter", Some("fixture.painter"), ModelState::Here));
    assert_eq!(said.prompt, Some(Prompt { text: "a red fox\nin the snow".into(), removed: false, cut: false }));
    let listed: Vec<_> = said.settings.iter().map(|s| (s.label.as_str(), s.value.as_str(), s.known, s.seed)).collect();
    let seed = (u64::MAX - 1).to_string();
    assert_eq!(
        listed,
        [("Steps", "12", true, None), ("Seed", seed.as_str(), true, Some(Chosen::Card)), ("Strength", "0.7", true, None), ("Size", "Wide", true, None)]
    );
    let inputs: Vec<_> = said.inputs.iter().map(|input| (input.label.as_str(), input.from.as_deref(), input.asset)).collect();
    assert_eq!(inputs, [("Image", Some("Winter photo"), Some(photo.hash)), ("Image", None, None)], "a file that is gone isn't said to be here");
    assert_eq!((said.execution_ms, said.billed_units.as_deref()), (Some(4210), Some("1.5")));
    assert_eq!(said.cost.says, "No charge recorded on this computer");
    let whole = serde_json::to_string(&said).unwrap();
    assert!(!whole.contains("cdcd"), "which account made it is never said: {whole}");
    assert!(!s.can_redo() && s.dispatch("history.settings", &ask(json!({"call": 1}))).is_err());
}

#[test]
fn a_seed_says_who_chose_it() {
    let one = |drawn| read(&mut session("fixture.painter", &[], vec![result(OLD, vec![JobSettings { drawn, ..job("x") }])], &catalog(50)), OLD, 0);
    assert_eq!(setting(&one(Some(vec!["seed".into()])), "seed").seed, Some(Chosen::Run));
    assert_eq!(setting(&one(Some(vec![])), "seed").seed, Some(Chosen::Card));
    assert_eq!(setting(&one(None), "seed").seed, Some(Chosen::Unknown), "a result from before that was kept");
}

/// Most providers take a seed as a plain number, and choose one themselves without it.
#[test]
fn a_seed_the_provider_chose_is_not_known_and_a_typed_one_is() {
    let catalog = GenerationCatalog::builtin().unwrap();
    const MODEL: &str = "bfl.flux-2-klein-4b";
    let sent = |seed: Option<u64>| JobSettings {
        provider: "bfl".into(),
        model: "flux-2-klein-4b".into(),
        catalog: None,
        params: [("width".into(), whole(1024))].into_iter().chain(seed.map(|seed| ("seed".to_owned(), whole(seed)))).collect(),
        drawn: None,
        ..job("a fox")
    };
    let mut s = session(MODEL, &[("seed", whole(5))], vec![result(OLD, vec![sent(None)]), result(LATE, vec![sent(Some(77))])], &catalog);
    let unsaid = read(&mut s, OLD, 0);
    assert!(unsaid.settings.iter().all(|setting| setting.seed.is_none()));
    assert!(unsaid.says.iter().any(|said| said == "The seed was left empty, so the provider chose one and didn\u{2019}t say which."), "{:?}", unsaid.says);
    assert_eq!(restore(&mut s, json!({"generation": OLD, "what": "seed"})).unwrap_err().kind, ErrorKind::Conflict);
    let typed = read(&mut s, LATE, 0);
    assert_eq!((setting(&typed, "seed").seed, typed.says.len()), (Some(Chosen::Card), 0), "no run draws a plain number");
    restore(&mut s, json!({"generation": LATE, "what": "seed"})).unwrap();
    assert_eq!(card(&s, CARD).params["seed"], whole(77));
}

#[test]
fn a_result_without_settings_says_what_is_known() {
    let catalog = catalog(50);
    let mut s = session("fixture.painter", &[("prompt", text("now"))], vec![result(OLD, vec![])], &catalog);
    let said = read(&mut s, OLD, 0);
    assert!(!said.recorded && said.model.is_none() && said.prompt.is_none() && said.settings.is_empty() && said.provider.is_none());
    assert!(said.says[0].starts_with("No settings were recorded with this result"), "{:?}", said.says);
    assert_eq!(said.says.len(), 2, "nothing is said about the card without a digest to compare: {:?}", said.says);
    let refused = restore(&mut s, json!({})).unwrap_err();
    assert_eq!((refused.kind, refused.message.as_str()), (ErrorKind::Conflict, "no settings were recorded with this result, so there is nothing to put back"));

    // With a digest of what it was made from, whether the card still is that can be said.
    let hash = nodecraft_exec::staleness::input_hash(s.document().canvases().get(&C).unwrap(), s.kinds(), CARD).unwrap();
    for (then, words) in [(hash, "haven\u{2019}t changed since"), (nodecraft_types::Blake3::from_bytes([7; 32]), "have changed since")] {
        let mut old = result(OLD, vec![]);
        old.input_hash = Some(then);
        let mut s = session("fixture.painter", &[("prompt", text("now"))], vec![old], &catalog);
        let said = read(&mut s, OLD, 0);
        assert!(said.says[2].contains(words), "{:?}", said.says);
    }

    // Made here, by an action: there is nothing to miss.
    let mut s = session("fixture.painter", &[], vec![], &catalog);
    s.dispatch("node.create", &json!({"canvas": C, "id": NEW, "kind": "image.crop", "pos": {"x": 0.0, "y": 0.0}})).unwrap();
    s.dispatch(
        "run.record",
        &json!({"canvas": C, "results": [{"node": NEW, "generation": {"id": OLD, "outputs": [Value::Media(asset(&png(10), "image/png"))]}}]}),
    )
    .unwrap();
    let said: Details = serde_json::from_value(s.dispatch("history.settings", &json!({"canvas": C, "id": NEW, "generation": OLD})).unwrap()).unwrap();
    assert!(!said.recorded && said.says[0].contains("without a model") && said.says[0].contains("Crop"), "{:?}", said.says);
}

/// A result with recorded calls and no charge that can be tied to it never claims there is none.
#[test]
fn a_cost_that_cant_be_traced_is_not_known() {
    let run = [7u8; 16];
    let id = nodecraft_exec::run::result_id(&run, CARD, 0);
    let mut log = nodecraft_exec::cost::UsageLog::default();
    let entry = json!({"at_ms": 1, "session": "s", "node": CARD, "provider": "mock", "model": "m", "cost": {"currency": "USD", "micros": "10000"}, "idempotency_key": KEY});
    assert!(log.record(serde_json::from_value(entry).unwrap()).unwrap());
    let log = std::sync::Arc::new(log);
    let cost = |result: Generation| {
        let id = result.id;
        let mut s = session("fixture.painter", &[], vec![result], &catalog(50));
        s.swap_resource(Some(crate::run_cmds::UsageSnapshot(log.clone())));
        read(&mut s, id, 0).cost
    };
    // An older result: only its own run's charge is found, by its id.
    let two = || vec![made("a", false), made("b", false)];
    let part = cost(result(id, two()));
    assert!(!part.traced && part.says == "0.01 USD, estimated, for 1 of its 2 model calls; the others may have been charged in an earlier run", "{part:?}");
    for unknown in [result(OLD, two()), result(OLD, vec![])] {
        let cost = cost(unknown);
        assert!(!cost.traced && cost.says.starts_with("Not known:") && cost.says.contains("may have been charged in an earlier run"), "{cost:?}");
    }
    // One that keeps its keys is certain, whatever run it is from.
    let traced = |key: &str| cost(Generation { job_keys: Some(vec![key.into()]), ..result(OLD, vec![made("a", false)]) });
    assert_eq!((traced(KEY).says.as_str(), traced(KEY).calls), ("0.01 USD, estimated", 1));
    let other = traced("nodecraft:08080808080808080808080808080808:1");
    assert_eq!((other.traced, other.says.as_str()), (true, "No charge recorded on this computer"));
}

/// A setting the others switched off was never sent, so nobody knows what the card had there.
#[test]
fn a_setting_that_was_switched_off_stays_as_it_is_on_the_card() {
    use nodecraft_types::{Condition, Contract, ParamOwner, ParamRule};
    let mut model = catalog(50).run_catalog().catalog().get("fixture.painter").unwrap().clone();
    let mut contract = Contract::from_schema("fixture.painter", ParamOwner::Model, model.params.clone());
    let many = Condition::Equals { param: "steps".into(), value: whole(30) };
    contract.rules.push(ParamRule { enabled_when: Some(many), ..ParamRule::implied("strength") });
    model.parameter_contract = Some(contract);
    let catalog = GenerationCatalog::new(RunCatalog::new(Catalog::from_models(vec![model]).unwrap()).unwrap()).unwrap();
    let mut settings = made("a red fox", false);
    settings.params.remove("strength");
    let strength = Value::Number(nodecraft_types::Number::new(0.9).unwrap());
    let before = [("steps", whole(30)), ("strength", strength.clone()), ("checkpoint", text("other.safetensors"))];
    let mut s = session("fixture.painter", &before, vec![result(OLD, vec![settings])], &catalog);
    let done = restore(&mut s, json!({})).unwrap();
    let node = card(&s, CARD);
    assert_eq!((&node.params["steps"], node.params.get("strength")), (&whole(12), Some(&strength)));
    assert!(done.changed.contains(&"Checkpoint".to_owned()) && !done.changed.contains(&"Strength".to_owned()), "{:?}", done.changed);
}

/// A workflow edited since, whose setting is still there with another type of value.
#[test]
fn a_workflow_setting_of_another_type_is_said_not_to_take_the_value() {
    use nodecraft_nodes::comfy_workflow::{MAPPING, VALUES_ROLE, VERSION, WORKFLOW, WORKFLOW_ROLE};
    let api = r#"{"12":{"class_type":"Mock","inputs":{"steps":"few"}}}"#;
    let mapping = json!({"inputs": [], "params": [{"node": "12", "input": "steps", "spec": {"name": "steps", "label": "Steps", "required": false,
        "control": {"type": "text", "multiline": false, "max_bytes": 64}}}], "outputs": [{"node": "12", "label": "Mock", "modality": "image"}]});
    let mut node = Node::new(NodeId::from_bytes([8; 16]), nodecraft_nodes::comfy_workflow::ID);
    node.config = [(VERSION.into(), whole(1)), (MAPPING.into(), text(&mapping.to_string())), (WORKFLOW.into(), text(api))].into();
    let input = |role: &str, value: &str| JobInput { role: role.into(), value: text(value) };
    let sent = JobSettings { inputs: vec![input(WORKFLOW_ROLE, "{}"), input(VALUES_ROLE, r#"{"12.steps": 20}"#)], ..made("", false) };
    let kept = values::kept(&node, &sent, None);
    let [steps] = kept.as_slice() else { panic!("one setting") };
    assert!(steps.spec.is_some() && steps.other && steps.label() == "Steps");
    node.history.push(result(OLD, vec![sent]));
    let mut s = session_with("fixture.painter", &[], vec![], Some(node), &catalog(50));
    let at = json!({"canvas": C, "id": NodeId::from_bytes([8; 16]), "generation": OLD});
    let said: Details = serde_json::from_value(s.dispatch("history.settings", &at).unwrap()).unwrap();
    assert_eq!((said.settings[0].value.as_str(), said.settings[0].known), ("20", true));
    let done = s.dispatch("history.restore_settings", &at).unwrap();
    assert_eq!(
        (&done["left_out"][0]["label"], &done["left_out"][0]["why"]),
        (&json!("Steps"), &json!("The workflow doesn\u{2019}t take the value it had now"))
    );
}

#[test]
fn a_batch_has_the_settings_of_each_item() {
    let key = |n| ItemKey { batch: NodeId::from_bytes([7; 16]), item: ItemId::from_bytes([n; 16]) };
    let mut batch = result(OLD, vec![JobSettings { item: Some(0), ..made("first", true) }, JobSettings { item: Some(1), ..made("second", true) }]);
    batch.items = vec![vec![key(1)], vec![key(2)]];
    let picture = || Value::List(vec![Value::Media(asset(&png(10), "image/png"))]);
    batch.outputs = vec![Value::List(vec![picture(), picture()])];
    let mut s = session("fixture.painter", &[], vec![batch], &catalog(50));
    for (call, prompt) in [(0, "first"), (1, "second")] {
        let said = read(&mut s, OLD, call);
        assert_eq!((said.calls, said.call, said.item, said.items), (2, call, Some(call as u32), 2));
        assert_eq!(said.prompt.unwrap().text, prompt);
        assert_eq!(call_of(card(&s, CARD), OLD, "out", Some(call)), call, "the picture a person looks at leads to its call");
    }
    restore(&mut s, json!({"call": 1})).unwrap();
    assert_eq!(card(&s, CARD).params["prompt"], text("second"));
}

#[test]
fn no_key_address_or_path_is_shown_and_the_whole_text_is_put_back() {
    let secret = "a fox like https://example.com/a?token=abc with sk-abcdefghijklmnop1234 from /Users/jane/cat.png";
    let settings = JobSettings { model: "123456789012".into(), ..made(secret, false) };
    let mut s = session("fixture.painter", &[], vec![result(OLD, vec![settings])], &catalog(50));
    let said = read(&mut s, OLD, 0);
    let prompt = said.prompt.clone().unwrap();
    assert!(prompt.removed && prompt.text.starts_with("a fox like [removed] with [removed]"), "{}", prompt.text);
    let listed = s.dispatch("library.history", &json!({"canvas": C, "query": "a fox like"})).unwrap();
    let done = s.dispatch("history.restore_settings", &ask(json!({}))).unwrap();
    for answer in [serde_json::to_string(&said).unwrap(), listed["generations"][0]["prompt"].to_string(), done.to_string()] {
        for hidden in ["example.com", "sk-abc", "jane", "cat.png"] {
            assert!(!answer.contains(hidden), "{hidden} in {answer}");
        }
    }
    assert_eq!(card(&s, CARD).params["prompt"], text(secret), "the card gets what was sent");
}

#[test]
fn using_the_settings_is_one_undo_step_that_runs_nothing() {
    let before = [("prompt", text("a cat")), ("steps", whole(30)), ("size", text("square")), ("checkpoint", text("other.safetensors")), ("seed", whole(5))];
    let mut s = session("fixture.painter", &before, vec![result(OLD, vec![made("a red fox", false)]), result(LATE, vec![])], &catalog(50));
    let photo = import(&mut s, 20);
    add(&mut s, PHOTO, "source.image", ("asset", Value::Media(photo)));
    wire(&mut s, PHOTO, "image");
    let (as_it_was, revision) = (s.document().clone(), s.revision());

    let done = restore(&mut s, json!({})).unwrap();
    assert_eq!(done.id, CARD);
    assert_eq!(done.changed, ["Prompt", "Steps", "Seed", "Strength", "Size", "Checkpoint"]);
    assert_eq!(done.left_out, []);
    let node = card(&s, CARD);
    let expected = [("prompt", text("a red fox")), ("steps", whole(12)), ("size", text("wide")), ("seed", whole(u64::MAX - 1))];
    for (name, value) in expected {
        assert_eq!(node.params[name], value, "{name}");
    }
    assert_ne!(node.params.get("checkpoint"), Some(&text("other.safetensors")), "the run was given the model's own");
    assert_eq!((node.active, node.history.len(), node.title.as_str()), (Some(LATE), 2, "Fox"), "nothing ran and the result shown stays");
    assert_eq!(s.document().canvases()[&C].edges().len(), 1, "wires stay");

    // Again changes nothing and takes no undo step.
    let at = s.revision();
    let again = restore(&mut s, json!({})).unwrap();
    assert!(again.changed.is_empty() && s.revision() == at, "{again:?}");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &as_it_was, "one step takes all of it back");
    assert!(revision < at);
}

#[test]
fn a_drawn_seed_is_fixed_only_when_asked() {
    let results = |drawn| vec![result(OLD, vec![JobSettings { drawn, ..job("a red fox") }])];
    let used = whole(u64::MAX - 1);
    let mut s = session("fixture.painter", &[("seed", whole(5))], results(Some(vec!["seed".into()])), &catalog(50));
    let done = restore(&mut s, json!({})).unwrap();
    assert_eq!(card(&s, CARD).params.get("seed"), None, "the card asked for a new one each time, and does again");
    assert!(done.notes[0].contains("drawn"), "{:?}", done.notes);

    let mut s = session("fixture.painter", &[("prompt", text("a cat")), ("seed", whole(5))], results(None), &catalog(50));
    let done = restore(&mut s, json!({})).unwrap();
    assert_eq!(card(&s, CARD).params["seed"], whole(5), "nobody knows, so it is left alone");
    assert!(done.notes[0].contains("doesn\u{2019}t say"), "{:?}", done.notes);

    // The seed alone changes nothing else.
    let mut s = session("fixture.painter", &[("prompt", text("a cat")), ("steps", whole(30))], results(Some(vec!["seed".into()])), &catalog(50));
    let done = restore(&mut s, json!({"what": "seed"})).unwrap();
    let node = card(&s, CARD);
    assert_eq!((&node.params["seed"], &node.params["prompt"], &node.params["steps"]), (&used, &text("a cat"), &whole(30)));
    assert_eq!(done.changed, ["Seed"]);
    let done = restore(&mut s, json!({"what": "both"})).unwrap();
    assert_eq!((&card(&s, CARD).params["seed"], &card(&s, CARD).params["prompt"], done.notes.len()), (&used, &text("a red fox"), 0));

    // On another model the seed goes where that model has its seed, if it fits.
    let mut s = session("fixture.sketcher", &[("prompt", text("a cat"))], results(None), &catalog(50));
    let refused = restore(&mut s, json!({"what": "seed"})).unwrap_err();
    assert!(refused.message.contains("seed this large"), "{refused:?}");
    let small = JobSettings { params: [("seed".into(), whole(77))].into(), ..job("x") };
    let mut s = session("fixture.sketcher", &[], vec![result(OLD, vec![small])], &catalog(50));
    restore(&mut s, json!({"what": "seed"})).unwrap();
    assert_eq!((&card(&s, CARD).params["noise"], &card(&s, CARD).params["model"]), (&whole(77), &text("fixture.sketcher")));
}

#[test]
fn what_no_longer_exists_is_named_and_the_rest_is_put_back() {
    let mut settings = made("a red fox", false);
    settings.params.insert("sharpness".into(), whole(3));
    settings.params.insert("steps".into(), whole(40));
    // The model takes twenty steps at most now, and has no sharpness.
    let mut s = session("fixture.painter", &[("steps", whole(7)), ("size", text("square"))], vec![result(OLD, vec![settings])], &catalog(20));
    let said = read(&mut s, OLD, 0);
    assert_eq!(said.model.as_ref().unwrap().state, ModelState::Changed);
    assert!(!setting(&said, "sharpness").known && setting(&said, "steps").known);
    let done = restore(&mut s, json!({})).unwrap();
    let left: Vec<_> = done.left_out.iter().map(|left| (left.label.as_str(), left.why.as_str())).collect();
    assert_eq!(left, [("Sharpness", "Fixture painter no longer has this setting"), ("Steps", "Fixture painter doesn\u{2019}t take the value it had now")]);
    let node = card(&s, CARD);
    assert_eq!((&node.params["steps"], &node.params["size"]), (&whole(7), &text("wide")), "what doesn't fit stays as it is on the card");

    // A model that is gone, or that its provider has switched off, refuses the whole by name.
    for (model, words) in [("fixture.vanished", "no model fixture.vanished"), ("fixture.retired", "Fixture retired")] {
        let entry = CatalogEntry { model: model.into(), version: "1".into() };
        let settings = JobSettings { catalog: Some(entry), model: "mock-lost".into(), ..made("a red fox", false) };
        let mut s = session("fixture.painter", &[("prompt", text("a cat"))], vec![result(OLD, vec![settings])], &catalog(50));
        let before = s.document().clone();
        for extra in [json!({}), json!({"node": NEW, "pos": {"x": 1.0, "y": 2.0}})] {
            let refused = restore(&mut s, extra.clone()).unwrap_err();
            assert!(refused.message.contains(words), "{refused:?}");
            assert!(s.enabled("history.restore_settings", &ask(extra)).is_err());
        }
        assert_eq!(s.document(), &before);
        let state = read(&mut s, OLD, 0).model.unwrap().state;
        assert_eq!(state, if model == "fixture.vanished" { ModelState::Gone } else { ModelState::Retired });
        // The seed belongs to no model.
        restore(&mut s, json!({"what": "seed"})).unwrap();
        assert_eq!(card(&s, CARD).params["seed"], whole(u64::MAX - 1));
    }
}

#[test]
fn a_card_on_another_model_goes_back_to_the_recorded_one() {
    let mut s = session("fixture.sketcher", &[("prompt", text("a cat")), ("lines", whole(5))], vec![result(OLD, vec![made("a red fox", false)])], &catalog(50));
    let before = s.document().clone();
    let done = restore(&mut s, json!({})).unwrap();
    let node = card(&s, CARD);
    assert_eq!((&node.params["model"], &node.params["steps"], &node.params["prompt"]), (&text("fixture.painter"), &whole(12), &text("a red fox")));
    assert!(!node.params.contains_key("lines") && node.inputs.iter().any(|port| port.name == "image"));
    assert!(done.changed.contains(&"Model".to_owned()) && !done.changed.contains(&"Lines".to_owned()), "{:?}", done.changed);
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before);
    // Who chose the seed isn't known, and the other model's seed went with the model.
    let older = JobSettings { drawn: None, ..made("a red fox", false) };
    let mut s = session("fixture.sketcher", &[("lines", whole(5))], vec![result(OLD, vec![older])], &catalog(50));
    let done = restore(&mut s, json!({})).unwrap();
    assert!(!card(&s, CARD).params.contains_key("seed"));
    assert!(done.notes.iter().any(|note| note.contains("so the card draws a new one")), "{:?}", done.notes);
    // The painter's image wire has no place on the sketcher: refused, never cut.
    let sketch = JobSettings {
        catalog: Some(CatalogEntry { model: "fixture.sketcher".into(), version: "1".into() }),
        params: [("lines".into(), whole(4))].into(),
        ..made("a red fox", false)
    };
    let mut s = session("fixture.painter", &[], vec![result(OLD, vec![sketch])], &catalog(50));
    let photo = import(&mut s, 20);
    add(&mut s, PHOTO, "source.image", ("asset", Value::Media(photo)));
    wire(&mut s, PHOTO, "image");
    let before = s.document().clone();
    let refused = restore(&mut s, json!({})).unwrap_err();
    assert!(refused.message.contains("wires don\u{2019}t fit Fixture sketcher") && refused.message.contains("new card"), "{refused:?}");
    assert_eq!(s.document(), &before);
}

#[test]
fn a_wired_prompt_stays_and_a_mention_is_written_out() {
    let mut s = session("fixture.painter", &[("prompt", text("own"))], vec![result(OLD, vec![made("a red fox", false)])], &catalog(50));
    add(&mut s, TEXT, "source.text", ("text", text("a red fox")));
    wire(&mut s, TEXT, "prompt");
    let done = restore(&mut s, json!({})).unwrap();
    assert!(done.notes.is_empty(), "the wire brings the same prompt: {:?}", done.notes);
    s.dispatch("node.param_set", &json!({"canvas": C, "id": TEXT, "name": "text", "value": text("a blue fox")})).unwrap();
    let done = restore(&mut s, json!({})).unwrap();
    assert!(done.notes[0].contains("wired card"), "{:?}", done.notes);
    assert_eq!((&card(&s, CARD).params["prompt"], &card(&s, TEXT).params["text"]), (&text("own"), &text("a blue fox")));

    let mention = format!("a red {}", nodecraft_nodes::mention::token("Animal", TEXT));
    let mut s = session("fixture.painter", &[("prompt", text(&mention))], vec![result(OLD, vec![made("a red fox", false)])], &catalog(50));
    add(&mut s, TEXT, "source.text", ("text", text("fox")));
    restore(&mut s, json!({})).unwrap();
    assert_eq!(card(&s, CARD).params["prompt"], text(&mention), "it says the same already");
    s.dispatch("node.param_set", &json!({"canvas": C, "id": TEXT, "name": "text", "value": text("hare")})).unwrap();
    let done = restore(&mut s, json!({})).unwrap();
    assert_eq!(card(&s, CARD).params["prompt"], text("a red fox"));
    assert!(done.notes.iter().any(|note| note.contains("written out")), "{:?}", done.notes);
}

#[test]
fn a_new_card_takes_the_settings_and_leaves_the_card_alone() {
    let files = [png(20), png(30), png(40)];
    let input = |bytes: &[u8]| JobInput { role: "image".into(), value: Value::Media(asset(bytes, "image/png")) };
    let mut settings = made("a red fox", true);
    settings.inputs.extend(files.iter().map(|file| input(file)));
    let mut s = session("fixture.painter", &[("prompt", text("a cat")), ("steps", whole(30))], vec![result(OLD, vec![settings])], &catalog(50));
    let (first, second) = (import(&mut s, 20), import(&mut s, 30));
    // The first still feeds the card, the second is on the canvas elsewhere, the third is gone.
    add(&mut s, PHOTO, "source.image", ("asset", Value::Media(first)));
    wire(&mut s, PHOTO, "image");
    add(&mut s, TEXT, "source.image", ("asset", Value::Media(second.clone())));
    let (before, canvas) = (card(&s, CARD).clone(), s.document().clone());

    let done = restore(&mut s, json!({"node": NEW, "pos": {"x": 900.0, "y": 50.0}})).unwrap();
    let node = card(&s, NEW);
    assert_eq!((node.pos.x, &node.params["prompt"], &node.params["steps"], node.params.get("seed")), (900.0, &text("a red fox"), &whole(12), None));
    assert!(node.history.is_empty() && card(&s, CARD) == &before);
    let wires: Vec<_> = s.document().canvases()[&C].edges().values().filter(|edge| edge.to.node == NEW).map(|edge| (edge.from.node, edge.order)).collect();
    let [source] = done.sources.as_slice() else { panic!("{done:?}") };
    assert!(wires.contains(&(PHOTO, 0)) && wires.contains(&(*source, 1)) && wires.len() == 2, "{wires:?}");
    assert_eq!(card(&s, *source).params["asset"], Value::Media(second));
    assert!(
        done.notes.iter().any(|note| note.contains("isn\u{2019}t in this project")) && done.notes.iter().any(|note| note.contains("draws its own")),
        "{:?}",
        done.notes
    );
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &canvas, "one step");

    for bad in [
        json!({"node": NEW}),
        json!({"pos": {"x": 0.0, "y": 0.0}}),
        json!({"node": NEW, "pos": {"x": 1e30, "y": 0.0}}),
        json!({"node": NEW, "pos": {"x": 0.0, "y": 0.0}, "what": "seed"}),
    ] {
        assert_eq!(restore(&mut s, bad).unwrap_err().kind, ErrorKind::InvalidInput);
    }
    assert_eq!(restore(&mut s, json!({"node": PHOTO, "pos": {"x": 0.0, "y": 0.0}})).unwrap_err().kind, ErrorKind::Conflict);
}

/// No run records settings with a Technique's result, but a file can hold some.
#[test]
fn settings_stored_with_a_technique_give_a_new_card() {
    let mut node = Node::new(NodeId::from_bytes([8; 16]), nodecraft_nodes::technique::ID);
    node.history.push(result(OLD, vec![made("a red fox", false)]));
    let mut s = session_with("fixture.painter", &[], vec![], Some(node), &catalog(50));
    let of = |extra: Json| {
        let mut params = ask(extra);
        params["id"] = json!(NodeId::from_bytes([8; 16]));
        params
    };
    let refused = s.dispatch("history.restore_settings", &of(json!({}))).unwrap_err();
    assert!(refused.message.contains("inside the Technique"), "{refused:?}");
    s.dispatch("history.restore_settings", &of(json!({"node": NEW, "pos": {"x": 0.0, "y": 0.0}}))).unwrap();
    assert_eq!((card(&s, NEW).kind.as_str(), &card(&s, NEW).params["steps"]), (KIND, &whole(12)));
}

#[test]
fn two_results_name_what_they_were_made_with_differently() {
    let mut second = made("a red fox", true);
    second.params.insert("steps".into(), whole(20));
    second.params.insert("sharpness".into(), whole(3));
    second.params.remove("strength");
    second.inputs.push(JobInput { role: "image".into(), value: Value::Media(asset(&png(20), "image/png")) });
    let s = session("fixture.painter", &[], vec![result(OLD, vec![made("a red fox", false)]), result(LATE, vec![second])], &catalog(50));
    let at = |generation| Recorded { canvas: C, id: CARD, generation, call: 0 };
    let c = s.context(Phase::Preview);
    assert_eq!(differences(&c, at(OLD), at(OLD)).unwrap(), []);
    let found = differences(&c, at(OLD), at(LATE)).unwrap();
    let said: Vec<_> = found.iter().map(|d| (d.label.as_str(), d.first.as_deref(), d.second.as_deref())).collect();
    assert_eq!(
        said,
        [
            ("Steps", Some("12"), Some("20")),
            ("Strength", Some("0.7"), None),
            ("Sharpness", None, Some("3")),
            ("Image", None, Some("A file this project doesn\u{2019}t have")),
        ]
    );
    // The command says the same, and changes nothing.
    let (mut s, before) = (s, found);
    let of = |generation| json!({"canvas": C, "id": CARD, "generation": generation});
    let said = s.dispatch("history.compare_settings", &json!({"first": of(OLD), "second": of(LATE)})).unwrap();
    assert_eq!(said, json!({"differences": before}));
    assert_eq!(said["differences"][0], json!({"name": "setting steps", "label": "Steps", "first": "12", "second": "20"}));
    assert!(!s.can_undo());
    for bad in [json!({}), json!({"first": of(OLD)}), json!({"first": of(OLD), "second": {"canvas": C, "id": CARD}})] {
        assert_eq!(s.dispatch("history.compare_settings", &bad).unwrap_err().kind, ErrorKind::InvalidInput);
    }
    let s = session("fixture.painter", &[], vec![result(OLD, vec![]), result(LATE, vec![made("x", false)])], &catalog(50));
    assert_eq!(differences(&s.context(Phase::Preview), at(LATE), at(OLD)).unwrap_err().kind, ErrorKind::Conflict);
    // What was taken out of a text still counts as different.
    let s = session(
        "fixture.painter",
        &[],
        vec![result(OLD, vec![made("at /Users/jane/a.png", false)]), result(LATE, vec![made("at /Users/jane/b.png", false)])],
        &catalog(50),
    );
    let found = differences(&s.context(Phase::Preview), at(OLD), at(LATE)).unwrap();
    assert_eq!((found.len(), found[0].first == found[0].second), (1, true));
}

#[test]
fn past_results_are_found_by_their_prompt() {
    let long = format!("{} a lighthouse in fog at dawn", "wide view of the coast, ".repeat(20));
    let results = vec![result(OLD, vec![made(&long, false)]), result(LATE, vec![])];
    let mut s = session("fixture.painter", &[], results, &catalog(50));
    let name = read(&mut s, OLD, 0).model.unwrap().name;
    assert_ne!(name, "mock-image");
    let mut find = |query: &str| s.dispatch("library.history", &json!({"canvas": C, "query": query})).unwrap();
    let found = find("Lighthouse in FOG");
    assert_eq!(found["total"], 1);
    let entry = &found["generations"][0];
    let quote = entry["prompt"].as_str().unwrap();
    assert!(quote.starts_with('\u{2026}') && quote.contains("a lighthouse in fog"), "the quote shows the match: {quote}");
    assert_eq!((&entry["recorded"], &entry["model"]), (&json!(true), &json!("mock-image")));
    assert_eq!(find("submarine")["total"], 0);
    // The model goes by the name the catalog has for it, and is found by that and by its id.
    assert_eq!(entry["model_name"], json!(name));
    assert_eq!((&find(&name.to_uppercase())["total"], &find("mock-image")["total"]), (&json!(1), &json!(1)));
    // By the card's name both are listed, and the one without settings claims no model.
    let both = find("fox");
    assert_eq!(
        (&both["total"], &both["generations"][0]["recorded"], &both["generations"][0]["model"], &both["generations"][0]["prompt"]),
        (&json!(2), &json!(false), &Json::Null, &Json::Null)
    );
    assert!(both["generations"][1]["prompt"].as_str().unwrap().starts_with("wide view"));
    // One the catalog no longer has goes by what was recorded.
    let gone = JobSettings { model: "gone-image".into(), ..made("x", false) };
    let mut s = session("fixture.painter", &[], vec![result(OLD, vec![JobSettings { catalog: None, ..gone }])], &catalog(50));
    let found = s.dispatch("library.history", &json!({"canvas": C, "query": "gone-image"})).unwrap();
    assert_eq!(found["generations"][0]["model_name"], "gone-image");
}

#[test]
fn a_very_long_prompt_still_makes_an_answer_a_command_can_give() {
    let long = "\"\n".repeat(200_000);
    let mut s = session("fixture.painter", &[], vec![result(OLD, vec![made(&long, false)])], &catalog(50));
    let said = read(&mut s, OLD, 0);
    let prompt = said.prompt.clone().unwrap();
    assert!(prompt.cut && prompt.text.len() > 160_000);
    crate::commands::validate_json(&serde_json::to_value(&said).unwrap()).unwrap();
}
