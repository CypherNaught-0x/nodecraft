//! A LiteLLM server set up in the API keys panel and its models in the app, with the server's replies
//! and the keychain faked.
use super::*;
use crate::app::tests::harness;
use crate::app::topbar_tests;
use crate::keys::fake::{Call, Keychain};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use nodecraft_engine::secrets::{Account, KeyWorker, MemoryStore, SecretStore, register_key_worker};
use nodecraft_engine::settings::{Location, open};
use nodecraft_nodes::generation::KIND;
use nodecraft_providers::http::{Http, HttpRequest, HttpResponse};
use nodecraft_providers::{BoxFuture, ProviderError};
use std::sync::Mutex;

pub(in crate::app) type App = Harness<'static, NodeCraftApp>;
pub(in crate::app) const KEY: &str = "sk-litellm-panel-fixture-not-real";
const SERVER: &str = "https://litellm.example";

/// A LiteLLM server that takes [`KEY`] only, and notes each address asked and the end of its key.
#[derive(Default)]
pub(in crate::app) struct Server {
    asked: Mutex<Vec<(String, bool)>>,
    models: Mutex<Vec<&'static str>>,
}

impl Http for Server {
    fn send(&self, _: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        panic!("the key must not follow a redirect")
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        let keyed = request.headers.iter().any(|(name, value)| name == "Authorization" && value == &format!("Bearer {KEY}"));
        let names = self.models.lock().unwrap().clone();
        let body = if request.url.ends_with("/v1/models") {
            json!({"data": names.iter().map(|id| json!({"id": id})).collect::<Vec<_>>()})
        } else {
            let mode = |name: &str| if name.contains("paint") { "image_generation" } else { "chat" };
            json!({"data": names.iter().map(|name| json!({"model_name": name, "model_info": {"mode": mode(name)}})).collect::<Vec<_>>()})
        };
        self.asked.lock().unwrap().push((request.url, keyed));
        let status = if keyed { 200 } else { 401 };
        Box::pin(async move { Ok(HttpResponse { status, headers: Vec::new(), body: serde_json::to_vec(&body).unwrap() }) })
    }
}

/// The app with settings in `dir`, `store` as its keychain and a fetch thread over `server`, which
/// reads `memory` for the key.
pub(in crate::app) fn app(dir: &std::path::Path, store: Arc<dyn SecretStore>, memory: Arc<MemoryStore>, server: Arc<Server>) -> App {
    let mut h = harness();
    *h.state_mut() = wired(dir, store, memory, server);
    h
}

fn wired(dir: &std::path::Path, store: Arc<dyn SecretStore>, memory: Arc<MemoryStore>, server: Arc<Server>) -> NodeCraftApp {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let (fetcher, mut service) = ListFetcher::spawn(Box::new(move |settings, tell| {
        let env = HostEnv { keys: memory.as_ref(), http: server.clone(), settings, now_ms: Arc::new(|| 0), progress: None };
        runtime.block_on(model_catalogs::fetch_each(&env, tell));
    }))
    .unwrap();
    let mut services = Services::default();
    services.register(SERVICE, move |request| service(request)).unwrap();
    let (worker, results) = KeyWorker::spawn(store).unwrap();
    register_key_worker(&mut services, worker).unwrap();
    let mut app = NodeCraftApp::with_services(services).unwrap();
    app.store = Some(open(Location::Dir(dir.to_path_buf())).0);
    app.model_lists = Some(fetcher);
    app.key_results = Some(results);
    app
}

pub(in crate::app) fn plain(dir: &std::path::Path) -> (App, Arc<MemoryStore>, Arc<Server>) {
    let (memory, server) = (Arc::new(MemoryStore::default()), Arc::new(Server::default()));
    *server.models.lock().unwrap() = vec!["studio-writer", "studio-paint"];
    (app(dir, memory.clone(), memory.clone(), server.clone()), memory, server)
}

/// Frames as the app runs them: the harness draws only, and what was answered is taken in before.
pub(in crate::app) fn frames(h: &mut App, count: usize) {
    for _ in 0..count {
        let ctx = h.ctx.clone();
        h.state_mut().tick_keys(&ctx);
        h.state_mut().tick_model_lists(&ctx);
        h.step();
    }
}

pub(in crate::app) fn until(h: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    frames(h, 2);
    for _ in 0..600 {
        frames(h, 1);
        if done(h) {
            frames(h, 2);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("{what}: {:?} {:?}", h.state().notice, h.state().keys.rows());
}

fn settled(h: &App) -> bool {
    !h.state().model_lists.as_ref().unwrap().is_waiting() && !h.state().keys.is_waiting()
}

fn offered(h: &App) -> Vec<String> {
    let catalog = h.state().session.generation_catalog().unwrap();
    catalog.models(KIND).filter(|model| model.provider == "litellm-images").map(|model| model.id.trim_start_matches("litellm.").to_owned()).collect()
}

pub(in crate::app) fn type_in(h: &mut App, label: &str, text: &str) {
    h.get_by_label(label).scroll_to_me();
    h.run_steps(12);
    h.get_by_label(label).focus();
    h.run_steps(3);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text(text.into()));
    h.run_steps(3);
}

pub(in crate::app) fn press(h: &mut App, label: &str) {
    h.get_by_role_and_label(Role::Button, label).scroll_to_me();
    h.run_steps(12);
    h.get_by_role_and_label(Role::Button, label).click();
    h.run_steps(3);
}

fn open_form(h: &mut App) {
    h.state_mut().keys.open_for("litellm");
    h.run_steps(8);
}

fn set_up(h: &mut App, address: &str, key: &str) {
    open_form(h);
    type_in(h, "Server address", address);
    type_in(h, "Key", key);
    press(h, "Save");
    until(h, "the models are read", settled);
}

#[test]
fn saving_a_server_and_its_key_offers_its_models_and_leaves_openai_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, memory, server) = plain(dir.path());
    frames(&mut h, 4);
    assert!(server.asked.lock().unwrap().is_empty(), "nothing is asked before a server is set up");
    let before = h.state().provider_settings();
    set_up(&mut h, &format!("{SERVER}/v1/"), KEY);

    assert_eq!(offered(&h), ["studio-paint"]);
    assert!(server.asked.lock().unwrap().iter().all(|(url, keyed)| url.starts_with(SERVER) && *keyed), "{:?}", server.asked.lock().unwrap());
    assert!(memory.get(&Account::new("litellm").unwrap()).unwrap().is_some());
    assert!(memory.get(&Account::new("openai").unwrap()).unwrap().is_none());
    let mut expected = before;
    expected.litellm_url = Some(SERVER.into());
    let saved = open(Location::Dir(dir.path().to_path_buf())).0.get().providers.clone();
    assert_eq!((saved.litellm_url.as_deref(), &saved.base_urls), (Some(SERVER), &expected.base_urls), "written at once, and only that");
    assert!(h.query_by_label("LiteLLM: 1 text and 1 image models").is_some());
    let file = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!file.contains(KEY));
}

#[test]
fn refresh_reads_again_and_a_failure_says_why_and_keeps_the_models() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, memory, server) = plain(dir.path());
    set_up(&mut h, SERVER, KEY);
    server.models.lock().unwrap().push("second-paint");
    press(&mut h, "Refresh models");
    until(&mut h, "read again", settled);
    assert_eq!(offered(&h), ["second-paint", "studio-paint"]);

    memory.delete(&Account::new("litellm").unwrap()).unwrap();
    press(&mut h, "Refresh models");
    until(&mut h, "read again", settled);
    assert_eq!(offered(&h).len(), 2, "the models read before stay");
    assert!(h.query_all_by_label_contains("the server needs a key").count() > 0);

    press(&mut h, "Remove address");
    until(&mut h, "removed", settled);
    assert!(offered(&h).is_empty());
    let saved = open(Location::Dir(dir.path().to_path_buf())).0.get().providers.litellm_url.clone();
    assert_eq!(saved.filter(|url| !url.is_empty()), None);
    assert!(h.query_by_role_and_label(Role::Button, "Refresh models").is_none());
}

#[test]
fn an_address_that_cant_be_used_saves_neither_it_nor_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, memory, server) = plain(dir.path());
    set_up(&mut h, "https://me:secret@litellm.example", KEY);
    assert_eq!(h.state().provider_settings().litellm_url, None);
    assert!(memory.get(&Account::new("litellm").unwrap()).unwrap().is_none());
    assert!(server.asked.lock().unwrap().is_empty());
    assert!(h.query_by_label_contains("enter the LiteLLM server's address").is_some());
}

const OLD: &str = "https://old-litellm.example";

/// The app set up for the server at [`OLD`] with another key, its keychain in the test's hands, and a new
/// address and key just saved in the panel.
fn moving(dir: &std::path::Path) -> (App, Keychain, Arc<Server>) {
    let (store, keychain) = Keychain::new();
    let server = Arc::new(Server::default());
    *server.models.lock().unwrap() = vec!["studio-paint"];
    let mut h = app(dir, store, keychain.memory.clone(), server.clone());
    keychain.memory.set(&litellm(), &nodecraft_engine::secrets::Secret::new("sk-another-servers-fixture").unwrap()).unwrap();
    h.state_mut().store.as_mut().unwrap().update(|settings| settings.providers.litellm_url = Some(OLD.into()));
    until(&mut h, "the old server is read", settled);
    server.asked.lock().unwrap().clear();
    open_form(&mut h);
    type_in(&mut h, "Server address", SERVER);
    type_in(&mut h, "Key", KEY);
    press(&mut h, "Save");
    keychain.entered(Call::Set);
    frames(&mut h, 30);
    (h, keychain, server)
}

fn litellm() -> Account {
    Account::new("litellm").unwrap()
}

fn address(h: &App) -> Option<String> {
    h.state().provider_settings().litellm_url.filter(|url| !url.is_empty())
}

/// The key stored before is another server's: while the new one is on its way to the keychain nothing
/// is sent to either address, by a list or a run, also after a restart.
#[test]
fn a_new_address_waits_for_the_key_saved_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, keychain, server) = moving(dir.path());
    assert_eq!(address(&h), None);
    assert_eq!(open(Location::Dir(dir.path().to_path_buf())).0.get().providers.litellm_url.clone().filter(|url| !url.is_empty()), None);
    assert!(h.query_by_label("Used once the keychain has saved its key").is_some());
    assert!(server.asked.lock().unwrap().is_empty(), "the old key stays home");
    keychain.answer(Ok(()));
    until(&mut h, "the models are read", |h| settled(h) && address(h).is_some());
    assert_eq!(address(&h).as_deref(), Some(SERVER));
    let asked = server.asked.lock().unwrap();
    assert!(!asked.is_empty() && asked.iter().all(|(url, keyed)| url.starts_with(SERVER) && *keyed), "{asked:?}");
    drop(asked);
    assert_eq!(offered(&h), ["studio-paint"]);
}

#[test]
fn a_key_the_keychain_refuses_leaves_the_address_before() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, keychain, server) = moving(dir.path());
    keychain.answer(Err(nodecraft_engine::secrets::SecretError::Failed("denied".into())));
    until(&mut h, "it was answered", |h| settled(h) && address(h).is_some());
    assert_eq!(address(&h).as_deref(), Some(OLD));
    assert!(server.asked.lock().unwrap().iter().all(|(url, _)| url.starts_with(OLD)), "the new server gets no key");
    assert!(h.query_by_label_contains("the address stays as it was").is_some());
}

/// An unlock prompt left open: the row can be used again, but no address is set until the answer comes.
#[test]
fn a_key_that_is_saved_late_still_brings_its_address() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, keychain, server) = moving(dir.path());
    h.state_mut().keys.timeout_s = 0.0;
    frames(&mut h, 30);
    assert!(!h.state().keys.is_waiting() && address(&h).is_none());
    assert!(server.asked.lock().unwrap().is_empty());
    keychain.answer(Ok(()));
    until(&mut h, "it was answered", |h| settled(h) && address(h).is_some());
    assert_eq!(address(&h).as_deref(), Some(SERVER));
    assert!(server.asked.lock().unwrap().iter().all(|(_, keyed)| *keyed));
}

/// A key with no place in the list is refused before the keychain is asked.
#[test]
fn a_key_there_is_no_room_for_leaves_the_address_before() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, memory, server) = plain(dir.path());
    let app = h.state_mut();
    app.store.as_mut().unwrap().update(|settings| settings.providers.litellm_url = Some(OLD.into()));
    for n in 0..nodecraft_engine::settings::KeySettings::MAX_ACCOUNTS {
        app.key_accounts.remember(&Account::new(&format!("other-{n}")).unwrap());
    }
    until(&mut h, "the old server is read", settled);
    set_up(&mut h, SERVER, KEY);
    assert_eq!(address(&h).as_deref(), Some(OLD));
    assert!(memory.get(&litellm()).unwrap().is_none());
    assert!(server.asked.lock().unwrap().iter().all(|(url, _)| url.starts_with(OLD)));
}

/// Where the address can't be written, the key isn't saved either: it would go to the server before.
#[test]
fn settings_that_cant_be_saved_keep_the_key_out_of_the_keychain() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), "schema_version = 9999\n[providers]\nlitellm_url = \"https://old-litellm.example\"\n").unwrap();
    let (mut h, memory, _) = plain(dir.path());
    assert!(h.state().store.as_ref().unwrap().is_read_only());
    set_up(&mut h, SERVER, KEY);
    assert!(memory.get(&litellm()).unwrap().is_none());
    assert!(h.query_by_label_contains("nothing was saved").is_some());
}

#[test]
fn a_new_address_without_a_key_says_that_the_stored_one_goes_there() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, ..) = plain(dir.path());
    set_up(&mut h, SERVER, KEY);
    let says = "The stored key will be sent to this server";
    assert!(h.query_by_label_contains(says).is_none());
    type_in(&mut h, "Server address", "https://other.example");
    assert!(h.query_by_label_contains(says).is_some());
    type_in(&mut h, "Key", "sk-other-fixture");
    assert!(h.query_by_label_contains(says).is_none());
}

#[test]
fn an_answer_from_the_address_before_is_dropped() {
    let (gate, held) = std::sync::mpsc::channel::<()>();
    let (mut lists, _service) = ListFetcher::spawn(Box::new(move |settings, tell| {
        held.recv().unwrap();
        for source in model_catalogs::sources(settings) {
            tell(Read { source, listing: Listing::Failed(Error::new(ErrorKind::Network, "down")) });
        }
    }))
    .unwrap();
    let mut h = harness();
    let at = |url: &str| ProviderSettings { litellm_url: Some(url.into()), ..Default::default() };
    let session = &mut h.state_mut().session;
    assert!(lists.tick(session, &at("https://one.example"), false).is_none());
    assert!(lists.tick(session, &at("https://two.example"), false).is_none());
    let mut answers = Vec::new();
    for _ in 0..2 {
        gate.send(()).unwrap();
        let running = lists.asked.borrow().running;
        for _ in 0..600 {
            answers.extend(lists.tick(session, &at("https://two.example"), false));
            if lists.asked.borrow().running != running {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert!(!lists.is_waiting());
}

/// The panel's own entry in the bar leads to it, as a person would find it.
#[test]
fn the_keys_panel_offers_litellm_as_a_provider_with_an_address() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, ..) = plain(dir.path());
    h.run_steps(4);
    topbar_tests::open_entry(&mut h, "API keys");
    h.run_steps(8);
    assert!(h.query_by_label("Server address").is_none());
    h.get_by_role_and_label(Role::ComboBox, "Provider").click();
    h.run_steps(8);
    h.get_by_role_and_label(Role::RadioButton, "LiteLLM").scroll_to_me();
    h.run_steps(12);
    h.get_by_role_and_label(Role::RadioButton, "LiteLLM").click();
    h.run_steps(8);
    assert!(h.query_by_label("Server address").is_some());
}

#[path = "named_tests.rs"]
mod named;
