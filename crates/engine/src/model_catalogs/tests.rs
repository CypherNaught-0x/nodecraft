//! Reading a LiteLLM server's models from fixture replies; nothing here reaches a network.
use super::*;
use crate::secrets::MemoryStore;
use crate::settings::ProviderSettings;
use futures::executor::block_on;
use nodecraft_catalog::Pricing;
use nodecraft_nodes::generation::{KIND, TEXT_KIND};
use nodecraft_providers::{BoxFuture, Http, HttpResponse, JobInput, ProviderError, ProviderJob};
use std::sync::{Arc, Mutex};

const SERVER: &str = "https://proxy.example/llm";
const KEY: &str = "sk-litellm-list-fixture-not-real";

/// Answers each path under the server with its fixture and keeps what was asked.
struct Wire {
    replies: Vec<(&'static str, u16, Vec<u8>)>,
    asked: Mutex<Vec<HttpRequest>>,
}

impl Http for Wire {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("a redirect could carry the key elsewhere")
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let path = request.url.strip_prefix(SERVER).unwrap_or_else(|| panic!("asked {}", request.url)).to_owned();
        self.asked.lock().unwrap().push(request);
        let reply = self.replies.iter().find(|(at, ..)| *at == path).map(|(_, status, body)| (*status, body.clone()));
        Box::pin(async move {
            let (status, body) = reply.ok_or_else(|| ProviderError::new(nodecraft_providers::ErrorKind::Network, format!("connection refused {KEY}")))?;
            Ok(HttpResponse { status, headers: Vec::new(), body })
        })
    }
}

fn wire(replies: &[(&'static str, u16, Value)]) -> Arc<Wire> {
    let replies = replies.iter().map(|(path, status, body)| (*path, *status, serde_json::to_vec(body).unwrap())).collect();
    Arc::new(Wire { replies, asked: Mutex::default() })
}

fn at(url: &str) -> ProviderSettings {
    ProviderSettings { litellm_url: Some(url.into()), ..Default::default() }
}

fn keys(key: Option<&str>) -> MemoryStore {
    let keys = MemoryStore::default();
    if let Some(key) = key {
        use nodecraft_providers::secrets::SecretStore;
        keys.set(&Account::new("litellm").unwrap(), &Secret::new(key).unwrap()).unwrap();
    }
    keys
}

fn read_with(wire: &Arc<Wire>, settings: &ProviderSettings, key: Option<&str>) -> Fetched {
    let keys = keys(key);
    block_on(fetch(&HostEnv { keys: &keys, http: wire.clone(), settings, now_ms: Arc::new(|| 0), progress: None }))
}

fn read(wire: &Arc<Wire>) -> Fetched {
    read_with(wire, &at(SERVER), Some(KEY))
}

fn only(mut fetched: Fetched) -> Listing {
    assert_eq!((fetched.sources.len(), fetched.read.len()), (1, 1));
    fetched.read.remove(0).listing
}

fn main_source(server: &str) -> Source {
    Source { key: None, server: Some(server.into()) }
}

fn of_main(server: &str, listing: Listing) -> Fetched {
    Fetched { sources: vec![main_source(server)], read: vec![Read { source: main_source(server), listing }] }
}

fn listed(fetched: Fetched) -> Models {
    match only(fetched) {
        Listing::Listed(models) => models,
        other => panic!("{other:?}"),
    }
}

fn failed(fetched: Fetched) -> Error {
    match only(fetched) {
        Listing::Failed(error) => error,
        other => panic!("{other:?}"),
    }
}

fn names(names: &[&str]) -> Value {
    json!({"object": "list", "data": names.iter().map(|id| json!({"id": id, "object": "model", "owned_by": "openai"})).collect::<Vec<_>>()})
}

fn session() -> Session {
    Session::new(nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([7; 16]), "P").unwrap()).unwrap()
}

/// (name, provider) of each model.
fn kinds(models: &Models) -> Vec<(&str, &str)> {
    models.models.iter().map(|model| (model.provider_model.as_str(), model.provider.as_str())).collect()
}

/// A server as an admin key sees it.
fn studio() -> Arc<Wire> {
    wire(&[
        ("/v1/models", 200, names(&["gpt-5-mini", "team/flux-pro", "picture-maker", "embedder", "openai/*", "gpt-5-mini"])),
        (
            "/model/info",
            200,
            json!({"data": [
                {"model_name": "gpt-5-mini", "litellm_params": {"model": "openai/gpt-5-mini", "api_key": "sk-upstream-fixture"},
                 "model_info": {"mode": "chat", "input_cost_per_token": 2.5e-7, "output_cost_per_token": 2e-6, "max_output_tokens": 4096.0, "supports_vision": true}},
                {"model_name": "team/flux-pro", "model_info": {"mode": "image_generation", "output_cost_per_image": 0.04}},
                {"model_name": "picture-maker", "model_info": {"mode": "image_generation"}},
                {"model_name": "embedder", "model_info": {"mode": "embedding"}},
                {"model_name": "someone-elses", "model_info": {"mode": "chat"}}
            ]}),
        ),
    ])
}

#[test]
fn listed_models_go_to_the_card_that_runs_their_kind() {
    let wire = studio();
    let found = listed(read(&wire));
    assert_eq!(kinds(&found), [("gpt-5-mini", "litellm"), ("team/flux-pro", "litellm-images"), ("picture-maker", "litellm-images")]);
    assert_eq!((found.text, found.image, found.skipped, found.guessed), (1, 2, 1, 0));
    let chat = &found.models[0];
    assert_eq!(chat.modes.len(), 2, "it reads images too");
    let listed = |name: &str| found.prices.get(name).and_then(|price| price.headline()).map(|parts| parts.join(" "));
    assert_eq!(listed("gpt-5-mini").as_deref(), Some("0.25 / 2.00 USD per 1M tokens in / out"));
    assert_eq!((listed("team/flux-pro").as_deref(), listed("picture-maker")), (Some("0.04 USD per image"), None));
    assert!(found.models.iter().all(|model| !model.description.contains("USD")), "another key's server may list another price");
    assert_eq!(chat.params.params[0].default, Some(nodecraft_types::Value::Unsigned(nodecraft_types::Unsigned(4096))));
    assert!(found.models.iter().all(|model| matches!(model.pricing, Pricing::ByUsage { .. })), "the server's prices quote nothing");

    let mut session = session();
    let curated = |session: &Session| session.generation_catalog().unwrap().models(KIND).filter(|m| m.provider != "litellm-images").count();
    let before = curated(&session);
    let report = finish(&mut session, 4, read(&wire));
    assert_eq!((report.id, report.text, report.image, report.skipped, report.left_out, report.error.as_deref()), (4, 1, 2, 1, 0, None));
    assert_eq!(report.summary(), "LiteLLM: 1 text and 2 image models; 1 of other kinds aren't offered");
    let catalog = session.generation_catalog().unwrap();
    assert!(catalog.model(KIND, "litellm.team/flux-pro").is_some() && catalog.model(TEXT_KIND, "litellm.gpt-5-mini").is_some());
    assert!(catalog.model(TEXT_KIND, "litellm.team/flux-pro").is_none() && catalog.model(KIND, "litellm.gpt-5-mini").is_none());
    assert_eq!(curated(&session), before, "the models NodeCraft ships stay");
    let status = session.dispatch("models.catalog_status", &json!({})).unwrap();
    assert_eq!((&status["last"]["image"], &status["last"]["error"]), (&json!(2), &Value::Null));
    assert!(!status.to_string().contains("sk-"), "{status}");
}

#[test]
fn the_key_goes_only_to_its_own_server_in_a_header() {
    let wire = studio();
    listed(read(&wire));
    let asked = wire.asked.lock().unwrap();
    assert_eq!(asked.iter().map(|request| request.url.as_str()).collect::<Vec<_>>(), [format!("{SERVER}/v1/models"), format!("{SERVER}/model/info")]);
    for request in asked.iter() {
        assert!(request.headers.iter().any(|(name, value)| name == "Authorization" && value == &format!("Bearer {KEY}")));
        assert!(!format!("{request:?}").contains(KEY));
    }
    drop(asked);

    // Over http:// to a public host the key would be readable on the way.
    let plain = failed(read_with(&wire, &at("http://proxy.example/llm"), Some(KEY)));
    assert!(plain.message.contains("https://"), "{}", plain.message);
}

/// A virtual key may be refused `/model/info`, or both lists of details.
#[test]
fn a_key_that_may_not_read_details_still_gets_its_models() {
    let refused = json!({"error": {"message": format!("key {KEY} is not allowed")}});
    let group = json!({"data": [
        {"model_group": "house-style", "mode": "image_generation", "providers": ["openai"]},
        // What LiteLLM answers for a model it doesn't know.
        {"model_group": "team/flux-pro", "mode": "chat", "input_cost_per_token": null, "output_cost_per_token": null},
        {"model_group": "writer", "mode": null, "supported_endpoints": ["/v1/chat/completions"]},
        {"model_group": "voice", "mode": "audio_speech"}
    ]});
    let models = names(&["house-style", "team/flux-pro", "writer", "voice"]);
    let found = listed(read(&wire(&[("/v1/models", 200, models.clone()), ("/model/info", 403, refused.clone()), ("/model_group/info", 200, group)])));
    assert_eq!(kinds(&found), [("house-style", "litellm-images"), ("team/flux-pro", "litellm-images"), ("writer", "litellm")]);
    assert_eq!((found.skipped, found.guessed), (1, 1), "only the unknown one went by its name");

    let found = listed(read(&wire(&[("/v1/models", 200, models), ("/model/info", 403, refused.clone()), ("/model_group/info", 403, refused)])));
    assert_eq!(kinds(&found), [("house-style", "litellm"), ("team/flux-pro", "litellm-images"), ("writer", "litellm"), ("voice", "litellm")]);
    assert_eq!(found.guessed, 4);
    assert!(found.models.iter().all(|model| model.description.contains("went by its name")), "each says so");
}

#[test]
fn a_name_is_shown_without_characters_that_make_it_read_as_another() {
    let found = listed(read(&wire(&[("/v1/models", 200, names(&["gpt\u{202e}-5\u{200b}"]))])));
    let model = found.models.first().unwrap();
    assert_eq!((model.label.as_str(), model.provider_model.as_str()), ("gpt-5", "gpt\u{202e}-5\u{200b}"), "the server is asked for what it listed");
}

#[test]
fn a_model_of_unknown_kind_goes_by_its_name() {
    let kind = |name: &str| {
        let found = listed(read(&wire(&[("/v1/models", 200, names(&[name]))])));
        found.models.first().map(|model| model.provider.clone())
    };
    for name in ["gpt-image-2", "openai/dall-e-3", "black-forest-labs/FLUX.2-pro", "vertex_ai/imagen-4.0", "gemini-3-pro-image-preview", "stable-diffusion-3.5"]
    {
        assert_eq!(kind(name).as_deref(), Some("litellm-images"), "{name}");
    }
    for name in ["gpt-5", "claude-opus", "local-free-model", "imagination-7b-chat", "influx-helper"] {
        assert_eq!(kind(name).as_deref(), Some("litellm"), "{name}");
    }
    for name in ["text-embedding-3-large", "whisper-1", "tts-1-hd", "sora-2", "veo-3.1", "rerank-v3"] {
        assert_eq!(kind(name), None, "{name}");
    }
}

#[test]
fn what_went_wrong_is_said_without_the_key() {
    let html = Arc::new(Wire { replies: vec![("/v1/models", 200, format!("<html>{KEY}</html>").into_bytes())], asked: Mutex::default() });
    let echo = json!({"error": {"message": format!("Received API Key = {KEY}")}});
    let cases = [
        (wire(&[]), ErrorKind::Network, "can't be reached"),
        (wire(&[("/v1/models", 401, echo.clone())]), ErrorKind::Authentication, "refused the key (HTTP 401)"),
        (wire(&[("/v1/models", 403, echo.clone())]), ErrorKind::Authentication, "refused the key (HTTP 403)"),
        (wire(&[("/v1/models", 404, json!({}))]), ErrorKind::NotFound, "no LiteLLM API at this address"),
        (wire(&[("/v1/models", 302, json!({}))]), ErrorKind::Network, "redirected"),
        (wire(&[("/v1/models", 500, echo.clone())]), ErrorKind::Network, "couldn't answer (HTTP 500)"),
        (wire(&[("/v1/models", 200, json!({"object": "list"}))]), ErrorKind::InvalidInput, "isn't a model list"),
        (html, ErrorKind::InvalidInput, "isn't a model list"),
    ];
    for (wire, kind, says) in cases {
        let error = failed(read(&wire));
        assert_eq!(error.kind, kind, "{}", error.message);
        assert!(error.message.contains(says), "{}", error.message);
        assert!(!format!("{error:?}").contains(KEY), "{error:?}");
        let mut session = session();
        let summary = finish(&mut session, 1, read(&wire)).summary();
        assert!(summary.starts_with("LiteLLM's models couldn't be read: ") && !summary.contains(KEY), "{summary}");
    }
    let without = failed(read_with(&wire(&[("/v1/models", 401, echo)]), &at(SERVER), None));
    assert!(without.message.contains("needs a key"), "{}", without.message);
    let error = failed(read_with(&wire(&[]), &at(&format!("https://me:{KEY}@proxy.example")), None));
    assert!(!error.message.contains(KEY), "{}", error.message);
}

#[test]
fn hostile_lists_are_skipped_entry_by_entry() {
    let long = "x".repeat(MAX_REPLY_BYTES / 1000);
    let data = json!({"data": [null, 7, [], {"id": null}, {"id": ""}, {"id": "a\u{0}b"}, {"id": long}, {"id": "a/../b"}, {"id": "//"}, {"id": "Fine:Model"}, {"id": "fine.model"}]});
    let info = json!({"data": [null, {"model_name": 3}, {"model_name": "Fine:Model"}, {"model_name": "Fine:Model", "model_info":
        {"mode": ["chat"], "max_output_tokens": -4, "input_cost_per_token": "NaN", "output_cost_per_token": 1e300, "supported_endpoints": {"a": 1}}}]});
    let found = listed(read(&wire(&[("/v1/models", 200, data), ("/model/info", 200, info)])));
    assert!(found.models.iter().any(|model| model.id == "litellm.fine.model" && model.provider_model == "Fine:Model"));
    let mut session = session();
    let report = finish(&mut session, 1, of_main(SERVER, Listing::Listed(found)));
    assert_eq!((report.text, report.error), (1, None), "two names with one id: the first is offered");

    let many: Vec<String> = (0..5000).map(|n| format!("image-{n}")).collect();
    let found = listed(read(&wire(&[("/v1/models", 200, names(&many.iter().map(String::as_str).collect::<Vec<_>>()))])));
    let report = finish(&mut session, 2, of_main(SERVER, Listing::Listed(found)));
    assert!(report.error.is_none() && report.image > 0 && report.image <= MAX_LISTED && report.left_out > 0, "{report:?}");
}

/// Prices that aren't any hide neither the model nor the prices of the others.
#[test]
fn a_bad_price_is_left_out_and_its_model_offered() {
    for price in [json!(null), json!(0), json!(-0.04), json!("0.04"), json!("NaN"), json!(1e300), json!([1]), json!({"a": 1})] {
        let info = json!({"data": [
            {"model_name": "bad-paint", "model_info": {"mode": "image_generation", "output_cost_per_image": price, "output_cost_per_image_token": price}},
            {"model_name": "bad-writer", "model_info": {"mode": "chat", "input_cost_per_token": price, "output_cost_per_token": price}},
            {"model_name": "good-paint", "model_info": {"mode": "image_generation", "output_cost_per_image": 0.04}}
        ]});
        let found = listed(read(&wire(&[("/v1/models", 200, names(&["bad-paint", "bad-writer", "good-paint"])), ("/model/info", 200, info)])));
        assert_eq!((found.image, found.text, found.guessed), (2, 1, 0), "{price}");
        assert_eq!(found.prices.keys().collect::<Vec<_>>(), ["good-paint"], "{price}");
    }
}

/// LiteLLM spreads one model over deployments: what is shown is one's price, never a mix of two.
#[test]
fn a_model_of_several_deployments_has_the_price_of_the_first_that_lists_one() {
    let info = |prices: Value| json!({"model_name": "paint", "model_info": prices});
    let info = json!({"data": [
        info(json!({"mode": "image_generation", "output_cost_per_image": 0})),
        info(json!({"output_cost_per_image_token": 3e-05})),
        info(json!({"output_cost_per_image": 0.5, "input_cost_per_token": 5e-06}))
    ]});
    let found = listed(read(&wire(&[("/v1/models", 200, names(&["paint"])), ("/model/info", 200, info)])));
    assert_eq!(found.prices["paint"].lines().collect::<Vec<_>>(), ["30.00 USD per 1M image output tokens"]);
}

#[test]
fn a_failed_read_keeps_the_models_and_another_server_drops_them() {
    let mut session = session();
    let offers = |session: &Session| session.generation_catalog().unwrap().model(KIND, "litellm.team/flux-pro").is_some();
    finish(&mut session, 1, read(&studio()));
    assert!(offers(&session));
    let report = finish(&mut session, 2, read(&wire(&[])));
    assert!(offers(&session) && report.error.is_some() && report.image == 2, "{report:?}");
    assert_eq!(last(&session).map(|report| report.id), Some(2));

    let elsewhere = of_main("https://other.example", Listing::Failed(Error::new(ErrorKind::Network, "down")));
    finish(&mut session, 3, elsewhere);
    assert!(!offers(&session), "they were another server's");

    finish(&mut session, 4, read(&studio()));
    let off = read_with(&studio(), &ProviderSettings::default(), Some(KEY));
    let report = finish(&mut session, 5, off);
    assert!(!offers(&session) && !report.configured && report.error.is_none());
}

#[test]
fn a_listed_image_model_runs_on_the_litellm_server_and_not_on_openai() {
    let png = nodecraft_media::encode_png(4, 4, &[90; 4 * 4 * 4], &Default::default()).unwrap();
    use base64::Engine as _;
    let picture = json!({"created": 1, "data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(&png)}]});
    let wire = wire(&[("/v1/images/generations", 200, picture)]);
    let (keys, settings) = (keys(Some(KEY)), at(SERVER));
    let env = HostEnv { keys: &keys, http: wire.clone(), settings: &settings, now_ms: Arc::new(|| 0), progress: None };
    let provider = crate::provider_setup::make("litellm-images", &env).unwrap();
    let job = ProviderJob {
        model: "team/flux-pro".into(),
        params: Default::default(),
        inputs: vec![JobInput::Text { role: "prompt".into(), text: "A blue paper boat".into() }],
        idempotency_key: "one".into(),
    };
    assert!(matches!(block_on(provider.submit(&job)).unwrap(), nodecraft_providers::Submission::Finished(_)));
    let asked = wire.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].url, format!("{SERVER}/v1/images/generations"));
    let body: Value = serde_json::from_slice(&asked[0].body).unwrap();
    assert_eq!(body["model"], "team/flux-pro");
    // OpenAI's own endpoint is as it was.
    assert_eq!((settings.base_urls.len(), crate::provider_setup::key_account("openai-images")), (0, Some("openai")));
}

#[test]
fn an_address_is_kept_as_the_servers_root() {
    for text in ["https://proxy.example", "https://proxy.example/", " https://proxy.example/v1 ", "https://proxy.example/v1/"] {
        assert_eq!(server_root(text).unwrap().as_deref(), Some("https://proxy.example"), "{text}");
    }
    assert_eq!(server_root("http://127.0.0.1:4000/v1").unwrap().as_deref(), Some("http://127.0.0.1:4000"));
    assert_eq!(server_root("  ").unwrap(), None);
    for text in ["/v1", "proxy", "ftp://proxy.example", "https://me:secret@proxy.example", "https://proxy.example?key=secret"] {
        let error = server_root(text).unwrap_err();
        assert!(!error.message.contains("secret"), "{}", error.message);
    }
}

#[test]
fn a_host_without_the_service_says_so() {
    let mut session = session();
    assert_eq!(session.dispatch("models.catalog_refresh", &json!({})).unwrap_err().kind, ErrorKind::Unsupported);
    assert!(session.dispatch("models.catalog_status", &json!({"extra": 1})).is_err());
    assert_eq!(session.dispatch("models.catalog_status", &json!({})).unwrap()["last"], Value::Null);
}

#[path = "named_tests.rs"]
mod named;
