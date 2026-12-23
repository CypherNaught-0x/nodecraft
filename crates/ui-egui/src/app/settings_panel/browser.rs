//! The settings this browser keeps for the site, except the look and the size, which have places of
//! their own: one JSON object by setting name. Only what isn't the default is in it.
//!
//! The text is as hostile as a settings file: what can't be used is left alone and reads as the
//! default. A tab writes only what it changed, over what the others wrote.
use nodecraft_engine::secrets::OriginStorage;
use nodecraft_engine::settings::NodeCraftSettings;
use nodecraft_engine::settings::schema::{SETTINGS, Section, Setting};
use serde_json::{Map, Value};

const KEY: &str = "nodecraft.settings";
/// More than all settings take; a longer text isn't one of ours.
const LONGEST: usize = 64 * 1024;

fn stored(storage: &impl OriginStorage) -> Map<String, Value> {
    let text = storage.get(KEY).ok().flatten().filter(|text| text.len() <= LONGEST);
    text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn kept_here() -> impl Iterator<Item = &'static Setting> {
    SETTINGS.iter().filter(|setting| setting.web && setting.section != Section::Appearance)
}

/// The settings kept here, and the defaults for the rest.
pub(super) fn kept(storage: &impl OriginStorage) -> NodeCraftSettings {
    let stored = stored(storage);
    let mut settings = NodeCraftSettings::default();
    for setting in kept_here() {
        if let Some(value) = stored.get(setting.name) {
            // One that can't be used stays at its default.
            let _ = setting.set(&mut settings, value);
        }
    }
    settings
}

/// Keeps the settings that differ between `before` and `now`. The others stay as another tab may have
/// left them.
pub(super) fn keep(storage: &impl OriginStorage, before: &NodeCraftSettings, now: &NodeCraftSettings) {
    let mut stored = stored(storage);
    for setting in kept_here() {
        let value = setting.get(now);
        if value == setting.get(before) {
            continue;
        }
        if value == setting.default() {
            stored.remove(setting.name);
        } else {
            stored.insert(setting.name.to_owned(), value);
        }
    }
    let saved = if stored.is_empty() { storage.remove(KEY) } else { storage.set(KEY, &Value::Object(stored).to_string()) };
    if let Err(error) = saved {
        log::warn!("{KEY} wasn't kept in this browser: {error}");
    }
}
