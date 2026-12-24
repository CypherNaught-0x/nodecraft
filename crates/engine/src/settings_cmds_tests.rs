use super::*;
use crate::settings::{Theme, schema::AGENTS_MAY_SET, schema::PERSON_ONLY};

fn session() -> Session {
    let project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([28; 16]), "Settings").unwrap();
    Session::new(project).unwrap()
}

fn with_desk() -> (Session, Desk) {
    let mut session = session();
    let desk = Desk::new(Look::default(), UiScale::default());
    install(&mut session, desk.clone()).unwrap();
    desk.offer(|_| true);
    (session, desk)
}

fn try_set(session: &mut Session, name: &str, value: Value) -> Result<Value, Error> {
    session.dispatch(SET, &json!({"name": name, "value": value}))
}

#[test]
fn without_a_window_both_are_unsupported() {
    let mut session = session();
    for (id, params) in [(GET, json!({})), (SET, json!({"name": "canvas.scroll", "value": "zoom"}))] {
        assert_eq!(session.enabled(id, &params).unwrap_err().kind, ErrorKind::Unsupported);
        assert_eq!(session.dispatch(id, &params).unwrap_err().kind, ErrorKind::Unsupported);
    }
}

#[test]
fn a_set_answers_what_it_became_and_was_and_leaves_the_document_alone() {
    let (mut session, desk) = with_desk();
    let before = (session.document().clone(), session.revision(), session.can_undo());
    assert_eq!(try_set(&mut session, "canvas.zoom_speed", json!(99)).unwrap(), json!({"name": "canvas.zoom_speed", "value": 4.0, "previous": 1.0}));
    assert_eq!(try_set(&mut session, "appearance.theme", json!("light")).unwrap()["previous"], "dark");
    // The same value the theme's own command changes.
    assert_eq!(desk.get().appearance.theme, Theme::Light);
    crate::appearance_cmds::install(&mut session, desk.0.look.clone()).unwrap();
    session.dispatch("view.theme.set", &json!({"theme": "dark"})).unwrap();
    let answer = session.dispatch(GET, &json!({"name": "appearance.theme"})).unwrap();
    let theme = &answer["settings"][0];
    assert_eq!((&theme["value"], &theme["default"], &theme["person_only"]), (&json!("dark"), &json!("dark"), &json!(false)));
    assert_eq!((session.document().clone(), session.revision(), session.can_undo()), before);
}

#[test]
fn an_unknown_name_is_refused_with_the_ones_there_are() {
    let (mut session, desk) = with_desk();
    for name in ["theme", "budgets.total_usd_cents", "automation.mcp_server", "keys.accounts", "canvas", "", "\u{7}appearance.theme"] {
        for (id, params) in [(GET, json!({"name": name})), (SET, json!({"name": name, "value": 1}))] {
            let error = session.dispatch(id, &params).unwrap_err();
            assert_eq!(error.kind, ErrorKind::NotFound, "{name}");
            assert!(AGENTS_MAY_SET.iter().all(|there| error.message.contains(there)), "{}", error.message);
        }
    }
    let long = session.dispatch(SET, &json!({"name": "é".repeat(100_000), "value": 1})).unwrap_err().message;
    assert!(long.len() < 600, "{}", long.len());
    // What this window doesn't have is as unknown.
    desk.offer(|setting| setting.web);
    let error = desk.as_person(|| try_set(&mut session, "media.ffmpeg", json!(null))).unwrap_err();
    assert!(error.kind == ErrorKind::NotFound && !error.message.contains("media.ffprobe"), "{}", error.message);
}

#[test]
fn what_is_a_persons_is_refused_without_one_and_its_value_is_not_told() {
    let (mut session, desk) = with_desk();
    let program = std::env::temp_dir().join("someone-s-ffmpeg").to_str().unwrap().to_owned();
    desk.as_person(|| try_set(&mut session, "media.ffmpeg", json!(program))).unwrap();
    let before = desk.get();
    for (name, _) in PERSON_ONLY {
        let value = schema::find(name).unwrap().default();
        for value in [value, json!(true), json!("prerelease"), json!(program)] {
            let error = try_set(&mut session, name, value.clone()).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Forbidden, "{name}");
            assert!(error.message.contains("only a person"), "{}", error.message);
            assert!(session.enabled(SET, &json!({"name": name, "value": value})).is_err());
        }
    }
    // No parameter says that a person did it.
    for more in ["person", "as_person", "human"] {
        assert!(session.dispatch(SET, &json!({"name": "media.ffmpeg", "value": null, more: true})).is_err());
    }
    assert_eq!(desk.get(), before);
    let told = session.dispatch(GET, &json!({})).unwrap();
    assert!(!told.to_string().contains("someone-s"), "{told}");
    for setting in told["settings"].as_array().unwrap() {
        assert_eq!(setting.get("value").is_none(), setting["person_only"] == json!(true), "{setting}");
    }
    assert_eq!(told["settings"].as_array().unwrap().len(), SETTINGS.len());
}

/// It holds for one call only, however that ends.
#[test]
fn being_a_person_ends_with_the_call() {
    let (mut session, desk) = with_desk();
    desk.as_person(|| try_set(&mut session, "updates.check", json!(false))).unwrap();
    assert!(!desk.get().updates.check);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| desk.as_person(|| panic!("mid-way"))));
    assert!(panicked.is_err());
    assert_eq!(try_set(&mut session, "updates.check", json!(true)).unwrap_err().kind, ErrorKind::Forbidden);
}

#[test]
fn hostile_parameters_are_refused_and_change_nothing() {
    let (mut session, desk) = with_desk();
    let before = desk.get();
    for bad in [json!(null), json!([]), json!({}), json!({"name": "canvas.scroll"}), json!({"value": "zoom"}), json!({"name": 3, "value": 1})] {
        assert_eq!(session.dispatch(SET, &bad).unwrap_err().kind, ErrorKind::InvalidInput, "{bad}");
    }
    assert!(session.dispatch(GET, &json!({"name": 3})).is_err() && session.dispatch(GET, &json!({"all": true})).is_err());
    assert_eq!(desk.get(), before);
}
