use super::*;
use nodecraft_engine::secrets::{Account, MemoryStore, Secret};
use nodecraft_providers::{BoxFuture, HttpRequest, HttpResponse, JobHandle, JobProgress, ProviderError, ProviderJob, Submission};
use std::sync::Mutex;
struct NeverGenerate(String);
impl Provider for NeverGenerate {
    fn id(&self) -> &str {
        &self.0
    }
    fn submit<'a>(&'a self, _: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        panic!("a provider test must never generate")
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        panic!("a provider test has no paid task")
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
}
struct Wire {
    status: u16,
    url: &'static str,
    requests: Mutex<Vec<HttpRequest>>,
}
const OPENAI: &str = "https://api.openai.com/v1/models";
fn wire(status: u16, url: &'static str) -> Arc<Wire> {
    Arc::new(Wire { status, url, requests: Mutex::default() })
}
/// The settings a check sees, never this machine's own.
fn saved(settings: ProviderSettings) -> ProviderSettingsSource {
    Arc::new(move || vec![settings.clone()])
}
impl Http for Wire {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("credential checks cannot follow redirects")
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        assert_eq!(request.method, nodecraft_providers::HttpMethod::Get);
        assert_eq!(request.url, self.url);
        self.requests.lock().unwrap().push(request);
        let response = HttpResponse { status: self.status, headers: vec![], body: br#"{"data":[],"echo":"cli97-fixture-not-a-key"}"#.to_vec() };
        Box::pin(async { Ok(response) })
    }
}
fn store() -> Arc<MemoryStore> {
    let store = Arc::new(MemoryStore::default());
    for name in ["openai", "fal"] {
        store.set(&Account::new(name).unwrap(), &Secret::new("cli97-fixture-not-a-key").unwrap()).unwrap();
    }
    store
}
#[test]
fn cli97_provider_tests_use_the_real_free_key_command_and_deduplicate_shared_accounts() {
    let http = wire(200, OPENAI);
    let report = run(
        None,
        |id| {
            if ["openai", "openai-images", "openai-audio"].contains(&id) {
                Ok(Arc::new(NeverGenerate(id.into())) as Arc<dyn Provider>)
            } else {
                Err(Readiness::NotSetUp("test fixture".into()))
            }
        },
        store(),
        http.clone(),
        saved(ProviderSettings::default()),
    )
    .unwrap();
    for name in ["openai", "openai-images", "openai-audio"] {
        assert_eq!(report.as_array().unwrap().iter().find(|r| r["id"] == name).unwrap()["state"], "verified");
    }
    assert_eq!(http.requests.lock().unwrap().len(), 1);
    assert!(!report.to_string().contains("cli97-fixture-not-a-key"));
}
#[test]
fn cli97_provider_rejection_is_not_verified_and_unsupported_checks_make_no_requests() {
    let http = wire(401, OPENAI);
    let report =
        run(Some("openai-images"), |id| Ok(Arc::new(NeverGenerate(id.into())) as Arc<dyn Provider>), store(), http.clone(), saved(ProviderSettings::default()))
            .unwrap();
    assert_eq!(report[0]["state"], "failed");
    assert_eq!(http.requests.lock().unwrap().len(), 1, "refused by the provider, not for another reason");
    assert!(!report.to_string().contains("cli97-fixture-not-a-key"));
    let http = wire(200, OPENAI);
    let report =
        run(Some("fal"), |id| Ok(Arc::new(NeverGenerate(id.into())) as Arc<dyn Provider>), store(), http.clone(), saved(ProviderSettings::default())).unwrap();
    assert_eq!(report[0]["state"], "unverifiable");
    assert!(http.requests.lock().unwrap().is_empty());
    assert!(run(Some("missing-provider"), |_| panic!("invalid ids do not read keys"), store(), http, saved(ProviderSettings::default())).is_err());
}
#[test]
fn provider_tests_go_to_the_custom_address_in_the_settings_they_are_given() {
    let http = wire(200, "https://gateway.example/v1/models");
    let settings = ProviderSettings { base_urls: [("openai".to_owned(), "https://gateway.example/v1".into())].into(), ..Default::default() };
    let report = run(Some("openai"), |id| Ok(Arc::new(NeverGenerate(id.into())) as Arc<dyn Provider>), store(), http.clone(), saved(settings)).unwrap();
    assert_eq!(report[0]["state"], "verified");
    assert_eq!(http.requests.lock().unwrap().len(), 1);
}
