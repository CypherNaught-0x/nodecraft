//! Pictures of what is set up once: keys, plugins, servers and storage.
use super::*;
use nodecraft_engine::commands::Services;
use nodecraft_engine::secrets::{Account, MemoryStore, Secret, SecretStore, register_key_service};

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
    at_every_size("keys", with_keys, (Role::Button, "Confirm remove"), open);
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
    at_every_size("plugins", with_plugins, (Role::Button, "Grant"), |h| {
        open(h);
        check(h);
        click(h, "Install");
        click(h, "Grant…");
    });
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_automation() {
    let app = || {
        let mut app = plain();
        super::super::super::automation::tests::install_fake(&mut app);
        app
    };
    at_every_size("automation", app, (Role::Button, "Copy command"), |h| {
        h.state_mut().automation.open = true;
        h.run_steps(8);
        click(h, "Enable MCP server");
    });
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_what_is_opened_to_look_at() {
    use crate::app::{batch_review::BatchReview, batch_review_tests as review, text_preview969_tests as text};
    let recent = || {
        let mut app = plain();
        for name in ["Harbour at dawn.ncraft", "A very long name for a project about a lighthouse keeper.ncraft"] {
            app.files.projects.remember(&format!("/tmp/{name}"));
        }
        app
    };
    for (size, name) in [(WINDOW, "recent"), (SMALL, "recent-small")] {
        for_both(name, size, recent, (Role::Button, "Clear recent projects"), |h| {
            press(h, "File");
            click(h, "Open recent");
        });
    }
    let batch = || {
        let (session, canvas) = review::project(&review::CROSS, Some(3));
        let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
        app.batch_review = Some(BatchReview::new(review::CARD));
        app
    };
    for_both("batch-items", WINDOW, batch, (Role::Button, "Failed"), |h| h.run_steps(20));
    for (size, name) in [(WINDOW, "text-preview"), (SMALL, "text-preview-small")] {
        for_both(name, size, plain, (Role::Button, "Close text preview"), |h| {
            let words = "A quiet forest at dawn, soft light through the trees.\n".repeat(60);
            let made = text::harness("text.template", "{{1}}", &words, None).into_state();
            let theme = h.state().theme;
            *h.state_mut() = made;
            h.state_mut().theme = theme;
            for _ in 0..200 {
                h.step();
                if text::has_result(h) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            h.state_mut().view.pan -= Vec2::new(420.0, 60.0);
            h.run_steps(8);
            save(h, &format!("{name}-card"));
            click(h, "Expand Output out");
        });
    }
}
