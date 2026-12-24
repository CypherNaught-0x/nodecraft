use super::*;
use crate::app::tests::click_shown;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use nodecraft_engine::commands::Services;
use nodecraft_engine::secrets::{OriginStorage, SecretError};
use nodecraft_types::ErrorKind;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Origin(Mutex<BTreeMap<String, String>>);
impl OriginStorage for Origin {
    fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
        self.0.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<(), SecretError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
    fn keys(&self) -> Result<Vec<String>, SecretError> {
        Ok(self.0.lock().unwrap().keys().cloned().collect())
    }
}

fn app(origin: Arc<Origin>) -> NodeCraftApp {
    let (store, notice) = OriginProviders::load(origin);
    let mut services = Services::default();
    store.register(&mut services).unwrap();
    let mut app = NodeCraftApp::with_services(services).unwrap();
    app.browser_providers = Some(BrowserProviders::new(store, notice));
    app
}

fn harness(app: NodeCraftApp) -> Harness<'static, NodeCraftApp> {
    Harness::builder().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app)
}

#[test]
fn server_panel_saves_through_commands_and_a_reload_reads_the_same_origin() {
    let origin = Arc::new(Origin::default());
    let mut h = harness(app(Arc::clone(&origin)));
    h.run();
    crate::app::topbar_tests::open_entry(&mut h, "Providers");
    h.run();
    assert!(h.query_by_label_contains("CORS").is_some());
    assert!(h.query_by_label_contains("LiteLLM models are not available yet").is_some());
    let providers = h.state_mut().browser_providers.as_mut().unwrap();
    providers.comfyui = "http://127.0.0.1:8188".into();
    providers.litellm = "https://proxy.example".into();
    h.run();
    click_shown(&mut h, Role::Button, "Save servers");
    assert!(h.query_by_label("Provider servers saved for this site.").is_some());
    let settings = h.state().provider_settings();
    assert_eq!(nodecraft_engine::browser_providers::comfyui_url(&settings).as_deref(), Some("http://127.0.0.1:8188"));
    assert_eq!(settings.litellm_url.as_deref(), Some("https://proxy.example"));
    assert_eq!(app(origin).provider_settings(), settings);
}

#[test]
fn bad_server_input_preserves_saved_settings_and_never_enters_the_project() {
    let mut app = app(Arc::new(Origin::default()));
    app.browser_providers.as_mut().unwrap().open = true;
    let document = app.session.document().clone();
    let mut h = harness(app);
    h.run();
    h.state_mut().browser_providers.as_mut().unwrap().comfyui = "https://user:secret721@server.example".into();
    h.run();
    click_shown(&mut h, Role::Button, "Save servers");
    assert_eq!(h.state().provider_settings(), ProviderSettings::default());
    assert_eq!(h.state().session.document(), &document);
    assert!(!h.state().browser_providers.as_ref().unwrap().notice.as_ref().unwrap().contains("secret721"));
}

#[test]
fn custom_endpoint_fields_come_from_the_provider_list_and_save_through_the_command() {
    let origin = Arc::new(Origin::default());
    let mut panel = app(Arc::clone(&origin));
    panel.browser_providers.as_mut().unwrap().open = true;
    let mut h = harness(panel);
    h.run();
    assert!(h.query_by_label_contains("Custom endpoints").is_some());
    for entry in nodecraft_engine::custom_endpoints::available() {
        assert!(h.query_all_by_label(entry.label).next().is_some(), "{} has a field", entry.provider);
    }
    // A remote plain-HTTP address is refused, without echoing it, and nothing is saved.
    h.state_mut().browser_providers.as_mut().unwrap().base_urls.insert("openai", "http://proxy.example/v1".into());
    h.run();
    click_shown(&mut h, Role::Button, "Save servers");
    assert_eq!(h.state().provider_settings(), ProviderSettings::default());
    let notice = h.state().browser_providers.as_ref().unwrap().notice.clone().unwrap();
    assert!(notice.contains("HTTPS") && !notice.contains("proxy.example"), "{notice}");
    // A local proxy is saved, normalised, and read back after a reload.
    h.state_mut().browser_providers.as_mut().unwrap().base_urls.insert("openai", "http://127.0.0.1:4000/v1/".into());
    h.run();
    click_shown(&mut h, Role::Button, "Save servers");
    assert!(h.query_by_label("Provider servers saved for this site.").is_some());
    let settings = h.state().provider_settings();
    assert_eq!(settings.base_urls.get("openai").and_then(nodecraft_engine::custom_endpoints::BaseUrlEntry::text), Some("http://127.0.0.1:4000/v1"));
    assert_eq!(settings.base_urls.len(), 1, "blank fields keep their provider's own API");
    assert_eq!(app(origin).provider_settings(), settings);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_provider_servers() {
    let open = || {
        let mut app = app(Arc::new(Origin::default()));
        app.browser_providers.as_mut().unwrap().open = true;
        app
    };
    crate::app::appearance::look_tests::at_every_size("provider-servers", open, (Role::Button, "Save servers"), |h| {
        h.run_steps(8);
        h.state_mut().browser_providers.as_mut().unwrap().comfyui = "http://gpu.example:8188".into();
        h.run_steps(20);
    });
}

/// Sending ComfyUI's token over plain HTTP is a choice made for one address, kept with it.
#[test]
fn an_unencrypted_comfyui_server_asks_before_its_token_is_sent() {
    let origin = Arc::new(Origin::default());
    let mut h = harness(app(Arc::clone(&origin)));
    h.state_mut().browser_providers.as_mut().unwrap().open = true;
    h.run();
    let retype = |h: &mut Harness<'static, NodeCraftApp>, url: &str| {
        click_shown(h, Role::TextInput, "ComfyUI server");
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text(url.into()));
        h.run();
        click_shown(h, Role::Button, "Save servers");
    };
    let allowed = |origin: &Arc<Origin>| app(Arc::clone(origin)).provider_settings().default_comfy().map(|server| server.allow_insecure_token);
    retype(&mut h, "http://gpu.example:8188");
    assert_eq!(allowed(&origin), Some(false));
    click_shown(&mut h, Role::CheckBox, "Send the token anyway");
    click_shown(&mut h, Role::Button, "Save servers");
    assert_eq!(allowed(&origin), Some(true), "kept for this site");
    retype(&mut h, "http://other.example:8188");
    assert_eq!(allowed(&origin), Some(false), "another address starts without it");
    retype(&mut h, "http://127.0.0.1:8188");
    assert!(h.query_by_label("Send the token anyway").is_none(), "nothing to ask for this machine");
}

/// The same press as on the desktop saves the address for this site, and a run that waited for a server
/// is asked for again (#1261).
#[test]
fn the_server_on_this_computer_is_saved_with_one_press() {
    let mut app = app(Arc::new(Origin::default()));
    app.browser_providers.as_mut().unwrap().open = true;
    let mut h = harness(app);
    h.run();
    click_shown(&mut h, Role::Button, "Use the server on this computer");
    h.run();
    let settings = h.state().provider_settings();
    assert_eq!(nodecraft_engine::browser_providers::comfyui_url(&settings).as_deref(), Some("http://127.0.0.1:8188"));
    assert!(h.query_by_label("Provider servers saved for this site.").is_some());
}

const WHY: &str = "nothing answers at http://127.0.0.1:8188";
const CHECKING: &str = "Checking the ComfyUI server";

/// The app whose ComfyUI server doesn't answer, which it says once the flag is set; and how often it was asked.
fn unanswered() -> (Harness<'static, NodeCraftApp>, Arc<AtomicBool>, Arc<AtomicUsize>) {
    use crate::app::option_fetch::OptionFetcher;
    let mut h = harness(app(Arc::new(Origin::default())));
    let (open, asked) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let (gate, count) = (Arc::clone(&open), Arc::clone(&asked));
    let fetch = move |_, _| -> crate::app::option_fetch::FetchFuture {
        let gate = Arc::clone(&gate);
        count.fetch_add(1, SeqCst);
        Box::pin(std::future::poll_fn(move |_| match gate.load(SeqCst) {
            true => std::task::Poll::Ready(Err(Error::new(ErrorKind::Network, WHY))),
            false => std::task::Poll::Pending,
        }))
    };
    h.state_mut().option_fetch = Some(OptionFetcher::asynchronous(Box::new(fetch)).0);
    (h, open, asked)
}

fn said(h: &Harness<'static, NodeCraftApp>, words: &str) -> usize {
    h.query_all_by_label_contains(words).count()
}

fn frames(h: &mut Harness<'static, NodeCraftApp>) {
    for _ in 0..6 {
        let ctx = h.ctx.clone();
        h.state_mut().tick_browser_providers();
        h.state_mut().tick_option_fetch(&ctx);
        h.step();
    }
}

/// Opens the panel and has it check the server on this computer.
fn check_local(h: &mut Harness<'static, NodeCraftApp>) {
    h.state_mut().browser_providers.as_mut().unwrap().open = true;
    h.step();
    frames(h);
    h.get_by_role_and_label(Role::Button, "Use the server on this computer").click();
    frames(h);
    assert_eq!((said(h, CHECKING), h.state().notice.clone()), (1, None));
}

/// A check that was asked for in the panel tells its answer there, and in a notice once the panel is closed.
#[test]
fn the_panel_tells_what_came_of_its_own_check() {
    let (mut h, open, _) = unanswered();
    for closed in [false, true] {
        open.store(false, SeqCst);
        check_local(&mut h);
        h.state_mut().browser_providers.as_mut().unwrap().open = !closed;
        open.store(true, SeqCst);
        frames(&mut h);
        assert_eq!((said(&h, WHY), said(&h, CHECKING)), (1, 0), "once, wherever the person is");
        assert_eq!(h.state().notice.is_some(), closed);
    }
    // Opened again, the panel says it and the notice goes.
    h.state_mut().browser_providers.as_mut().unwrap().open = true;
    frames(&mut h);
    assert!(h.state().notice.is_none());
    assert_eq!((said(&h, WHY), said(&h, CHECKING)), (1, 0));
}

/// Saving another server's address while the check runs starts the check again: it isn't dropped without a word.
#[test]
fn a_check_goes_on_when_other_servers_are_saved() {
    let (mut h, open, asked) = unanswered();
    check_local(&mut h);
    let before = asked.load(SeqCst);
    h.state_mut().browser_providers.as_mut().unwrap().litellm = "https://proxy.example".into();
    h.step();
    h.get_by_role_and_label(Role::Button, "Save servers").click();
    frames(&mut h);
    assert_eq!(h.state().provider_settings().litellm_url.as_deref(), Some("https://proxy.example"));
    assert_eq!((said(&h, CHECKING), asked.load(SeqCst)), (1, before + 1), "with the new settings");
    open.store(true, SeqCst);
    frames(&mut h);
    assert_eq!((said(&h, WHY), said(&h, CHECKING)), (1, 0));
}

/// Without a ComfyUI address there is nothing left to check, and the panel says that the check ended.
#[test]
fn a_check_ends_with_a_word_when_its_server_is_taken_away() {
    let (mut h, _, _) = unanswered();
    check_local(&mut h);
    h.state_mut().session.dispatch("providers.settings_set", &serde_json::json!({ "comfyui_url": "" })).unwrap();
    frames(&mut h);
    assert_eq!((said(&h, CHECKING), said(&h, "the provider server changed")), (0, 1));
}
