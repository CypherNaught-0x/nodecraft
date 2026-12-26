use super::*;
use crate::Session;
use crate::generation_catalog::default_registry;
use crate::provider_setup::{HostEnv, ProviderSetup, Readiness, make, slot_adapter, slot_for};
use crate::secrets::MemoryStore;
use nodecraft_graph::{Canvas, Project};
use nodecraft_nodes::generation::KIND;
use nodecraft_providers::{BoxFuture, Http, HttpRequest, HttpResponse, JobInput, ProviderError, ProviderJob};
use nodecraft_types::ProjectId;
use std::sync::{Arc, Mutex};

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const CARD: NodeId = NodeId::from_bytes([2; 16]);
const COMFY: NodeId = NodeId::from_bytes([3; 16]);
const MAIN: &str = "sk-main-fixture";
const STUDIO: &str = "sk-studio-fixture";

fn key(provider: &str, name: &str, url: Option<&str>) -> NamedKey {
    NamedKey { provider: provider.into(), name: name.into(), url: url.map(Into::into) }
}

fn with(keys: Vec<NamedKey>) -> ProviderSettings {
    ProviderSettings { keys, ..Default::default() }
}

/// A card on OpenAI's images and one on ComfyUI.
fn session() -> Session {
    let mut project = Project::new(ProjectId::from_bytes([0; 16]), "Keys").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let (kinds, catalog) = default_registry().unwrap();
    let openai = catalog.models(KIND).find(|model| model.provider == "openai-images").unwrap().id.clone();
    for (id, model) in [(CARD, openai), (COMFY, "comfyui.sdxl".to_owned())] {
        let values = [("model".into(), Value::Text(model)), ("prompt".into(), Value::Text("A pier".into()))].into();
        let node = kinds.get(KIND).unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        Change::AddNode { canvas: C, node }.apply(&mut project).unwrap();
    }
    Session::new(project).unwrap()
}

fn card(s: &Session) -> &Node {
    s.document().canvases().get(&C).unwrap().nodes().get(&CARD).unwrap()
}

/// Notes where each request goes and with which key.
#[derive(Default)]
struct Wire(Mutex<Vec<(String, String)>>);
impl Http for Wire {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        self.send_no_redirect(request)
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let key = request.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("authorization")).map(|(_, value)| value.clone()).unwrap_or_default();
        self.0.lock().unwrap().push((request.url, key));
        Box::pin(async { Ok(HttpResponse { status: 401, headers: vec![], body: b"{}".to_vec() }) })
    }
}

fn store(entries: &[(&str, &str)]) -> MemoryStore {
    let store = MemoryStore::default();
    for (account, key) in entries {
        store.set(&Account::new(account).unwrap(), &Secret::new(key).unwrap()).unwrap();
    }
    store
}

fn env<'a>(keys: &'a MemoryStore, wire: &Arc<Wire>, settings: &'a ProviderSettings) -> HostEnv<'a> {
    HostEnv { keys, http: wire.clone(), settings, now_ms: Arc::new(|| 0), progress: None }
}

#[test]
fn a_card_picks_a_key_and_undo_puts_it_back() {
    let mut s = session();
    let pick = json!({"canvas": C, "id": CARD, "key": "studio"});
    assert_eq!(s.dispatch("provider.key.use", &pick).unwrap(), json!({"changed": true}));
    assert_eq!(s.dispatch("provider.key.use", &pick).unwrap(), json!({"changed": false}));
    assert_eq!(slot_for("openai-images", card(&s), &ProviderSettings::default()), "openai-images@studio", "also when it isn't in settings");
    assert_eq!(slot_for("replicate", card(&s), &ProviderSettings::default()), "replicate", "it is not another provider's");
    s.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": null})).unwrap();
    assert_eq!(slot_for("openai-images", card(&s), &ProviderSettings::default()), "openai-images");
    s.dispatch("edit.undo", &Json::Null).unwrap();
    assert_eq!(asked("openai", card(&s)).as_deref(), Some("studio"));
}

#[test]
fn other_cards_and_bad_names_are_refused() {
    let mut s = session();
    let revision = s.revision();
    for request in [
        json!({"canvas": C, "id": COMFY, "key": "studio"}),
        json!({"canvas": C, "id": CARD, "key": ""}),
        json!({"canvas": C, "id": CARD, "key": "Studio key"}),
        json!({"canvas": C, "id": CARD, "key": "a:b"}),
        json!({"canvas": C, "id": CARD, "key": "x".repeat(MAX_KEY_NAME + 1)}),
        json!({"canvas": C, "id": CARD}),
    ] {
        assert_eq!(s.dispatch("provider.key.use", &request).unwrap_err().kind, ErrorKind::InvalidInput, "{request}");
    }
    assert_eq!(s.revision(), revision);
}

/// Neither key reaches the other's server, and a key without an address goes to the provider's own API
/// even where the main key goes elsewhere.
#[test]
fn each_key_goes_to_its_own_address_only() {
    let mut settings = with(vec![key("openai", "studio", Some("https://studio.example/v1")), key("openai", "plain", None)]);
    settings.base_urls.insert("openai-images".into(), BaseUrlEntry::Text("https://main.example/v1".into()));
    settings.base_urls.insert("openai".into(), BaseUrlEntry::Text("https://main.example/v1".into()));
    let keys = store(&[("openai", MAIN), ("openai:key:studio", STUDIO), ("openai:key:plain", "sk-plain-fixture")]);
    let wire = Arc::new(Wire::default());
    let job = ProviderJob {
        model: "gpt-image-2.5-sunburst-2026-09-08".into(),
        params: Default::default(),
        inputs: vec![JobInput::Text { role: "prompt".into(), text: "A pier".into() }],
        idempotency_key: "one".into(),
    };
    for (slot, host, key) in [
        ("openai-images", "https://main.example/v1/", MAIN),
        ("openai-images@studio", "https://studio.example/v1/", STUDIO),
        ("openai-images@plain", "https://api.openai.com/v1/", "sk-plain-fixture"),
    ] {
        let provider = make(slot, &env(&keys, &wire, &settings)).unwrap_or_else(|why| panic!("{slot}: {why:?}"));
        assert_eq!(provider.id(), slot_adapter(slot));
        let _ = futures::executor::block_on(provider.submit(&job));
        let sent = std::mem::take(&mut *wire.0.lock().unwrap());
        assert!(!sent.is_empty() && sent.iter().all(|(url, auth)| url.starts_with(host) && auth == &format!("Bearer {key}")), "{slot}: {sent:?}");
    }
}

#[test]
fn a_named_litellm_key_has_its_own_server_or_the_main_one() {
    let mut settings = with(vec![key("litellm", "lab", Some("https://lab.example")), key("litellm", "second", None)]);
    settings.litellm_url = Some("https://main.example".into());
    let url = |slot: &str| settings_for(slot, &settings).unwrap().litellm_url.clone();
    assert_eq!(url("litellm-images@lab").as_deref(), Some("https://lab.example"));
    assert_eq!(url("litellm@second").as_deref(), Some("https://main.example"));
    assert_eq!(url("litellm").as_deref(), Some("https://main.example"));
}

/// Never the provider's own key instead: that would bill another account.
#[test]
fn a_card_whose_key_is_missing_is_refused() {
    let keys = store(&[("openai", MAIN)]);
    let wire = Arc::new(Wire::default());
    let refused = |settings: &ProviderSettings| match make("openai-images@studio", &env(&keys, &wire, settings)) {
        Err(why) => why,
        Ok(_) => panic!("it ran"),
    };
    let gone = refused(&ProviderSettings::default());
    assert!(matches!(&gone, Readiness::NotSetUp(why) if why.contains("no OpenAI key called “studio”")), "{gone:?}");
    let empty = refused(&with(vec![key("openai", "studio", None)]));
    assert!(matches!(&empty, Readiness::NeedsKey { account } if account == "openai:key:studio"), "{empty:?}");
    assert!(crate::provider_setup::make("nobody@studio", &env(&keys, &wire, &with(vec![]))).is_err());
}

#[test]
fn a_key_runs_as_its_own_provider_instance_and_its_jobs_find_it_again() {
    let settings = with(vec![key("openai", "studio", None)]);
    let keys = store(&[("openai", MAIN), ("openai:key:studio", STUDIO)]);
    let wire = Arc::new(Wire::default());
    let mut setup = ProviderSetup::default();
    for slot in ["openai-images", "openai-images@studio"] {
        assert_eq!(setup.ensure(slot, |slot| make(slot, &env(&keys, &wire, &settings))), &Readiness::Ready, "{slot}");
    }
    let routing = setup.routing_for([(CARD, "openai-images"), (COMFY, "openai-images@studio")], &settings).unwrap();
    let targets = routing.targets();
    let (main, studio) = (targets.get(CARD, "openai-images").unwrap(), targets.get(COMFY, "openai-images").unwrap());
    assert_eq!(main.instance(), None);
    let instance = studio.instance().unwrap();
    assert_eq!(slot_of_instance("openai-images", instance, &settings).as_deref(), Some("openai-images@studio"));
    assert_eq!(slot_of_instance("openai-images", instance, &ProviderSettings::default()), None, "one removed leaves its jobs waiting");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hostile_entries_are_skipped_and_the_rest_kept() {
    use crate::settings::{Location, open};
    let read = |text: &str| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), text).unwrap();
        open(Location::Dir(dir.path().to_path_buf())).0.get().providers.clone()
    };
    let entry = |provider: &str, name: &str, url: &str| format!("[[providers.keys]]\nprovider = {provider}\nname = \"{name}\"\nurl = \"{url}\"\n");
    let entries = [
        entry("\"openai\"", "studio", "https://one.example/v1"),
        entry("\"openai\"", "studio", "https://two.example/v1"),
        entry("\"openai\"", "../other", ""),
        entry("\"nobody\"", "studio", ""),
        entry("7", "studio", ""),
    ];
    let settings = read(&format!("[providers]\nlitellm_url = \"https://litellm.example\"\n{}", entries.concat()));
    let names: Vec<_> = named_keys(&settings).into_iter().map(|key| (key.name.as_str(), key.url.as_deref())).collect();
    assert_eq!(names, [("studio", Some("https://one.example/v1"))]);
    assert_eq!(settings.litellm_url.as_deref(), Some("https://litellm.example"));
    let settings = read("[providers]\nlitellm_url = \"https://litellm.example\"\nkeys = 3\n");
    assert!(settings.keys.is_empty() && settings.litellm_url.is_some());
    let many = with((0..100).map(|n| key("openai", &format!("k{n}"), None)).collect());
    assert_eq!(named_keys(&many).len(), MAX_NAMED_KEYS);
}

#[test]
fn accounts_and_slots_split_only_where_a_name_is() {
    assert_eq!(split_account("openai:key:studio"), Some(("openai", "studio")));
    for account in ["openai", "openai:key:", "openai:key:A b", "bedrock:key:x", "bedrock:aws-access-key-id", "comfyui:key:8188", "openrouter:key:x"] {
        assert_eq!(split_account(account), None, "{account}");
    }
    assert_eq!(split_slot("comfyui@key"), None);
    assert_eq!(split_slot("openai-images@studio"), Some(("openai-images", "studio")));
    for account in ["openai", "azure-openai", "google-cloud", "litellm"] {
        assert!(Account::new(&account_of(account, &"x".repeat(MAX_KEY_NAME))).is_ok());
    }
}

/// `keys.test` checks a key where its runs send it, and nowhere when its entry is gone.
#[test]
fn a_named_key_is_checked_at_its_own_address() {
    use crate::custom_endpoints::{account_base_url, account_redirected};
    let mut settings = with(vec![key("openai", "studio", Some("https://studio.example/v1")), key("openai", "plain", None)]);
    settings.base_urls.insert("openai".into(), BaseUrlEntry::Text("https://main.example/v1".into()));
    let base = |account: &str| account_base_url(&settings, account).map(|url| url.as_str().to_owned());
    assert_eq!(base("openai:key:studio").as_deref(), Some("https://studio.example/v1"));
    assert_eq!((account_redirected(&settings, "openai:key:plain"), base("openai:key:plain")), (false, None));
    assert_eq!((account_redirected(&settings, "openai:key:gone"), base("openai:key:gone")), (true, None));
}

/// LiteLLM's own key is optional; a named one says whose account it is.
#[test]
fn a_named_litellm_key_that_is_missing_refuses_the_card() {
    let mut settings = with(vec![key("litellm", "lab", Some("https://lab.example"))]);
    settings.litellm_url = Some("https://main.example".into());
    let wire = Arc::new(Wire::default());
    let empty = store(&[]);
    for adapter in ["litellm", "litellm-images"] {
        assert!(make(adapter, &env(&empty, &wire, &settings)).is_ok(), "{adapter}: the main one needs none");
        let refused = make(&slot(adapter, "lab"), &env(&empty, &wire, &settings)).err();
        assert!(matches!(&refused, Some(Readiness::NeedsKey { account }) if account == "litellm:key:lab"), "{refused:?}");
        assert!(make(&slot(adapter, "lab"), &env(&store(&[("litellm:key:lab", STUDIO)]), &wire, &settings)).is_ok(), "{adapter}");
    }
}

/// Every provider's adapters agree with its account on the key a card asks for.
#[test]
fn a_card_asks_for_the_same_key_by_adapter_and_by_account() {
    let mut node = card(&session()).clone();
    let named = custom_endpoints::PROVIDERS.iter().map(|entry| entry.provider).chain(["litellm", "litellm-images", "azure-openai", "google-veo"]);
    for adapter in named {
        let own = key_account(adapter).unwrap();
        node.config.insert(KEY_CONFIG.into(), Value::Text(format!("{own}:studio")));
        assert_eq!((asked(adapter, &node).as_deref(), asked_of(own, &node).as_deref()), (Some("studio"), Some("studio")), "{adapter}");
    }
}

/// Who pays for a result isn't part of what it is: nothing is paid for again.
#[test]
fn another_key_makes_no_result_stale() {
    let mut s = session();
    let hash = |s: &Session| nodecraft_exec::staleness::input_hash(s.document().canvases().get(&C).unwrap(), s.kinds(), CARD).unwrap();
    let before = hash(&s);
    s.dispatch("provider.key.use", &json!({"canvas": C, "id": CARD, "key": "studio"})).unwrap();
    assert_eq!(hash(&s), before);
}
