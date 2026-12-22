//! What a person opens in the shell to find their way: the quick-add palette (`view.palette`) and
//! the list of keyboard shortcuts (`view.shortcuts`).
//!
//! They change only what is on screen, never the document. A frontend that has them [`install`]s
//! an [`Opened`] and opens what it holds on its next frame; elsewhere (`nodecraft-cli`, a headless
//! session) the commands are refused as unsupported.
use std::cell::Cell;
use std::rc::Rc;

use crate::commands::{CommandSpec, Context, Effect, params};
use crate::session::Session;
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};

/// The host service the commands ask.
pub const SERVICE: &str = "view.open";
pub const PALETTE: &str = "view.palette";
pub const SHORTCUTS: &str = "view.shortcuts";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Palette,
    Shortcuts,
}

/// What was asked for and isn't open yet, shared between the frontend and the session.
#[derive(Clone, Debug, Default)]
pub struct Opened(Rc<Cell<Option<View>>>);

impl Opened {
    pub fn take(&self) -> Option<View> {
        self.0.take()
    }
}

/// Gives `session` a frontend that opens what is put in `opened`.
pub fn install(session: &mut Session, opened: Opened) -> Result<(), Error> {
    session.register_host_service(SERVICE, move |request: &Value| {
        let view = match request.get("open").and_then(Value::as_str) {
            Some("palette") => View::Palette,
            Some("shortcuts") => View::Shortcuts,
            _ => return Err(Error::new(ErrorKind::InvalidInput, "malformed request to open a view")),
        };
        opened.0.set(Some(view));
        Ok(json!({"accepted": true}))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn open(c: &Context<'_>, value: &Value, view: &str) -> Result<Effect, Error> {
    let Empty {} = params(value)?;
    if !c.services.contains(SERVICE) {
        return Err(Error::new(ErrorKind::Unsupported, "this host has no window to open it in"));
    }
    Ok(Effect::Service { capability: SERVICE, request: json!({"open": view}) })
}

fn empty_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "properties": {}, "required": []})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: PALETTE,
            label: "Add a node or run a command",
            shortcut: Some("Command+K"),
            alternate_shortcuts: &[],
            input_schema: empty_schema,
            params_doc: "{} -> {accepted: true}; opens the quick-add palette in the middle of the open canvas. In the app only. No document change.",
            enabled: |c, v| open(c, v, "palette").map(|_| ()),
            run: |c, v| open(c, v, "palette"),
        },
        CommandSpec {
            id: SHORTCUTS,
            label: "Keyboard shortcuts",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: empty_schema,
            params_doc: "{} -> {accepted: true}; opens the list of keyboard shortcuts. In the app only. No document change.",
            enabled: |c, v| open(c, v, "shortcuts").map(|_| ()),
            run: |c, v| open(c, v, "shortcuts"),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frontend_gets_what_was_asked_for_once_and_a_headless_session_refuses() {
        let mut session = Session::new(nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([11; 16]), "Views").unwrap()).unwrap();
        for id in [PALETTE, SHORTCUTS] {
            assert_eq!(session.dispatch(id, &json!({})).unwrap_err().kind, ErrorKind::Unsupported);
        }
        let opened = Opened::default();
        install(&mut session, opened.clone()).unwrap();
        for (id, view) in [(PALETTE, View::Palette), (SHORTCUTS, View::Shortcuts)] {
            assert!(session.dispatch(id, &json!({"x": 1})).is_err());
            assert_eq!(opened.take(), None);
            session.dispatch(id, &json!({})).unwrap();
            assert_eq!((opened.take(), opened.take()), (Some(view), None));
        }
        assert!(!session.can_undo());
    }
}
