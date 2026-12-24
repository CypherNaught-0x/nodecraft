//! A provider's address or key changed in another window: this one's runs follow as its panels do, so
//! nothing is sent, and no key shown, to the address that was replaced.
use super::*;
use nodecraft_engine::settings::{Location, SettingsStore};

const OLD: &str = "https://old.example/v1";
const NEW: &str = "https://new.example/v1";

fn store(dir: &std::path::Path) -> SettingsStore {
    nodecraft_engine::settings::open(Location::Dir(dir.to_path_buf())).0
}

fn change(dir: &std::path::Path, change: impl FnOnce(&mut nodecraft_engine::settings::NodeCraftSettings)) {
    let mut other = store(dir);
    other.update(change);
    other.flush().unwrap();
}

/// This window is left, and used again.
fn come_back(h: &mut Harness<'static, NodeCraftApp>) {
    for on in [false, true] {
        h.event(egui::Event::WindowFocused(on));
        h.input_mut().focused = on;
        // Not until it rests: the picture of a result may still be on its way.
        h.run_steps(4);
    }
}

/// A window on the settings in `dir`, and the address each adapter was built with.
fn scene_with_settings(dir: &std::path::Path) -> (Harness<'static, NodeCraftApp>, MockProvider, Arc<Mutex<Vec<String>>>) {
    change(dir, |kept| {
        kept.providers.install_salt = "salt".into();
        kept.providers.base_urls.insert("openai".into(), OLD.into());
    });
    let mock = image(MockModel::new(MockOutput::Image));
    let built = Arc::new(Mutex::new(Vec::new()));
    let (inner, record) = (making(mock.clone()), Arc::clone(&built));
    let mut h = scene(Box::new(move |adapter, settings| {
        let address = settings.base_urls.get("openai").and_then(|entry| entry.text()).unwrap_or_default();
        record.lock().unwrap().push(address.to_owned());
        inner(adapter, settings)
    }));
    h.state_mut().store = Some(store(dir));
    h.run();
    (h, mock, built)
}

fn cached(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.state().runs.as_ref().unwrap().has_cached_adapters()
}

#[test]
fn a_run_goes_to_the_address_another_window_set() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, mock, built) = scene_with_settings(dir.path());
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    click(&mut h, "Cancel");
    assert_eq!(built.lock().unwrap().as_slice(), [OLD]);

    // What concerns no provider leaves the adapters alone.
    change(dir.path(), |kept| kept.canvas.zoom_speed = 2.0);
    come_back(&mut h);
    assert_eq!(h.state().canvas_prefs.zoom_speed(), 2.0);
    assert!(cached(&h));

    change(dir.path(), |kept| {
        kept.providers.base_urls.insert("openai".into(), NEW.into());
    });
    come_back(&mut h);
    assert!(!cached(&h), "the one for the old address is gone");
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    assert_eq!(built.lock().unwrap().as_slice(), [OLD, NEW]);
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    assert_eq!(mock.requests().len(), 1);

    // An account added or removed there may have another key behind it.
    change(dir.path(), |kept| kept.keys.accounts = vec!["openai".into()]);
    come_back(&mut h);
    assert!(!cached(&h));
}

/// The save of an unrelated change brings the address in just as well, between two frames.
#[test]
fn a_save_that_finds_another_address_counts_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, _, _) = scene_with_settings(dir.path());
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    click(&mut h, "Cancel");
    change(dir.path(), |kept| {
        kept.providers.base_urls.insert("openai".into(), NEW.into());
    });
    let agent = h.state().agent_settings();
    h.state_mut().save_agent_settings(nodecraft_engine::settings::AgentSettings { open: !agent.open, ..agent }).unwrap();
    assert!(!cached(&h), "before the next frame or command");
}

#[test]
fn a_price_from_the_old_address_is_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let (mut h, mock, _) = scene_with_settings(dir.path());
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    change(dir.path(), |kept| {
        kept.providers.base_urls.insert("openai".into(), NEW.into());
    });
    come_back(&mut h);
    assert!(h.state().run_confirm.is_none());
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.contains("nothing was started")), "{:?}", h.state().notice);
    assert!(mock.requests().is_empty());
}
