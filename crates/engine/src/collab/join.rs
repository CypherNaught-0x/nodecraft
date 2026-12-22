//! Join links (#698): where a shared project is and what lets someone in, as one line of text
//! to send a person. `wss://relay.example/#room=<64 hex>` comes in by the room id, as its
//! owner; `wss://relay.example/#link=<64 hex>` through a share link, in its role.
//!
//! What follows the `#` is the capability. A link's `Debug` output leaves it out, no error
//! repeats a link, and only [`JoinLink::reveal`] writes one out whole.
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use nodecraft_sync::{LinkKey, RoomId};
use nodecraft_types::{Error, ErrorKind};

use super::Collab;
use crate::session::Session;

/// The longest relay address taken, from settings, a command or a link.
pub const MAX_RELAY_BYTES: usize = 2048;

/// What lets the holder of a join link in.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Key {
    /// The room id: its holder is the owner.
    Room(RoomId),
    /// A share link's key, in the link's role.
    Link(LinkKey),
}

#[derive(Clone, PartialEq, Eq)]
pub struct JoinLink {
    relay: String,
    key: Key,
}

impl JoinLink {
    pub fn new(relay: &str, key: Key) -> Result<Self, Error> {
        Ok(Self { relay: relay_address(relay)?, key })
    }

    /// A link to a new room on `relay`, named from the platform's random source.
    pub fn new_room(relay: &str) -> Result<Self, Error> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| Error::new(ErrorKind::Internal, "room entropy is unavailable"))?;
        Self::new(relay, Key::Room(RoomId::from_bytes(bytes)))
    }

    pub fn relay(&self) -> &str {
        &self.relay
    }

    pub fn key(&self) -> &Key {
        &self.key
    }

    /// The whole link, for the person to copy and send. Whoever holds it can come in.
    pub fn reveal(&self) -> String {
        match &self.key {
            Key::Room(room) => format!("{}#room={}", self.relay, room.as_str()),
            Key::Link(link) => format!("{}#link={}", self.relay, link.as_str()),
        }
    }

    /// Shares `session` in this link's room; only a room id shares.
    pub fn share(&self, session: &Session) -> Result<Collab, Error> {
        match &self.key {
            Key::Room(room) => Collab::share(session, room.clone()),
            Key::Link(_) => Err(Error::new(ErrorKind::InvalidInput, "a share link joins a project; it can't share one")),
        }
    }

    /// Shares `project`, a session's document at `revision`, as [`Self::share`] does.
    pub fn share_project(&self, project: &nodecraft_graph::Project, revision: u64) -> Result<Collab, Error> {
        match &self.key {
            Key::Room(room) => Collab::share_project(project, revision, room.clone()),
            Key::Link(_) => Err(Error::new(ErrorKind::InvalidInput, "a share link joins a project; it can't share one")),
        }
    }

    /// Joins the room this link opens.
    pub fn join(&self) -> Collab {
        match &self.key {
            Key::Room(room) => Collab::join(room.clone()),
            Key::Link(link) => Collab::join_link(link.clone()),
        }
    }
}

impl FromStr for JoinLink {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Error> {
        let unreadable = || Error::new(ErrorKind::InvalidInput, "a join link is a ws:// or wss:// relay address, then #room= or #link= and 64 hex digits");
        let (relay, key) = value.trim().split_once('#').ok_or_else(unreadable)?;
        let key = if let Some(room) = key.strip_prefix("room=") {
            Key::Room(room.parse().map_err(|_| unreadable())?)
        } else if let Some(link) = key.strip_prefix("link=") {
            Key::Link(link.parse().map_err(|_| unreadable())?)
        } else {
            return Err(unreadable());
        };
        Self::new(relay, key)
    }
}

/// The relay shows; the key stays out of logs.
impl fmt::Debug for JoinLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinLink").field("relay", &self.relay).field("key", &self.key).finish()
    }
}

/// A relay address as NodeCraft connects to it: `ws://` or `wss://`, a host, at most
/// [`MAX_RELAY_BYTES`], and nothing but visible ASCII. Errors don't repeat the address.
pub fn relay_address(value: &str) -> Result<String, Error> {
    let value = value.trim();
    if value.len() > MAX_RELAY_BYTES {
        return Err(Error::new(ErrorKind::InvalidInput, format!("a relay address is at most {MAX_RELAY_BYTES} bytes")));
    }
    let Some(rest) = value.strip_prefix("ws://").or_else(|| value.strip_prefix("wss://")) else {
        return Err(Error::new(ErrorKind::InvalidInput, "a relay address starts with ws:// or wss://"));
    };
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() || host.contains('@') || !value.bytes().all(|b| b.is_ascii_graphic() && b != b'#') {
        return Err(Error::new(ErrorKind::InvalidInput, "a relay address is ws:// or wss:// and a host, with an optional port and path"));
    }
    Ok(value.to_owned())
}

/// A relay address as a person gives it to share through: as [`relay_address`], or without its
/// start, which is then `wss://`, or `ws://` for a relay on this machine or the local network,
/// where a certificate is rare.
pub fn relay_to_share(value: &str) -> Result<String, Error> {
    let value = value.trim();
    let start = value.split(':').next().unwrap_or_default().to_ascii_lowercase();
    if value.is_empty() || value.contains("://") || ["ws", "wss", "http", "https"].contains(&start.as_str()) {
        return relay_address(value);
    }
    let open = relay_address(&format!("ws://{value}"))?;
    if sent_in_the_open(&open) { relay_address(&format!("wss://{value}")) } else { Ok(open) }
}

/// Whether what goes through `relay` can be read on its way: a `ws://` address that isn't on this
/// machine or the local network. A name that says neither counts as somewhere else.
pub fn sent_in_the_open(relay: &str) -> bool {
    relay.strip_prefix("ws://").is_some_and(|rest| !is_near(host(rest)))
}

/// Whether `relay` is a `ws://` address on this machine, which browsers let an https page open.
pub fn on_this_machine(relay: &str) -> bool {
    relay.strip_prefix("ws://").is_some_and(|rest| is_here(host(rest)))
}

/// The host of `rest`, an address past its scheme.
fn host(rest: &str) -> &str {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    }
}

fn is_here(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    match host.parse::<IpAddr>() {
        Ok(address) => address.to_canonical().is_loopback(),
        Err(_) => host == "localhost" || host.ends_with(".localhost"),
    }
}

fn is_near(host: &str) -> bool {
    if is_here(host) {
        return true;
    }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    match host.parse::<IpAddr>().map(|address| address.to_canonical()) {
        Ok(IpAddr::V4(address)) => address.is_private() || address.is_link_local(),
        Ok(IpAddr::V6(address)) => address.is_unique_local() || address.is_unicast_link_local(),
        // A name with no dot, or under a name kept for local networks, is looked up on this one.
        Err(_) => !host.contains('.') || [".local", ".lan", ".internal", ".home.arpa"].iter().any(|end| host.ends_with(end)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn a_link_reads_back_as_it_was_written() {
        for text in
            [format!("ws://relay.example:7070/#room={HEX}"), format!("ws://127.0.0.1:9/rooms#link={HEX}"), format!("wss://relay.example/share#room={HEX}")]
        {
            let link: JoinLink = text.parse().unwrap();
            assert_eq!(link.reveal(), text);
        }
        let made = JoinLink::new_room("ws://relay.example").unwrap();
        assert_eq!(made.reveal().parse::<JoinLink>().unwrap(), made);
    }

    #[test]
    fn an_address_without_its_start_is_secure_unless_it_is_near() {
        for (given, address) in [
            ("relay.example", "wss://relay.example"),
            (" relay.example:7343/share ", "wss://relay.example:7343/share"),
            ("8.8.8.8:7070", "wss://8.8.8.8:7070"),
            ("localhost:7070", "ws://localhost:7070"),
            ("192.168.1.20:7070", "ws://192.168.1.20:7070"),
            ("studio.local", "ws://studio.local"),
            ("ws://relay.example", "ws://relay.example"),
            ("wss://localhost", "wss://localhost"),
        ] {
            assert_eq!(relay_to_share(given).unwrap(), address);
        }
        for bad in ["", "  ", "wss:/relay", "http:relay.example", "http://relay.example", "me@relay.example", "re lay", "/share", "relay#room"] {
            assert!(relay_to_share(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_plain_relay_beyond_the_local_network_is_in_the_open() {
        for relay in [
            "ws://relay.example:7070",
            "ws://8.8.8.8/",
            "ws://172.32.0.1",
            "ws://[2001:db8::1]:7070/",
            "ws://127.example.com",
            "ws://10.example",
            "ws://localhost.example",
        ] {
            assert!(sent_in_the_open(relay), "{relay}");
        }
        for relay in [
            "wss://relay.example",
            "ws://127.0.0.1:7070/",
            "ws://LOCALHOST",
            "ws://[::1]:7070",
            "ws://10.0.0.4",
            "ws://172.16.0.1",
            "ws://192.168.1.2:9/x",
            "ws://169.254.7.7",
            "ws://[fd00::7]",
            "ws://[fe80::1]:7070",
            "ws://studio",
            "ws://studio.local:7070",
        ] {
            assert!(!sent_in_the_open(relay), "{relay}");
        }
        assert!(on_this_machine("ws://127.0.0.1:7070/") && on_this_machine("ws://sub.localhost") && on_this_machine("ws://[::1]"));
        assert!(!on_this_machine("ws://127.example.com") && !on_this_machine("ws://10.0.0.4") && !on_this_machine("wss://localhost"));
    }

    #[test]
    fn a_bad_link_is_refused_without_repeating_it() {
        for text in [
            HEX.to_string(),
            format!("http://relay/#room={HEX}"),
            format!("ws://#room={HEX}"),
            format!("ws://me@relay/#room={HEX}"),
            format!("ws://relay/#room={}", &HEX[1..]),
            format!("ws://relay/#door={HEX}"),
            format!("ws://re lay/#room={HEX}"),
            format!("ws://{}/#room={HEX}", "r".repeat(MAX_RELAY_BYTES)),
            format!("wss://#room={HEX}"),
            format!("wss://me@relay/#room={HEX}"),
            format!("https://relay/#room={HEX}"),
        ] {
            let error = text.parse::<JoinLink>().unwrap_err();
            assert!(!error.message.contains(&HEX[8..40]), "{text}: {}", error.message);
        }
        assert_eq!(relay_address(" wss://relay.example:443/share ").unwrap(), "wss://relay.example:443/share");
        assert_eq!(relay_address("wss:/relay").unwrap_err().kind, ErrorKind::InvalidInput);
    }

    #[test]
    fn debug_output_leaves_the_key_out() {
        let link: JoinLink = format!("ws://relay/#link={HEX}").parse().unwrap();
        let shown = format!("{link:?}");
        assert!(shown.contains("ws://relay/") && !shown.contains(&HEX[..16]), "{shown}");
    }
}
