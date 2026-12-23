//! Publishing cards that run on a provider's model. Nothing here contacts a provider.
use super::super::{check, check_stamp, suggestion};
use super::*;
use crate::{
    commands::Resources,
    generation_catalog::GenerationCatalog,
    provider_routing::ProviderRouting,
    run_cmds::RunCatalog,
    settings::{ComfyServer, ProviderSettings},
};
use nodecraft_nodes::{generation, mention};
use std::sync::Arc;

const PAINT: u8 = 0x31;
const FOX: u8 = 0x32;

fn snapshot() -> GenerationCatalog {
    let model = |id: &str, provider: &str, pricing: &str, params: &str| {
        format!(
            r#"
[[model]]
id = "{id}"
provider = "{provider}"
provider_model = "fixture"
label = "Fixture"
description = "Public fixture"
latency_s = 1
quality = 1
pricing = {pricing}
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }}]
{params}
"#
        )
    };
    let param = |name: &str| {
        format!("[[model.params.params]]\nname = \"{name}\"\nlabel = \"{name}\"\ncontrol = {{ type = \"text\", multiline = false, max_bytes = 16 }}\n")
    };
    let params = ["aspect", "light", "mood"].map(param).concat();
    let toml = [
        model("test.paid", "openai", r#"{ type = "per_call", price = "0.04 USD" }"#, &params),
        model("test.free", "openai", r#"{ type = "free" }"#, ""),
        model("test.local", "comfyui", r#"{ type = "free" }"#, ""),
    ];
    GenerationCatalog::new(RunCatalog::new(nodecraft_catalog::Catalog::from_toml(&toml.concat()).unwrap()).unwrap()).unwrap()
}

/// The same project with the picture card on another model.
fn on_model(s: &Session, model: &str) -> Session {
    let mut project = s.document().clone();
    let node = painting(model, "a harbour").document().canvases()[&C].nodes()[&id(PAINT)].clone();
    Change::SetNode { canvas: C, node }.apply(&mut project).unwrap();
    opened(project)
}

fn opened(project: Project) -> Session {
    let snapshot = snapshot();
    let kinds = snapshot.registry().unwrap();
    let mut resources = Resources::default();
    resources.insert(snapshot.run_catalog());
    resources.insert(snapshot);
    Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources)
}

/// A picture card on `model` with `prompt` typed on it, and a text card called Fox beside it.
fn painting(model: &str, prompt: &str) -> Session {
    let kinds = snapshot().registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([9; 16]), "Painting").unwrap();
    let values = [("model".into(), Value::Text(model.into())), ("prompt".into(), Value::Text(prompt.into()))].into();
    let paint = kinds.get(generation::KIND).unwrap().instantiate_instance(id(PAINT), Default::default(), &values).unwrap();
    let mut fox = text(&kinds, FOX, "a red fox");
    fox.title = "Fox".into();
    Changeset::new(vec![
        Change::AddCanvas { canvas: Canvas::new(C, "Canvas") },
        Change::AddNode { canvas: C, node: paint },
        Change::AddNode { canvas: C, node: fox },
    ])
    .apply(&mut project)
    .unwrap();
    opened(project)
}

fn set(s: &mut Session, node: u8, name: &str, value: &str) {
    s.dispatch("node.param_set", &json!({"canvas": C, "id": id(node), "name": name, "value": Value::Text(value.into())})).unwrap();
}

fn checked(s: &mut Session) -> Json {
    s.dispatch("technique.check", &json!({"canvas": C, "technique": T, "name": "Painting", "outputs": [{"node": id(PAINT)}]})).unwrap()
}

fn publish(s: &mut Session, published: CanvasId, params: Json) {
    let params =
        json!({"canvas": C, "published": published, "seed": id(0x40), "technique": T, "name": "Painting", "outputs": [{"node": id(PAINT)}], "params": params});
    s.dispatch("technique.publish", &params).unwrap();
}

#[test]
fn a_card_whose_provider_is_not_set_up_can_be_published_and_priced() {
    let mut s = painting("test.paid", "a harbour");
    // A new session has set up no provider: that waits for the first run.
    let said = checked(&mut s);
    assert_eq!((said["ok"].clone(), said["jobs"].clone()), (json!(true), json!(1)), "{said}");
    assert_eq!((said["price"]["totals"].clone(), said["price"]["complete"].clone()), (json!({}), json!(false)), "not a price, and not free: {said}");
    // The app knows the settings, so it can say what a run will cost.
    let draft = suggestion(&s, C, Vec::new(), None).unwrap().draft;
    let price = |s: &Session, settings: &ProviderSettings| {
        let price = check(s, &draft, settings).unwrap().price.unwrap();
        (price.totals.iter().map(|amount| amount.micros).collect::<Vec<_>>(), price.complete)
    };
    assert_eq!(price(&s, &ProviderSettings::default()), (vec![40_000], true));
    // Free is only said when it is known to be: not at an address of the person's own, and not of
    // a ComfyUI card without a server.
    let custom = ProviderSettings { base_urls: [("openai".to_owned(), "https://gateway.example/v1".into())].into(), ..Default::default() };
    let s = on_model(&s, "test.free");
    assert_eq!(price(&s, &ProviderSettings::default()), (vec![], true));
    assert_eq!(price(&s, &custom), (vec![], false));
    let mut s = on_model(&s, "test.local");
    assert_eq!(price(&s, &ProviderSettings::default()), (vec![], false));
    let local = ProviderSettings { comfyui: vec![ComfyServer::new("Studio", "http://127.0.0.1:8188")], ..Default::default() };
    assert_eq!(price(&s, &local), (vec![], true));
    publish(&mut s, V1, json!([]));
    assert!(s.document().canvases().contains_key(&V1));
}

#[test]
fn what_a_check_was_based_on_changes_with_the_document_the_catalog_and_the_providers() {
    let mut s = painting("test.paid", "a harbour");
    let first = check_stamp(&s);
    assert_eq!(check_stamp(&s), first, "asking changes nothing");
    set(&mut s, PAINT, "prompt", "a forest");
    let edited = check_stamp(&s);
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(nodecraft_provider_testkit::mock::MockProvider::standard())).unwrap();
    routing.select(id(PAINT), "mock", binding.target()).unwrap();
    s.set_provider_routing(routing).unwrap();
    let routed = check_stamp(&s);
    s.keep_provider_quotes(None, 1, Vec::new());
    let quoted = check_stamp(&s);
    s.swap_resource(Some(snapshot().run_catalog()));
    let priced = check_stamp(&s);
    let all = [first, edited, routed, quoted, priced];
    assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len());
}

#[test]
fn a_mention_is_refused_until_its_card_is_wired_into_the_prompt() {
    let mut s = painting("test.paid", &format!("like {}", mention::token("Fox", id(FOX))));
    let problems = problems(&checked(&mut s));
    assert!(problems.len() == 1 && problems[0].contains("Wire that card into it"), "its copy would mention nothing: {problems:?}");
    s.dispatch("edge.connect", &json!({"canvas": C, "edge": {"id": EdgeId::from_bytes([0x33; 16]), "from": {"node": id(FOX), "port": "out"}, "to": {"node": id(PAINT), "port": "prompt"}, "order": 0}}))
        .unwrap();
    let said = checked(&mut s);
    assert_eq!(said["ok"], json!(true), "the wire replaces what was typed, as the message says: {said}");
    publish(&mut s, V1, json!([]));
    let copy = |s: &Session| s.document().canvases()[&V1].nodes().values().find(|node| node.kind == generation::KIND).unwrap().clone();
    assert_eq!(copy(&s).params.get("prompt"), None, "the unused text stays behind");
    assert!(s.document().canvases()[&C].nodes()[&id(PAINT)].params.contains_key("prompt"), "and stays on the card, for when the wire is taken off");
    assert_eq!(checked(&mut s)["changes"], json!([]), "which is no change");
    // An Element is mentioned by name: it comes along.
    let mut s = painting("test.paid", "like @Fox");
    assert_eq!(checked(&mut s)["ok"], json!(true));
}

#[test]
fn a_setting_its_card_no_longer_has_is_named() {
    let mut s = painting("test.paid", "a harbour");
    publish(&mut s, V1, json!([{"node": id(PAINT), "param": "aspect", "name": "Shape"}, {"node": id(PAINT), "param": "prompt", "name": "Prompt"}]));
    let s = on_model(&s, "test.free");
    let next = suggestion(&s, C, Vec::new(), Some(T)).unwrap();
    assert_eq!(next.missing, ["Shape"], "its card is still here, but on a model without it");
    assert_eq!(next.draft.params.iter().map(|param| param.name.as_str()).collect::<Vec<_>>(), ["Prompt"]);
}

#[test]
fn every_prompt_of_many_cards_is_drafted() {
    // More cards than there are choices: their other parameters end somewhere, their prompts don't.
    let mut project = painting("test.paid", "a harbour").document().clone();
    let mut cards = Vec::new();
    for n in 0..60u8 {
        let mut node = project.canvases()[&C].nodes()[&id(PAINT)].clone();
        node.id = id(0x80 + n);
        node.pos.y = f32::from(n) * 100.0;
        cards.push(Change::AddNode { canvas: C, node });
    }
    Changeset::new(cards).apply(&mut project).unwrap();
    let drafted = suggestion(&opened(project), C, Vec::new(), None).unwrap();
    assert!(drafted.params.len() >= 200, "{}", drafted.params.len());
    assert_eq!(drafted.draft.params.len(), 61);
}
