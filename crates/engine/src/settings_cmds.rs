//! `settings.get` and `settings.set`: the settings of [`crate::settings::schema`], as the Settings
//! panel shows them.
//!
//! They are settings of this installation, never of a project: no document change and no undo step.
//! A frontend that draws an interface [`install`]s a [`Desk`] it shares with the session: the
//! commands read it, the host service they ask puts a value on it, and the frontend applies and
//! saves what it finds there on its next frame. The theme, motion and interface size are the same
//! values `view.theme.set`, `view.motion.set` and `view.ui_scale.*` change.
//!
//! Agents, MCP clients and the control channel dispatch the same command as the panel, so the
//! command itself refuses what only a person may set ([`schema::PERSON_ONLY`]) unless the frontend
//! says that a person did it ([`Desk::as_person`]), which no command or parameter can say.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::appearance_cmds::Look;
use crate::commands::{CommandSpec, Context, Effect, params};
use crate::session::Session;
use crate::settings::NodeCraftSettings;
use crate::settings::schema::{self, Control, SETTINGS, Setting};
use crate::ui_scale_cmds::UiScale;
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};

/// The host service `settings.set` asks.
pub const SERVICE: &str = "settings.window";
pub const GET: &str = "settings.get";
pub const SET: &str = "settings.set";

/// The settings a window uses, shared between it and the session.
#[derive(Clone, Debug)]
pub struct Desk(Rc<Held>);

#[derive(Debug)]
struct Held {
    look: Look,
    scale: UiScale,
    /// The others; the look and the size in here are never read.
    rest: RefCell<NodeCraftSettings>,
    offers: Cell<fn(&Setting) -> bool>,
    person: Cell<bool>,
}

impl Desk {
    /// Over the look and size the window's other commands change. It offers no other setting until
    /// [`Self::offer`] says so.
    pub fn new(look: Look, scale: UiScale) -> Self {
        let offers: fn(&Setting) -> bool = |setting| setting.web;
        Self(Rc::new(Held { look, scale, rest: RefCell::default(), offers: Cell::new(offers), person: Cell::new(false) }))
    }

    /// Which settings do something in this window.
    pub fn offer(&self, offers: fn(&Setting) -> bool) {
        self.0.offers.set(offers);
    }

    /// The settings this window has, in the panel's order.
    pub fn offered(&self) -> impl Iterator<Item = &'static Setting> + use<> {
        let offers = self.0.offers.get();
        SETTINGS.iter().filter(move |setting| offers(setting))
    }

    /// The settings as they are now.
    pub fn get(&self) -> NodeCraftSettings {
        let mut now = self.0.rest.try_borrow().map(|rest| rest.clone()).unwrap_or_default();
        now.appearance.theme = self.0.look.theme();
        now.appearance.motion = self.0.look.motion();
        now.appearance.interface_size = self.0.scale.get();
        now
    }

    /// Puts what the frontend uses on the desk, except the look and the size, which are shared.
    pub fn put(&self, settings: &NodeCraftSettings) {
        if let Ok(mut rest) = self.0.rest.try_borrow_mut() {
            *rest = settings.clone();
        }
    }

    /// Runs `act` as a person's own doing: a `settings.set` it dispatches may set anything.
    pub fn as_person<R>(&self, act: impl FnOnce() -> R) -> R {
        /// Ends with the call, also when it panics.
        struct Ends<'a>(&'a Cell<bool>);
        impl Drop for Ends<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        self.0.person.set(true);
        let _ends = Ends(&self.0.person);
        act()
    }

    fn change(&self, setting: &Setting, value: &Value) -> Result<Value, Error> {
        let before = self.get();
        let mut after = before.clone();
        let value = setting.set(&mut after, value)?;
        self.0.look.set_theme(after.appearance.theme);
        self.0.look.set_motion(after.appearance.motion);
        self.0.scale.set(after.appearance.interface_size);
        self.put(&after);
        Ok(json!({"name": setting.name, "value": value, "previous": setting.get(&before)}))
    }
}

/// Gives `session` the frontend's settings: the commands read `desk` and set it.
pub fn install(session: &mut Session, desk: Desk) -> Result<(), Error> {
    let shared = desk.clone();
    session.register_host_service(SERVICE, move |request: &Value| {
        let malformed = || Error::new(ErrorKind::InvalidInput, "malformed settings request");
        let setting = request.get("name").and_then(Value::as_str).and_then(schema::find).ok_or_else(malformed)?;
        shared.change(setting, request.get("value").ok_or_else(malformed)?)
    })?;
    // Only once the service is there, so a failed install leaves no resource behind.
    session.swap_resource(Some(desk));
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Get {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    name: String,
    value: Value,
}

fn desk<'a>(c: &'a Context<'_>) -> Result<&'a Desk, Error> {
    match c.resources.get::<Desk>() {
        Some(desk) if c.services.contains(SERVICE) => Ok(desk),
        _ => Err(Error::new(ErrorKind::Unsupported, "these settings belong to the app's window; run this in NodeCraft, or through its control channel")),
    }
}

/// The setting called `name`, if this window has it.
fn named(desk: &Desk, name: &str) -> Result<&'static Setting, Error> {
    if let Some(setting) = desk.offered().find(|setting| setting.name == name) {
        return Ok(setting);
    }
    let there: Vec<_> = desk.offered().map(|setting| setting.name).collect();
    // Not the name that was asked for: errors go to logs, and somebody may have put a key there.
    Err(Error::new(ErrorKind::NotFound, format!("this window has no setting of that name; it has {}", there.join(", "))))
}

fn described(setting: &Setting, now: &NodeCraftSettings) -> Value {
    let mut out = json!({
        "name": setting.name,
        "section": setting.section.title(),
        "label": setting.label,
        "about": setting.about,
        "takes": setting.takes(),
        "person_only": setting.person_only().is_some(),
    });
    // What only a person sets may say something about them, such as where their programs are.
    if let (None, Some(out)) = (setting.person_only(), out.as_object_mut()) {
        out.insert("value".into(), setting.get(now));
        out.insert("default".into(), setting.default());
    }
    out
}

fn get(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let Get { name } = params(value)?;
    let desk = desk(c)?;
    let now = desk.get();
    let settings: Vec<Value> = match name {
        Some(name) => vec![described(named(desk, &name)?, &now)],
        None => desk.offered().map(|setting| described(setting, &now)).collect(),
    };
    Ok(Effect::None { result: json!({"settings": settings}) })
}

fn set(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let Set { name, value } = params(value)?;
    let desk = desk(c)?;
    let setting = named(desk, &name)?;
    if let Some(why) = setting.person_only().filter(|_| !desk.0.person.get()) {
        return Err(Error::new(ErrorKind::Forbidden, format!("only a person sets {}, in the Settings panel: {why}", setting.name)));
    }
    let value = setting.check(&value)?;
    Ok(Effect::Service { capability: SERVICE, request: json!({"name": setting.name, "value": value}) })
}

fn get_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "properties": {
        "name": {"type": "string", "enum": names(|_| true), "description": "One setting; all of them without it"},
    }, "required": []})
}

fn set_schema() -> Value {
    let choices: Vec<Value> = SETTINGS
        .iter()
        .filter(|setting| setting.person_only().is_none())
        .map(|setting| {
            let value = match setting.control {
                Control::Choice(words) => json!({"type": "string", "enum": words.iter().map(|(word, _)| *word).collect::<Vec<_>>()}),
                Control::Number { min, max, .. } => {
                    json!({"type": "number", "description": format!("From {min} to {max}; a number outside is brought into it")})
                }
                Control::Switch => json!({"type": "boolean"}),
                Control::Program => json!({"type": ["string", "null"]}),
            };
            json!({"properties": {"name": {"const": setting.name}, "value": value}})
        })
        .collect();
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "properties": {
        "name": {"type": "string", "enum": names(|setting| setting.person_only().is_none()), "description": "The setting, as settings.get names it"},
        "value": {"description": "What it is set to"},
    }, "required": ["name", "value"], "anyOf": choices})
}

fn names(which: fn(&Setting) -> bool) -> Vec<&'static str> {
    SETTINGS.iter().filter(|setting| which(setting)).map(|setting| setting.name).collect()
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: GET,
            label: "List settings",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: get_schema,
            params_doc: "{name?} -> {settings: [{name, section, label, about, takes, person_only, value?, default?}]}; the settings of the Settings panel, or the one named. One only a person may set comes without its value. App window only; no document change.",
            enabled: |c, v| get(c, v).map(|_| ()),
            run: get,
        },
        CommandSpec {
            id: SET,
            label: "Change a setting",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: set_schema,
            params_doc: "{name, value} -> {name, value, previous}; changes one setting at once and remembers it for this installation. A number outside its range is brought into it. What concerns money, keys, access, programs to run or updates is refused: only a person sets those. App window only; no document change.",
            enabled: |c, v| set(c, v).map(|_| ()),
            run: set,
        },
    ]
}

#[cfg(test)]
#[path = "settings_cmds_tests.rs"]
mod tests;
