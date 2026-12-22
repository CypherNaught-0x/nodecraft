//! The look of the window: `view.theme.set` picks the dark or the light theme, `view.motion.set`
//! full or less motion.
//!
//! Both are settings of this installation ([`crate::settings::AppearanceSettings`]), never of a
//! project: the commands record no document change and no undo step. A frontend that draws an
//! interface [`install`]s a [`Look`] it shares with the session; the commands read it to decide
//! what they would do, and the host service they ask sets it. The frontend applies and saves
//! whatever the shared value holds. Without a frontend (`nodecraft-cli`, a headless session) the
//! commands are refused as unsupported.
use std::cell::Cell;
use std::rc::Rc;

use crate::commands::{CommandSpec, Context, Effect, params};
use crate::session::Session;
use crate::settings::{Motion, Theme};
use nodecraft_types::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The host service the commands ask.
pub const SERVICE: &str = "view.appearance";

/// The theme and motion a frontend draws with, shared between it and the session.
#[derive(Clone, Debug, Default)]
pub struct Look(Rc<Cell<(Theme, Motion)>>);

impl Look {
    pub fn theme(&self) -> Theme {
        self.0.get().0
    }

    pub fn motion(&self) -> Motion {
        self.0.get().1
    }

    /// Sets the theme, as a frontend does when it reads its settings.
    pub fn set_theme(&self, theme: Theme) {
        self.0.set((theme, self.motion()));
    }

    /// Sets the motion, as a frontend does when it reads its settings.
    pub fn set_motion(&self, motion: Motion) {
        self.0.set((self.theme(), motion));
    }
}

/// What a command asks of the window: exactly one of its settings.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
enum Change {
    Theme(Theme),
    Motion(Motion),
}

/// Gives `session` the frontend's look: the commands read `look` and set it.
pub fn install(session: &mut Session, look: Look) -> Result<(), Error> {
    let shared = look.clone();
    session.register_host_service(SERVICE, move |request: &Value| {
        let change = Change::deserialize(request).map_err(|_| Error::new(ErrorKind::InvalidInput, "malformed appearance request"))?;
        Ok(match change {
            Change::Theme(theme) => {
                let previous = shared.theme();
                shared.set_theme(theme);
                json!({"theme": theme, "previous": previous})
            }
            Change::Motion(motion) => {
                let previous = shared.motion();
                shared.set_motion(motion);
                json!({"motion": motion, "previous": previous})
            }
        })
    })?;
    // Only once the service is there, so a failed install leaves no resource behind.
    session.swap_resource(Some(look));
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetTheme {
    theme: Theme,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetMotion {
    motion: Motion,
}

/// `change` as a request to the window, once it's known that there is one.
fn ask(c: &Context<'_>, change: Change) -> Result<Effect, Error> {
    if c.resources.get::<Look>().is_none() || !c.services.contains(SERVICE) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "the theme and motion belong to the app's window; run this in NodeCraft, or through its control channel",
        ));
    }
    let request = serde_json::to_value(change).map_err(|_| Error::new(ErrorKind::Internal, "the appearance request can't be written"))?;
    Ok(Effect::Service { capability: SERVICE, request })
}

fn set_theme(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let SetTheme { theme } = params(value)?;
    ask(c, Change::Theme(theme))
}

fn set_motion(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let SetMotion { motion } = params(value)?;
    ask(c, Change::Motion(motion))
}

fn choice_schema(name: &str, values: [&str; 2], description: &str) -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "properties": {name: {"type": "string", "enum": values, "description": description}}, "required": [name], "additionalProperties": false})
}

fn theme_schema() -> Value {
    choice_schema("theme", ["dark", "light"], "Colours of the whole window")
}

fn motion_schema() -> Value {
    choice_schema("motion", ["full", "less"], "`less` leaves out fades and moving parts")
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "view.theme.set",
            label: "Set theme",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: theme_schema,
            params_doc: "{theme: \"dark\"|\"light\"} -> {theme, previous}; draws the whole window in that theme and remembers it for this installation. App window only; no document change.",
            enabled: |c, v| set_theme(c, v).map(|_| ()),
            run: set_theme,
        },
        CommandSpec {
            id: "view.motion.set",
            label: "Set motion",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: motion_schema,
            params_doc: "{motion: \"full\"|\"less\"} -> {motion, previous}; `less` leaves out fades and moving parts, and is remembered for this installation. App window only; no document change.",
            enabled: |c, v| set_motion(c, v).map(|_| ()),
            run: set_motion,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        let project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([108; 16]), "Appearance").unwrap();
        Session::new(project).unwrap()
    }

    #[test]
    fn without_a_window_both_commands_are_unsupported() {
        let mut session = session();
        for (id, params) in [("view.theme.set", json!({"theme": "light"})), ("view.motion.set", json!({"motion": "less"}))] {
            assert_eq!(session.enabled(id, &params).unwrap_err().kind, ErrorKind::Unsupported, "{id}");
            assert_eq!(session.dispatch(id, &params).unwrap_err().kind, ErrorKind::Unsupported, "{id}");
        }
    }

    #[test]
    fn each_command_sets_its_own_setting_and_leaves_the_document_alone() {
        let mut session = session();
        let look = Look::default();
        install(&mut session, look.clone()).unwrap();
        let before = (session.document().clone(), session.revision(), session.can_undo());
        assert_eq!((look.theme(), look.motion()), (Theme::Dark, Motion::Full));
        assert_eq!(session.dispatch("view.theme.set", &json!({"theme": "light"})).unwrap(), json!({"theme": "light", "previous": "dark"}));
        assert_eq!((look.theme(), look.motion()), (Theme::Light, Motion::Full));
        assert_eq!(session.dispatch("view.motion.set", &json!({"motion": "less"})).unwrap(), json!({"motion": "less", "previous": "full"}));
        assert_eq!((look.theme(), look.motion()), (Theme::Light, Motion::Less));
        // Setting what is already set is no error: an agent needn't ask first.
        assert_eq!(session.dispatch("view.theme.set", &json!({"theme": "light"})).unwrap()["previous"], "light");
        assert_eq!((session.document().clone(), session.revision(), session.can_undo()), before, "view state only");
    }

    #[test]
    fn hostile_values_are_refused_and_change_nothing() {
        let mut session = session();
        let look = Look::default();
        look.set_theme(Theme::Light);
        look.set_motion(Motion::Less);
        install(&mut session, look.clone()).unwrap();
        for (id, bad) in [
            ("view.theme.set", json!({})),
            ("view.theme.set", json!(null)),
            ("view.theme.set", json!({"theme": "Dark"})),
            ("view.theme.set", json!({"theme": "sepia"})),
            ("view.theme.set", json!({"theme": 1})),
            ("view.theme.set", json!({"theme": null})),
            ("view.theme.set", json!({"theme": "dark", "motion": "full"})),
            ("view.motion.set", json!({"motion": "none"})),
            ("view.motion.set", json!({"motion": true})),
            ("view.motion.set", json!({"motion": ["full"]})),
            ("view.motion.set", json!({"theme": "dark"})),
        ] {
            assert_eq!(session.enabled(id, &bad).unwrap_err().kind, ErrorKind::InvalidInput, "{id} {bad}");
            assert_eq!(session.dispatch(id, &bad).unwrap_err().kind, ErrorKind::InvalidInput, "{id} {bad}");
        }
        assert_eq!((look.theme(), look.motion()), (Theme::Light, Motion::Less));
    }
}
