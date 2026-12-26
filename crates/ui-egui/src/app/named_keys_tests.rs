//! Several keys for one provider (#1272): added, edited and removed in the API keys panel, and picked in
//! a card's menu, with settings in a temporary folder and the keychain faked.
use super::super::NodeCraftApp;
use super::super::model_lists::tests::{App, KEY, Server, app, frames, plain, press, type_in, until};
use crate::keys::fake::{Call, Keychain};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT as _, Queryable};
use nodecraft_engine::named_keys::{NamedKey, asked};
use nodecraft_engine::secrets::{Account, SecretError, SecretStore};
use nodecraft_nodes::generation::KIND;
use nodecraft_types::NodeId;
use serde_json::json;
use std::sync::Arc;

const STUDIO: &str = "https://studio.example/v1";

fn keys(h: &App) -> Vec<NamedKey> {
    h.state().provider_settings().keys
}

/// As the next start reads them.
fn on_disk(dir: &std::path::Path) -> Vec<NamedKey> {
    use nodecraft_engine::settings::{Location, open};
    open(Location::Dir(dir.to_path_buf())).0.get().providers.keys.clone()
}

fn studio(url: Option<&str>) -> NamedKey {
    NamedKey { provider: "openai".into(), name: "studio".into(), url: url.map(Into::into) }
}

fn account() -> Account {
    Account::new("openai:key:studio").unwrap()
}

fn fill(h: &mut App, name: &str, url: Option<&str>, key: Option<&str>) {
    h.state_mut().keys.open_for("openai");
    h.run_steps(8);
    type_in(h, "Key name", name);
    if let Some(url) = url {
        type_in(h, "Key address", url);
    }
    if let Some(key) = key {
        type_in(h, "Key", key);
    }
    press(h, "Save");
}

fn idle(h: &App) -> bool {
    !h.state().keys.is_waiting()
}

#[test]
fn a_named_key_is_added_beside_the_main_one_edited_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, memory, _) = plain(dir.path());
    fill(&mut h, "studio", Some(STUDIO), Some(KEY));
    until(&mut h, "the key is saved", idle);
    assert_eq!(keys(&h), [studio(Some(STUDIO))]);
    assert!(memory.get(&account()).unwrap().is_some());
    assert!(memory.get(&Account::new("openai").unwrap()).unwrap().is_none(), "the main key is left alone");
    assert!(h.state().provider_settings().base_urls.is_empty());
    assert!(!std::fs::read_to_string(dir.path().join("config.toml")).unwrap().contains(KEY));
    assert!(h.query_by_label("OpenAI · studio").is_some());

    // Its address is shown for the next change, so that a new key isn't sent elsewhere by mistake.
    press(&mut h, "Edit");
    h.run_steps(8);
    type_in(&mut h, "Key", "sk-next-fixture-not-real");
    press(&mut h, "Save");
    until(&mut h, "the key is replaced", idle);
    assert_eq!(keys(&h), [studio(Some(STUDIO))]);
    type_in(&mut h, "Key address", "https://other.example/v1");
    press(&mut h, "Save");
    frames(&mut h, 3);
    assert_eq!(keys(&h), [studio(Some("https://other.example/v1"))]);
    type_in(&mut h, "Key address", " ");
    press(&mut h, "Save");
    frames(&mut h, 3);
    assert_eq!((keys(&h), on_disk(dir.path())), (vec![studio(None)], vec![studio(None)]), "a cleared address doesn't come back");

    press(&mut h, "Remove");
    press(&mut h, "Confirm remove");
    until(&mut h, "the key is removed", idle);
    assert!(keys(&h).is_empty() && on_disk(dir.path()).is_empty() && memory.get(&account()).unwrap().is_none());
}

#[test]
fn a_bad_name_or_address_saves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, memory, _) = plain(dir.path());
    for (name, url, says) in [("My Studio", None, "lowercase"), ("studio", Some("https://me:pw@studio.example"), "address")] {
        fill(&mut h, name, url, Some(KEY));
        frames(&mut h, 5);
        assert!(keys(&h).is_empty() && memory.get(&account()).unwrap().is_none(), "{name}");
        assert!(h.query_all_by_label_contains(says).count() > 0, "{name}");
    }
}

/// The key before is not sent to the new address, nor the new one to the address before.
#[test]
fn an_entry_waits_for_its_key_and_comes_back_if_that_fails() {
    for saved in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (store, keychain) = Keychain::new();
        let mut h = app(dir.path(), store, keychain.memory.clone(), Arc::new(Server::default()));
        h.state_mut().store.as_mut().unwrap().update(|settings| settings.providers.keys = vec![studio(Some("https://before.example/v1"))]);
        fill(&mut h, "studio", Some(STUDIO), Some(KEY));
        keychain.entered(Call::Set);
        frames(&mut h, 20);
        assert!(keys(&h).is_empty(), "neither address is used meanwhile");
        keychain.answer(if saved { Ok(()) } else { Err(SecretError::Failed("denied".into())) });
        until(&mut h, "it was answered", idle);
        assert_eq!(keys(&h), [studio(Some(if saved { STUDIO } else { "https://before.example/v1" }))]);
    }
}

fn picked(app: &NodeCraftApp, id: NodeId, provider: &str) -> Option<String> {
    asked(provider, app.session.document().canvases().get(&app.canvas).unwrap().nodes().get(&id).unwrap())
}

/// Gemini's adapters are named otherwise than its key.
#[test]
fn a_cards_menu_picks_the_key_it_runs_on() {
    for (provider, account) in [("openai-images", "openai"), ("gemini-images", "gemini")] {
        picks(provider, account);
    }
}

fn picks(provider: &str, account: &str) {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, ..) = plain(dir.path());
    let id = NodeId::from_bytes([0x6c; 16]);
    let canvas = h.state().canvas;
    let model = {
        let catalog = h.state().session.generation_catalog().unwrap();
        catalog.models(KIND).find(|model| model.provider == provider).unwrap().id.clone()
    };
    let session = &mut h.state_mut().session;
    let params = [("model".into(), nodecraft_types::Value::Text(model))].into();
    let node = session.kinds().get(KIND).unwrap().instantiate_instance(id, Default::default(), &params).unwrap();
    session.dispatch("node.add", &json!({"canvas": canvas, "node": node})).unwrap();
    h.run_steps(8);
    let open = |h: &mut App| {
        let ctx = h.ctx.clone();
        let at = h.state().viewport.center();
        h.state_mut().open_card_menu(&ctx, id, at);
        h.run_steps(8);
    };
    open(&mut h);
    assert!(h.query_by_label("API key").is_none(), "there is only the main one");
    h.key_press(egui::Key::Escape);
    h.run_steps(8);
    h.state_mut().store.as_mut().unwrap().update(|settings| settings.providers.keys = vec![NamedKey { provider: account.into(), ..studio(None) }]);
    for (row, key) in [("studio", Some("studio")), ("Main key", None)] {
        open(&mut h);
        h.get_by_label("API key").click();
        h.run_steps(12);
        h.get_by_label(row).click();
        h.run_steps(8);
        assert_eq!(picked(h.state(), id, provider).as_deref(), key);
        // The menu ticks it the next time.
        open(&mut h);
        h.get_by_label("API key").click();
        h.run_steps(12);
        let ticked = |label: &str| h.get_by_label(label).accesskit_node().toggled();
        assert_eq!(ticked(row), Some(egui::accesskit::Toggled::True), "{provider}: {row}");
        for _ in 0..2 {
            h.key_press(egui::Key::Escape);
            h.run_steps(8);
        }
    }
}

/// Its keys panel asks for that key, not the provider's own.
#[test]
fn a_run_without_its_named_key_leads_to_that_key() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, ..) = plain(dir.path());
    h.state_mut().store.as_mut().unwrap().update(|settings| settings.providers.keys = vec![studio(Some(STUDIO))]);
    h.state_mut().keys.open_for("openai:key:studio");
    h.run_steps(12);
    let value = |label: &str| h.get_by_role_and_label(Role::TextInput, label).value();
    assert_eq!((value("Key name").as_deref(), value("Key address").as_deref()), (Some("studio"), Some(STUDIO)));
    assert!(!crate::keys::goes_with("openai:key:studio", "openai") && !crate::keys::goes_with("openai", "openai:key:studio"));
}

/// Removed by a command from elsewhere, such as the control channel.
#[test]
fn a_key_removed_elsewhere_takes_its_entry_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, memory, _) = plain(dir.path());
    fill(&mut h, "studio", Some(STUDIO), Some(KEY));
    until(&mut h, "the key is saved", idle);
    h.state_mut().session.dispatch("keys.remove", &json!({"account": "openai:key:studio"})).unwrap();
    until(&mut h, "its entry is gone", |h| keys(h).is_empty());
    assert!(on_disk(dir.path()).is_empty() && memory.get(&account()).unwrap().is_none());
}
