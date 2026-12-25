//! Sharing a session live from the app (#698), through a relay (`nodecraft-cli relay`).
//!
//! - `share.start {relay?}` (human only): shares this project in a new room on `relay`, or on the
//!   relay settings name. The join link that lets others in is shown in the app, on request.
//! - `share.resume` (human only): shares this project again in the room it was last shared in from
//!   this computer, so its links and the people who have them find it again.
//! - `share.join {link}` (human only): opens the project a join link shares, in a new window.
//! - `share.set_name {name}` (human only): what this person is called to the others in a room they
//!   come into by the join link; the relay passes it on and nobody checks it.
//! - `share.stop`: stops sharing; the project stays open here as it is.
//! - `share.status` (read-only): whether this session is shared, and how it is going.
//!
//! The host does the work: it provides [`LIVE_SERVICE`] and connects on a thread of its own. A
//! host that can't share (the CLI, the browser for now) doesn't provide it, and the commands
//! say so.

use crate::collab::{JoinLink, MAX_RELAY_BYTES, relay_to_share};
use crate::commands::{CommandSpec, Context, Effect, params};
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};

/// The host service the `share.start`, `share.resume`, `share.join`, `share.set_name`,
/// `share.stop` and `share.status` commands ask. Requests are `{op: "start", relay?}`,
/// `{op: "resume"}`, `{op: "join", link}`, `{op: "name", name}`, `{op: "stop"}` and
/// `{op: "status"}`; the relay and the name are checked and the link read before they reach it.
pub const LIVE_SERVICE: &str = "share.session";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartParams {
    #[serde(default)]
    relay: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JoinParams {
    link: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameParams {
    /// Null for none, but never left out.
    #[serde(deserialize_with = "Option::deserialize")]
    name: Option<String>,
}

impl NameParams {
    /// The name without surrounding spaces, if it will do; `None` for none.
    fn checked(self) -> Result<Option<String>, Error> {
        let name = self.name.map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
        if let Some(name) = &name {
            nodecraft_graph::validate_author(name)?;
        }
        Ok(name)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoParams {}

fn host(c: &Context<'_>) -> Result<(), Error> {
    if c.services.contains(LIVE_SERVICE) { Ok(()) } else { Err(Error::new(ErrorKind::Unsupported, "this app can't share a project live")) }
}

fn enabled_start(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    if let Some(relay) = params::<StartParams>(value)?.relay {
        relay_to_share(&relay)?;
    }
    host(c)
}

fn run_start(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_start(c, value)?;
    let relay = params::<StartParams>(value)?.relay.map(|relay| relay_to_share(&relay)).transpose()?;
    Ok(Effect::Service { capability: LIVE_SERVICE, request: json!({"op": "start", "relay": relay}) })
}

fn enabled_join(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    params::<JoinParams>(value)?.link.parse::<JoinLink>()?;
    host(c)
}

fn run_join(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_join(c, value)?;
    let link = params::<JoinParams>(value)?.link.parse::<JoinLink>()?;
    Ok(Effect::Service { capability: LIVE_SERVICE, request: json!({"op": "join", "link": link.reveal()}) })
}

fn enabled_name(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    params::<NameParams>(value)?.checked()?;
    host(c)
}

fn run_name(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_name(c, value)?;
    let name = params::<NameParams>(value)?.checked()?;
    Ok(Effect::Service { capability: LIVE_SERVICE, request: json!({"op": "name", "name": name}) })
}

fn enabled_plain(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    params::<NoParams>(value)?;
    host(c)
}

fn run_stop(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_plain(c, value)?;
    Ok(Effect::Service { capability: LIVE_SERVICE, request: json!({"op": "stop"}) })
}

fn run_resume(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_plain(c, value)?;
    Ok(Effect::Service { capability: LIVE_SERVICE, request: json!({"op": "resume"}) })
}

fn run_status(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_plain(c, value)?;
    Ok(Effect::Service { capability: LIVE_SERVICE, request: json!({"op": "status"}) })
}

fn schema(required: &[&str], properties: Value) -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": required, "properties": properties})
}

fn start_schema() -> Value {
    schema(
        &[],
        json!({"relay": {"type": ["string", "null"], "maxLength": MAX_RELAY_BYTES, "pattern": "^\\s*(wss?://)?[^\\s:/@]", "description": "The relay to share through: wss://relay.example, or ws:// for one on this machine or the local network. Without its start it is wss://, or ws:// for an address on the local network. Absent for the one in settings."}}),
    )
}

fn join_schema() -> Value {
    schema(
        &["link"],
        json!({"link": {"type": "string", "maxLength": MAX_RELAY_BYTES + 80, "description": "A join link: wss://relay/#room=… or wss://relay/#link=…, or the same with ws://"}}),
    )
}

fn name_schema() -> Value {
    schema(
        &["name"],
        json!({"name": {"type": ["string", "null"], "maxLength": nodecraft_graph::MAX_AUTHOR_BYTES, "description": "What the others see: at most 128 bytes, no control characters. Null or blank for none."}}),
    )
}

fn plain_schema() -> Value {
    schema(&[], json!({}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "share.start",
            label: "Share live",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: start_schema,
            params_doc: "{relay?} -> {sharing: true}. Shares this project live in a new room (its own join link; people with the links of an earlier room can't follow) on `relay` (a wss:// address, or ws:// for one on this machine or the local network), or on `[share] relay` in settings. Others join with the join link, which the app shows on request and never returns here. A relay may ask for an access token: the one kept in the keychain for it is used (`keys.set` with the account `relay:<host>[:<port>]`, or the Share panel). Refused while this session is shared or joined already. Human only.",
            enabled: enabled_start,
            run: run_start,
        },
        CommandSpec {
            id: "share.resume",
            label: "Resume sharing",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: plain_schema,
            params_doc: "{} -> {sharing: true}. Shares this project live again in the room it was last shared in from this computer, on the same relay: the join link and the share links people have work again. What was changed here since then goes to the room, and what others did there comes in. `share.status` says which room that is (`resume`). Refused while this session is shared or joined, when no room is kept, and from a recovered project or another copy than the file last saved with the room, as that could undo what others did: `share.start` makes a new room. Human only.",
            enabled: enabled_plain,
            run: run_resume,
        },
        CommandSpec {
            id: "share.join",
            label: "Join a shared project",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: join_schema,
            params_doc: "{link} -> {opening: true}. Opens the project a join link shares, in a new window, as its owner (#room=) or in a share link's role (#link=). Human only.",
            enabled: enabled_join,
            run: run_join,
        },
        CommandSpec {
            id: "share.set_name",
            label: "Set your name for live sharing",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: name_schema,
            params_doc: "{name: string|null} -> {name}. What this person is called to the others in a shared project they share or join with the join link (#room=), kept in settings for the next time; null for none, and they are called Owner. It is taken up on the next connection, not the one open now. Nobody checks it. Who comes in with a share link is called what the link says instead. Human only.",
            enabled: enabled_name,
            run: run_name,
        },
        CommandSpec {
            id: "share.stop",
            label: "Stop sharing live",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: plain_schema,
            params_doc: "{} -> {sharing: false}. Leaves the shared session; the project stays open here as it is, and others keep theirs. Share links are not taken back by it: a relay that keeps projects goes on letting their holders in (`share.link_revoke` stops that). Refused when nothing is shared.",
            enabled: enabled_plain,
            run: run_stop,
        },
        CommandSpec {
            id: "share.status",
            label: "Live sharing status",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: plain_schema,
            params_doc: "{} -> {state: off|connecting|catching_up|waiting|live|reconnecting, role?, waiting_for_assets?, asset_bytes_received?, asset_bytes_total?, unusable_assets?, needs_newer?: {parts, read_only}, encrypted?, resume?, last_room?}. How this session's live sharing is going. `needs_newer` counts what a newer NodeCraft made that this one can't read (the room keeps it), and says whether this session may only read because of it. `encrypted` is false when what goes through the relay can be read on its way: a ws:// relay beyond the local network. While off, `resume?: {relay, shared}` names the room `share.resume` goes back to and when it was last shared (seconds since 1970); `last_room?: {relay, shared}` is one it can't go back to from what is open, which isn't the file last saved with the room. Never holds the join link. Read-only.",
            enabled: enabled_plain,
            run: run_status,
        },
    ]
}
