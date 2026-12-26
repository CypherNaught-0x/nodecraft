//! Named LiteLLM keys (#1282): added in the API keys panel, their models in the picker, and the key a
//! card gets with one.
use super::*;
use nodecraft_types::NodeId;

const STUDIO: &str = "https://studio.example";
const CARD: NodeId = NodeId::from_bytes([0x6d; 16]);

fn fill(h: &mut App, name: &str, url: &str, key: Option<&str>) {
    open_form(h);
    type_in(h, "Key name", name);
    type_in(h, "Key address", url);
    if let Some(key) = key {
        type_in(h, "Key", key);
    }
    press(h, "Save");
}

/// An image card, and the picker for it.
fn pick(h: &mut App, model: &str) {
    h.state_mut().keys.open = false;
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("node.create", &json!({"canvas": canvas, "id": CARD, "kind": KIND, "pos": {"x": 0, "y": 0}})).unwrap();
    let revision = h.state().session.revision();
    h.state_mut().open_model_picker(canvas, vec![CARD], revision).unwrap();
    h.run_steps(20);
    h.event(egui::Event::Text(model.into()));
    h.run_steps(8);
}

fn key_of(h: &App) -> Option<String> {
    let app = h.state();
    nodecraft_engine::named_keys::asked("litellm-images", app.session.document().canvases().get(&app.canvas).unwrap().nodes().get(&CARD).unwrap())
}

/// The report was an empty image picker: a server saved as a named key was never asked for its models.
#[test]
fn a_named_key_alone_fills_the_image_picker_and_its_card_runs_on_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, memory, server) = plain(dir.path());
    fill(&mut h, "studio", STUDIO, Some(KEY));
    until(&mut h, "the models are read", settled);
    assert!(memory.get(&litellm()).unwrap().is_none() && address(&h).is_none(), "there is no main server");
    assert_eq!(offered(&h), ["studio-paint"]);
    let asked = std::mem::take(&mut *server.asked.lock().unwrap());
    assert!(!asked.is_empty() && asked.iter().all(|(url, keyed)| url.starts_with(STUDIO) && *keyed), "asked only once the keychain had the key: {asked:?}");
    assert!(h.query_by_label("LiteLLM servers").is_some());
    assert!(h.query_by_label("LiteLLM · studio: 1 text and 1 image models").is_some());
    assert!(h.query_by_role_and_label(Role::Button, "Refresh models").is_some() && h.query_by_label("Remove address").is_none());
    assert!(h.state().providers_ready());

    pick(&mut h, "studio-paint");
    assert!(h.query_by_label("studio-paint").is_some());
    h.key_press(egui::Key::Enter);
    h.run_steps(20);
    press(&mut h, "Apply model change");
    h.run_steps(8);
    assert_eq!(key_of(&h).as_deref(), Some("studio"));
    h.state_mut().session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(key_of(&h), None);
}

#[test]
fn each_servers_models_go_and_come_with_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, memory, server) = plain(dir.path());
    set_up(&mut h, SERVER, KEY);
    fill(&mut h, "studio", STUDIO, Some("sk-refused-fixture"));
    until(&mut h, "both are read", settled);
    assert_eq!(offered(&h), ["studio-paint"], "the main server's are there");
    assert!(h.query_by_label("Main key: 1 text and 1 image models").is_some());
    assert!(h.query_by_label_contains("LiteLLM · studio: couldn't be read: the server refused the key").is_some());
    assert!(h.query_by_label("Not every key's models could be read").is_some());

    // A changed address is read at once; the main server's removal leaves the named one.
    server.asked.lock().unwrap().clear();
    memory.set(&Account::new("litellm:key:studio").unwrap(), &nodecraft_engine::secrets::Secret::new(KEY).unwrap()).unwrap();
    fill(&mut h, "studio", "https://lab.example", None);
    until(&mut h, "it is read again", settled);
    assert!(server.asked.lock().unwrap().iter().any(|(url, keyed)| url.starts_with("https://lab.example") && *keyed));
    press(&mut h, "Remove address");
    until(&mut h, "the main server is gone", settled);
    assert_eq!(offered(&h), ["studio-paint"]);

    h.state_mut().session.dispatch("keys.remove", &json!({"account": "litellm:key:studio"})).unwrap();
    until(&mut h, "it is gone", |h| settled(h) && offered(h).is_empty());
    assert!(h.query_by_label("LiteLLM servers").is_none());
}

/// The new key would go to the address before, if the read in progress fetched it.
#[test]
fn a_new_key_waits_while_the_address_before_is_asked() {
    let source = |key: Option<&str>, server: &str| Source { key: key.map(Into::into), server: Some(server.into()) };
    let settings = ProviderSettings { litellm_url: Some(SERVER.into()), ..Default::default() };
    let refused = |reading: &[Source], name: Option<&str>, url: &str| {
        let mut panel = crate::keys::KeysPanel::default();
        panel.sync_litellm(Some(&settings), true, reading);
        panel.litellm_key_waits(name, url)
    };
    let studio = [source(None, SERVER), source(Some("studio"), STUDIO)];
    assert!(refused(&studio, Some("studio"), "https://lab.example") && refused(&studio, Some("studio"), ""));
    assert!(!refused(&studio, Some("studio"), "https://studio.example/v1") && !refused(&studio, Some("lab"), "https://lab.example"));
    assert!(!refused(&[source(Some("studio"), SERVER)], Some("studio"), ""), "a blank address is the main server's");
    assert!(refused(&studio, None, STUDIO) && !refused(&studio, None, SERVER));
}

/// Settings from before with no LiteLLM in them ask nobody, neither the keychain nor a server.
#[test]
fn without_litellm_nothing_is_read() {
    let (mut lists, _service) = ListFetcher::spawn(Box::new(|_, _| panic!("nothing is to be read"))).unwrap();
    let mut h = harness();
    let settings = ProviderSettings {
        keys: vec![nodecraft_engine::named_keys::NamedKey { provider: "openai".into(), name: "studio".into(), url: None }],
        ..Default::default()
    };
    assert!(lists.tick(&mut h.state_mut().session, &settings, false).is_none() && !lists.is_waiting());
}

/// A server that doesn't answer keeps nobody waiting for the others.
#[test]
fn what_one_server_lists_is_offered_before_the_next_answers() {
    let (gate, held) = std::sync::mpsc::channel::<()>();
    let (mut lists, _service) = ListFetcher::spawn(Box::new(move |settings, tell| {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let server = Arc::new(Server::default());
        *server.models.lock().unwrap() = vec!["studio-paint"];
        let keys = MemoryStore::default();
        keys.set(&litellm(), &nodecraft_engine::secrets::Secret::new(KEY).unwrap()).unwrap();
        let env = HostEnv { keys: &keys, http: server, settings, now_ms: Arc::new(|| 0), progress: None };
        runtime.block_on(model_catalogs::fetch_each(&env, |read| {
            if read.source.key.is_none() {
                tell(read);
            }
        }));
        held.recv().unwrap();
    }))
    .unwrap();
    let mut h = harness();
    let keys = vec![nodecraft_engine::named_keys::NamedKey { provider: "litellm".into(), name: "slow".into(), url: Some(STUDIO.into()) }];
    let settings = ProviderSettings { litellm_url: Some(SERVER.into()), keys, ..Default::default() };
    let mut told = Vec::new();
    for _ in 0..600 {
        told.extend(lists.tick(&mut h.state_mut().session, &settings, false));
        if !offered(&h).is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(offered(&h) == ["studio-paint"] && lists.is_waiting() && told.is_empty());
    gate.send(()).unwrap();
    for _ in 0..600 {
        told.extend(lists.tick(&mut h.state_mut().session, &settings, false));
        if !lists.is_waiting() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(matches!(told.as_slice(), [(NoticeKind::Error, says)] if says.contains("key “slow”")), "{told:?}");
    assert_eq!(offered(&h), ["studio-paint"]);
}

/// The image picker and the API keys panel with only a named key set up. `before` is what the picker had
/// when such a key's server was never asked.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_named_litellm_key() {
    use crate::app::appearance::look_tests::{save_both, shell};
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(std::path::PathBuf::from) else { return };
    let dir = tempfile::tempdir().unwrap();
    let (memory, server) = (Arc::new(MemoryStore::default()), Arc::new(Server::default()));
    *server.models.lock().unwrap() = vec!["studio-writer", "studio-paint-xl", "studio-paint-fast", "house-style-paint"];
    let mut h = shell(NodeCraftApp::headless().unwrap(), egui::vec2(1200.0, 900.0), crate::theme::ThemeKind::Dark);
    *h.state_mut() = wired(dir.path(), memory.clone(), memory, server);
    h.run_steps(8);
    pick(&mut h, "paint");
    save_both(&mut h, &folder, "image-picker-before");
    h.state_mut().model_choice = None;
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("node.remove", &json!({"canvas": canvas, "id": CARD})).unwrap();
    h.run_steps(8);

    fill(&mut h, "studio", STUDIO, Some(KEY));
    until(&mut h, "the models are read", settled);
    h.get_by_label("LiteLLM servers").scroll_to_me();
    h.run_steps(20);
    save_both(&mut h, &folder, "api-keys-after");
    pick(&mut h, "paint");
    save_both(&mut h, &folder, "image-picker-after");
}
