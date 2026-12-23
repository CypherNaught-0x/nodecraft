//! Pictures of what is set up once: keys, plugins, servers and storage.
use super::*;
use nodecraft_engine::commands::Services;
use nodecraft_engine::secrets::{Account, MemoryStore, Secret, SecretStore, register_key_service};

/// Scenes at the sizes a panel is judged at: beside the canvas, and in the smallest window.
fn at_both_sizes(name: &str, app: impl Fn() -> NodeCraftApp, shows: (Role, &str), scene: impl Fn(&mut Shell)) {
    for_both(name, WINDOW, &app, shows, &scene);
    for_both(&format!("{name}-small"), SMALL, &app, shows, &scene);
}

/// Brings `label` into view and clicks it.
fn click(h: &mut Shell, label: &str) {
    h.get_all_by_label(label).next().unwrap().scroll_to_me();
    h.run_steps(20);
    h.get_all_by_label(label).next().unwrap().click();
    h.run_steps(20);
}

/// Settings of this test alone. Its folder goes when the test does.
fn settings(app: &mut NodeCraftApp) {
    let folder = tempfile::tempdir().unwrap().keep();
    let (store, _) = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(folder));
    app.store = Some(store);
}

fn with_keys() -> NodeCraftApp {
    let keys = std::sync::Arc::new(MemoryStore::default());
    let accounts = ["openai", "fal", "azure-openai"].map(|name| Account::new(name).unwrap());
    for account in &accounts[..2] {
        keys.set(account, &Secret::new("not-a-real-key-7Q2x").unwrap()).unwrap();
    }
    let mut services = Services::default();
    register_key_service(&mut services, keys as std::sync::Arc<dyn SecretStore>).unwrap();
    let mut app = NodeCraftApp::with_services(services).unwrap();
    settings(&mut app);
    for account in &accounts {
        app.key_accounts.remember(account);
    }
    app
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_keys() {
    let open = |h: &mut Shell| {
        h.state_mut().keys.open_for("azure-openai");
        h.run_steps(20);
        for n in 0..2 {
            h.get_all_by_label("Check").nth(n).unwrap().click();
            h.run_steps(8);
        }
        click(h, "Remove");
    };
    at_both_sizes("keys", with_keys, (Role::Button, "Confirm remove"), open);
    let tall = Vec2::new(1000.0, 1200.0);
    for_both("keys-all", tall, with_keys, (Role::Button, "Save address"), open);
    for_both("keys-none", WINDOW, plain, (Role::Button, "Save"), |h| {
        h.state_mut().keys.open = true;
        h.run_steps(20);
    });
    for_both("keys-choose", WINDOW, plain, (Role::RadioButton, "Runway"), |h| {
        h.state_mut().keys.open = true;
        h.run_steps(8);
        h.get_by_role_and_label(Role::ComboBox, "Provider").click();
        h.run_steps(20);
    });
}

fn with_plugins() -> NodeCraftApp {
    use nodecraft_plugin_store::{MemoryBackend, Store};
    let mut services = Services::default();
    let store = Store::open(MemoryBackend::default()).unwrap();
    nodecraft_engine::plugin_cmds::register_plugin_service(&mut services, store, crate::plugins::tests::host()).unwrap();
    NodeCraftApp::with_services(services).unwrap()
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_plugins() {
    let folder = tempfile::tempdir().unwrap();
    let file = crate::plugins::tests::package(folder.path(), "provider_operations", "MIT License\n\nPermission is hereby granted, free of charge…\n");
    let open = |h: &mut Shell| {
        h.state_mut().plugin_panel.open = true;
        h.run_steps(8);
    };
    let check = |h: &mut Shell| {
        h.state_mut().plugin_panel.location = file.clone();
        h.run_steps(8);
        click(h, "Check");
        assert!(h.state().plugin_panel.preview().is_some(), "{:?}", h.state().plugin_panel.notice);
    };
    for_both("plugins-none", WINDOW, with_plugins, (Role::Button, "Choose…"), open);
    for_both("plugins-check", WINDOW, with_plugins, (Role::Button, "Install"), |h| {
        open(h);
        check(h);
        click(h, "LICENSE");
    });
    let tall = Vec2::new(1000.0, 1200.0);
    for (size, name) in [(WINDOW, "plugins"), (tall, "plugins-all"), (SMALL, "plugins-small")] {
        for_both(name, size, with_plugins, (Role::Button, "Grant"), |h| {
            open(h);
            check(h);
            click(h, "Install");
            click(h, "Grant…");
        });
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_automation() {
    let app = || {
        let mut app = plain();
        super::super::super::automation::tests::install_fake(&mut app);
        app
    };
    at_both_sizes("automation", app, (Role::Button, "Copy command"), |h| {
        h.state_mut().automation.open = true;
        h.run_steps(8);
        click(h, "Enable MCP server");
    });
}
