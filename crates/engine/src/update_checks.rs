//! Whether NodeCraft looks for a newer release at startup, and the pair of commands that change
//! it: `app.update_checks_on` and `app.update_checks_off`.
//!
//! The choice is a setting of this installation (`[updates] check`), never of a project, so the
//! commands record no document change and no undo step. The desktop app [`install`]s an
//! [`UpdateChecks`] it shares with the session: the commands read it to say what they would do,
//! the service they ask sets it, and the app saves whatever it holds. Where nothing checks for
//! updates (`nodecraft-cli`, the browser) they are refused as unsupported.
use std::cell::Cell;
use std::rc::Rc;

use crate::commands::{CommandSpec, Context, Effect, params};
use crate::session::Session;
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};

/// The host service the commands ask.
pub const SERVICE: &str = "updates.startup";
/// Turns the startup check on. The notice that says it is off offers this as its Undo.
pub const ON: &str = "app.update_checks_on";
pub const OFF: &str = "app.update_checks_off";

/// Whether the app checks at startup, shared between it and the session.
#[derive(Clone, Debug)]
pub struct UpdateChecks(Rc<Cell<bool>>);

impl UpdateChecks {
    pub fn new(on: bool) -> Self {
        Self(Rc::new(Cell::new(on)))
    }

    pub fn get(&self) -> bool {
        self.0.get()
    }

    pub fn set(&self, on: bool) {
        self.0.set(on);
    }
}

/// Gives `session` the app's choice: the commands read `checks` and set it.
pub fn install(session: &mut Session, checks: UpdateChecks) -> Result<(), Error> {
    let shared = checks.clone();
    session.register_host_service(SERVICE, move |request: &Value| {
        let on = request.get("on").and_then(Value::as_bool).ok_or_else(|| Error::new(ErrorKind::InvalidInput, "malformed startup check request"))?;
        shared.set(on);
        Ok(json!({"check": on}))
    })?;
    session.swap_resource(Some(checks));
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn enabled(c: &Context<'_>, value: &Value, on: bool) -> Result<(), Error> {
    let Empty {} = params(value)?;
    match c.resources.get::<UpdateChecks>() {
        Some(checks) if c.services.contains(SERVICE) => match (on, checks.get()) {
            (true, true) => Err(Error::new(ErrorKind::Conflict, "NodeCraft already checks for updates at startup")),
            (false, false) => Err(Error::new(ErrorKind::Conflict, "NodeCraft already doesn't check for updates at startup")),
            _ => Ok(()),
        },
        _ => Err(Error::new(ErrorKind::Unsupported, "this host doesn't check for updates; the desktop app does")),
    }
}

fn set(c: &Context<'_>, value: &Value, on: bool) -> Result<Effect, Error> {
    enabled(c, value, on)?;
    Ok(Effect::Service { capability: SERVICE, request: json!({"on": on}) })
}

fn empty_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "properties": {}, "required": []})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: ON,
            label: "Check for updates at startup: on",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: empty_schema,
            params_doc: "{} -> {check: true}; looks for a newer release each time the app starts, and remembers it for this installation. Desktop app only; refused when it is on already. No document change.",
            enabled: |c, v| enabled(c, v, true),
            run: |c, v| set(c, v, true),
        },
        CommandSpec {
            id: OFF,
            label: "Check for updates at startup: off",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: empty_schema,
            params_doc: "{} -> {check: false}; stops looking for a newer release at startup, and remembers it for this installation. app.check_updates still checks when asked. Desktop app only; refused when it is off already. No document change.",
            enabled: |c, v| enabled(c, v, false),
            run: |c, v| set(c, v, false),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session::new(nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([10; 16]), "Startup check").unwrap()).unwrap()
    }

    #[test]
    fn each_command_is_offered_only_when_it_changes_something() {
        let mut session = session();
        let checks = UpdateChecks::new(true);
        install(&mut session, checks.clone()).unwrap();
        assert_eq!(session.enabled(ON, &json!({})).unwrap_err().kind, ErrorKind::Conflict);
        assert_eq!(session.dispatch(OFF, &json!({})).unwrap(), json!({"check": false}));
        assert!(!checks.get());
        assert_eq!(session.enabled(OFF, &json!({})).unwrap_err().kind, ErrorKind::Conflict);
        assert_eq!(session.dispatch(ON, &json!({})).unwrap(), json!({"check": true}));
        assert!(checks.get());
        assert!(!session.can_undo(), "a setting, not an edit");
    }

    #[test]
    fn a_host_that_never_checks_refuses_both_and_so_do_unknown_parameters() {
        let mut session = session();
        for id in [ON, OFF] {
            assert_eq!(session.dispatch(id, &json!({})).unwrap_err().kind, ErrorKind::Unsupported);
        }
        install(&mut session, UpdateChecks::new(true)).unwrap();
        for bad in [json!({"on": true}), json!(null), json!([1])] {
            assert!(session.dispatch(OFF, &bad).is_err(), "{bad}");
        }
    }
}
