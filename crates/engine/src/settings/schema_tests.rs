use super::*;
use std::collections::BTreeSet;

/// A setting nobody decided about fails here: say who may change it, in one of the three lists.
#[test]
fn every_key_has_one_decision() {
    let elsewhere = ELSEWHERE.iter().chain(PERSON_ONLY).map(|(name, _)| *name);
    let decided: Vec<&str> = AGENTS_MAY_SET.iter().copied().chain(elsewhere).collect();
    let once: BTreeSet<&str> = decided.iter().copied().collect();
    assert_eq!(once.len(), decided.len(), "a key is on two lists");
    assert_eq!(once, crate::settings::KEYS.iter().copied().collect::<BTreeSet<_>>());
    assert!(PERSON_ONLY.iter().chain(ELSEWHERE).all(|(_, why)| !why.is_empty()));

    let shown: BTreeSet<&str> = SETTINGS.iter().map(|setting| setting.name).collect();
    assert_eq!(shown.len(), SETTINGS.len());
    assert_eq!(shown, AGENTS_MAY_SET.iter().copied().chain(PERSON_ONLY.iter().map(|(name, _)| *name)).collect());
    for setting in SETTINGS {
        assert_eq!(setting.person_only().is_none(), AGENTS_MAY_SET.contains(&setting.name), "{}", setting.name);
    }
}

/// The names the serialised settings have are the ones the lists use.
#[test]
fn the_keys_are_those_of_the_file() {
    let mut settings = NodeCraftSettings::default();
    // Left out of the file while it is empty.
    settings.providers.base_urls.insert("openai".into(), "http://127.0.0.1:1".into());
    settings.providers.keys.push(Default::default());
    settings.keys.note_changed("openai", 1);
    let written = serde_json::to_value(settings).unwrap();
    let keys: BTreeSet<String> =
        written.as_object().unwrap().iter().flat_map(|(section, keys)| keys.as_object().unwrap().keys().map(move |key| format!("{section}.{key}"))).collect();
    assert_eq!(keys, crate::settings::KEYS.iter().map(|key| (*key).to_owned()).collect());
}

/// Whatever else is allowed later, these never are.
#[test]
fn money_keys_access_programs_and_updates_are_never_an_agents() {
    for name in AGENTS_MAY_SET {
        let (section, _) = name.split_once('.').unwrap();
        assert!(["appearance", "canvas"].contains(&section), "{name}: decide again whether an agent may set this, then name its section here");
    }
}

#[test]
fn each_setting_reads_back_what_it_was_set_to_and_changes_nothing_else() {
    let absolute = std::env::temp_dir().join("ffmpeg").to_str().unwrap().to_owned();
    for setting in SETTINGS {
        let values = match setting.control {
            Control::Choice(words) => words.iter().map(|(word, _)| json!(word)).collect(),
            Control::Number { min, max, step, .. } => vec![json!(min), json!(max), json!(min + step)],
            Control::Switch => vec![json!(true), json!(false)],
            Control::Program => vec![json!(absolute), Value::Null],
        };
        assert!(values.contains(&setting.default()) || matches!(setting.control, Control::Number { .. }), "{}", setting.name);
        for value in values {
            let mut settings = NodeCraftSettings::default();
            let put = setting.set(&mut settings, &value).unwrap();
            assert_eq!(
                put.as_f64().map_or(put.clone(), |number| json!(number)),
                value.as_f64().map_or(value.clone(), |number| json!(number)),
                "{}",
                setting.name
            );
            assert_eq!(setting.get(&settings), put);
            for other in SETTINGS.iter().filter(|other| other.name != setting.name) {
                assert_eq!(other.get(&settings), other.default(), "{} changed {}", setting.name, other.name);
            }
        }
        // What the panel says.
        assert!(setting.about.ends_with('.') && setting.about.len() <= 90, "{}", setting.name);
        assert!(!setting.label.ends_with('.') && setting.label.len() <= 20, "{}", setting.name);
    }
}

#[test]
fn numbers_are_brought_into_range_and_other_kinds_are_refused() {
    let mut settings = NodeCraftSettings::default();
    let mut set = |name: &str, value: Value| find(name).unwrap().set(&mut settings, &value);
    for (value, becomes) in [(json!(1e308), 200.0), (json!(-5), 80.0), (json!(124.6), 125.0), (json!(0), 80.0)] {
        assert_eq!(set("appearance.interface_size", value).unwrap().as_f64(), Some(becomes));
    }
    for (value, becomes) in [(json!(1e308), 4.0), (json!(-1e308), 0.25), (json!(1.504), 1.5)] {
        assert_eq!(set("canvas.zoom_speed", value).unwrap().as_f64(), Some(becomes));
    }
    for (name, bad) in [
        ("appearance.theme", json!("Dark")),
        ("appearance.theme", json!(1)),
        ("appearance.interface_size", json!("120")),
        ("appearance.interface_size", json!(null)),
        ("canvas.zoom_speed", json!([2])),
        ("updates.check", json!("true")),
        ("updates.check", json!(1)),
        ("media.ffmpeg", json!("ffmpeg")),
        ("media.ffmpeg", json!("")),
        ("media.ffmpeg", json!(true)),
        ("media.ffmpeg", json!(format!("{}\0", std::env::temp_dir().display()))),
        ("media.ffmpeg", json!(format!("{}{}", std::env::temp_dir().display(), "x".repeat(5000)))),
    ] {
        let error = set(name, bad.clone()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert!(error.message.starts_with(name) && error.message.contains("takes") && error.message.len() < 120, "{bad}: {}", error.message);
    }
}
