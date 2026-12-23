//! `quote_ahead` answers what `run.quote` answers once the providers are really set up, without
//! setting any up. Nothing here contacts a provider.
#![cfg(not(target_arch = "wasm32"))]

use nodecraft_catalog::Catalog;
use nodecraft_engine::{
    Session,
    commands::{Registry, Resources},
    generation_catalog::GenerationCatalog,
    provider_setup::{HostEnv, ProviderSetup, Readiness, make, slot_for},
    run_cmds::{BudgetState, RunCatalog, quote_ahead},
    secrets::{Account, MemoryStore, Secret, SecretStore},
    settings::{ComfyServer, ProviderSettings},
};
use nodecraft_graph::{Canvas, Change, Project};
use nodecraft_providers::{BoxFuture, Http, HttpRequest, HttpResponse, ProviderError};
use nodecraft_types::{CanvasId, NodeId, ProjectId, Value};
use serde_json::json;
use std::sync::Arc;

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const MODELS: [(&str, &str, &str); 4] = [
    ("test.paid", "openai", r#"{ type = "per_call", price = "0.04 USD" }"#),
    ("test.free", "openai", r#"{ type = "free" }"#),
    ("test.usage", "openai", r#"{ type = "by_usage", currency = "USD" }"#),
    ("test.local", "comfyui", r#"{ type = "free" }"#),
];

fn card(n: usize) -> NodeId {
    NodeId::from_bytes([u8::try_from(n).unwrap() + 10; 16])
}

struct NoNetwork;
impl Http for NoNetwork {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("a price sends nothing")
    }
}

/// One card for each of [`MODELS`].
fn session() -> Session {
    let catalog: String = MODELS
        .map(|(id, provider, pricing)| {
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
"#
            )
        })
        .concat();
    let snapshot = GenerationCatalog::new(RunCatalog::new(Catalog::from_toml(&catalog).unwrap()).unwrap()).unwrap();
    let kinds = snapshot.registry().unwrap();
    let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Prices").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    for (n, (model, ..)) in MODELS.iter().enumerate() {
        let values = [("model".into(), Value::Text((*model).into())), ("prompt".into(), Value::Text("A harbour".into()))].into();
        let node = kinds.get(nodecraft_nodes::generation::KIND).unwrap().instantiate_instance(card(n), Default::default(), &values).unwrap();
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    let mut resources = Resources::default();
    resources.insert(snapshot.clone());
    resources.insert(snapshot.run_catalog());
    resources.insert(BudgetState { budgets: Default::default(), spent: Default::default() });
    Session::with_registries(project, Registry::builtins().unwrap(), kinds).unwrap().with_resources(resources)
}

fn quote_of(n: usize) -> serde_json::Value {
    json!({"canvas": C, "mode": "selected", "nodes": [card(n)]})
}

/// The answer without its token, and whether it had one.
fn answer(mut quote: serde_json::Value) -> (serde_json::Value, bool) {
    let token = quote.as_object_mut().unwrap().remove("token").unwrap();
    (quote, token != json!(""))
}

#[test]
fn a_price_ahead_is_the_price_once_the_providers_stand_ready() {
    let keys = MemoryStore::default();
    for account in ["openai", "comfy-cloud"] {
        keys.set(&Account::new(account).unwrap(), &Secret::new("sk-public-fixture").unwrap()).unwrap();
    }
    let custom = [("openai".to_owned(), "https://gateway.example/v1".into())];
    let plain = ProviderSettings {
        comfyui: vec![ComfyServer::new("Studio", "http://127.0.0.1:8188")],
        install_salt: "0123456789abcdef".repeat(2),
        ..Default::default()
    };
    let cases = [
        ("own API, local server", plain.clone(), [Some("0.04 USD"), Some("free"), None, Some("free")]),
        ("custom address", ProviderSettings { base_urls: custom.into(), ..plain.clone() }, [Some("0.04 USD"), None, None, Some("free")]),
        ("hosted ComfyUI", ProviderSettings { comfyui: vec![ComfyServer::cloud("Studio")], ..plain }, [Some("0.04 USD"), Some("free"), None, None]),
    ];
    for (what, settings, prices) in cases {
        for (n, (model, provider, _)) in MODELS.into_iter().enumerate() {
            let mut session = session();
            let revision = session.revision();
            let (ahead, startable) = answer(quote_ahead(&session, &quote_of(n), &settings).unwrap());
            assert!(!startable, "{what}, {model}: no run can start from it");
            assert_eq!(session.revision(), revision);
            assert!(answer(session.dispatch("run.quote", &quote_of(n)).unwrap()).0["blocked"].is_array(), "{what}, {model}: the session itself stays unrouted");

            let slot = slot_for(provider, &session.document().canvases()[&C].nodes()[&card(n)], &settings);
            let mut setup = ProviderSetup::default();
            let env = HostEnv { keys: &keys, http: Arc::new(NoNetwork), settings: &settings, now_ms: Arc::new(|| 0), progress: None };
            assert_eq!(setup.ensure(&slot, |slot| make(slot, &env)), &Readiness::Ready, "{what}, {model}");
            session.set_provider_routing(setup.routing_for([(card(n), slot.as_str())], &settings).unwrap()).unwrap();
            let (real, startable) = answer(session.dispatch("run.quote", &quote_of(n)).unwrap());
            assert!(startable);
            assert_eq!(ahead, real, "{what}, {model}");
            let price = match (real["complete"].as_bool().unwrap(), real["totals"]["USD"]["text"].as_str()) {
                (true, None) => Some("free"),
                (true, price) => price,
                (false, _) => None,
            };
            assert_eq!(price, prices[n], "{what}, {model}");
            // Once it is routed the same question gets the session's own answer.
            assert_eq!(answer(quote_ahead(&session, &quote_of(n), &settings).unwrap()), (real, false));
        }
    }
}

#[test]
fn a_provider_the_settings_refuse_has_no_price() {
    let session = session();
    let refused = ProviderSettings { base_urls: [("openai".to_owned(), "ftp://gateway.example".into())].into(), ..Default::default() };
    for (settings, n) in [(refused, 0), (ProviderSettings::default(), 3)] {
        let quote = quote_ahead(&session, &quote_of(n), &settings).unwrap();
        assert_eq!((&quote["complete"], &quote["allowed"], &quote["totals"]), (&json!(false), &json!(false), &json!({})), "{quote}");
        assert!(!quote["blocked"].as_array().unwrap().is_empty());
        assert!(!quote.to_string().contains("gateway.example"), "it doesn't echo the address");
    }
    for request in [json!({"canvas": C, "mode": "workflow"}), json!({"canvas": NodeId::from_bytes([9; 16]), "mode": "selected", "nodes": []}), json!(null)] {
        assert!(quote_ahead(&session, &request, &ProviderSettings::default()).is_err(), "{request}");
    }
}

/// What the button that runs what changed says before any provider is set up is what `run.changed`
/// says once each is.
#[test]
fn the_price_ahead_of_what_changed_is_the_price_of_run_changed() {
    let keys = MemoryStore::default();
    keys.set(&Account::new("openai").unwrap(), &Secret::new("sk-public-fixture").unwrap()).unwrap();
    let settings = ProviderSettings { comfyui: vec![ComfyServer::new("Studio", "http://127.0.0.1:8188")], install_salt: "s".into(), ..Default::default() };
    let pending = json!({"canvas": C, "mode": "pending"});
    let mut session = session();
    let revision = session.revision();
    let (ahead, startable) = answer(quote_ahead(&session, &pending, &settings).unwrap());
    assert!(!startable && session.revision() == revision);
    assert_eq!(ahead["steps_total"], json!(MODELS.len()));
    assert_eq!((&ahead["totals"]["USD"]["text"], &ahead["complete"]), (&json!("0.04 USD"), &json!(false)), "one of them is billed by usage");

    let mut setup = ProviderSetup::default();
    let env = HostEnv { keys: &keys, http: Arc::new(NoNetwork), settings: &settings, now_ms: Arc::new(|| 0), progress: None };
    let slots: Vec<String> =
        MODELS.iter().enumerate().map(|(n, (_, provider, _))| slot_for(provider, &session.document().canvases()[&C].nodes()[&card(n)], &settings)).collect();
    for slot in &slots {
        assert_eq!(setup.ensure(slot, |slot| make(slot, &env)), &Readiness::Ready);
    }
    let routes = slots.iter().enumerate().map(|(n, slot)| (card(n), slot.as_str()));
    session.set_provider_routing(setup.routing_for(routes, &settings).unwrap()).unwrap();
    let mut real = session.dispatch("run.changed", &json!({"canvas": C})).unwrap();
    assert_eq!(real.as_object_mut().unwrap().remove("mode"), Some(json!("pending")));
    assert_eq!(answer(real), (ahead, true));
}
