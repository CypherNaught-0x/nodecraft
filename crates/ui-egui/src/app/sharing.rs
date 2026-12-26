//! Sharing a project live (#698), through a relay (`nodecraft-cli relay`), from the desktop or
//! the browser (#699).
//!
//! `share.start` asks the `share.session` service, which only queues the request; each frame
//! [`NodeCraftApp::tick_sharing`] takes it up: it names a new room, shares the session in it
//! ([`Collab`]) and hands both to a [`Worker`] thread, which opens a `Connection` to the relay
//! on a thread of its own. The browser has no threads: there the connection is the page's
//! `WebSocket`, and the worker's work is done a batch at a time in the frames it is asked for. The worker takes in what came and works out what the session must
//! take to match the room (#714); each frame hands it a copy of the document if that changed,
//! and applies the changesets that come back if nothing was edited meanwhile. A dropped
//! connection leaves the project open and editable; the thread reconnects, and the next hello
//! catches both sides up.
//!
//! `share.join` opens a new window ([`OpenWindow`]) and hands it the join link on its standard
//! input, never its command line, where other people on the machine could read it. That window
//! joins at startup ([`NodeCraftApp::join_live`]) and takes up the shared project once the first
//! update says which it is. The browser joins in the tab it was asked in, once that has no
//! changes of its own to lose.
//!
//! A project shared from this window can be shared again in the same room with `share.resume`,
//! also after a restart ([`resume`]).
//!
//! Everyone in the room sees where the others are ([`presence`], #120).
//!
//! Share in the bar at the right opens the panel: how the session is doing, who is in it
//! ([`presence`]), a link for each person to invite ([`links`]), what they see and what stays
//! private ([`visible`]), the join link for one's own other devices (hidden until asked for), and
//! Stop. Neither the room id nor a link's key reaches a log, a notice or a file here, and both go to
//! the clipboard only when the person presses the button for it.
use super::*;
use crate::controls::{self, Look, Size};
use crate::feedback::{Tone, remark};
use crate::floating;
use crate::icons::Icon;
use crate::type_roles::Role as Type;
use nodecraft_engine::access::Access;
use nodecraft_engine::collab::{Collab, JoinLink, Key, LINKS_SERVICE, Links, Taken, joining, on_this_machine, relay_to_share, sent_in_the_open};
use nodecraft_engine::live_cmds::LIVE_SERVICE;
use nodecraft_engine::secrets::{Account, Secret, SecretStore};
use nodecraft_engine::session::DocumentLineage;
use nodecraft_sync::{AccessToken, Agreed, Role};
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_types::Blake3;
use std::collections::VecDeque;
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
// `std`'s clock isn't there in the browser.
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(not(target_arch = "wasm32"))]
mod connection;
mod links;
mod presence;
mod questions;
mod resume;
#[cfg(not(target_arch = "wasm32"))]
mod spool;
#[cfg(not(target_arch = "wasm32"))]
mod tls;
#[cfg(target_arch = "wasm32")]
use browser as connection;
pub(super) mod visible;
mod worker;

use questions::Question;
use resume::Last;
use worker::{Keeper, Status, Turn, Worker};

/// `Send` on the desktop, where the work runs on a thread of its own; nothing in the browser,
/// where it runs in the frame and what it holds needn't cross threads.
#[cfg(not(target_arch = "wasm32"))]
pub(super) trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> MaybeSend for T {}
#[cfg(target_arch = "wasm32")]
pub(super) trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T> MaybeSend for T {}

/// What the connection tells the app.
#[derive(Debug, PartialEq)]
enum Event {
    /// Connection `n` is open; its first frame is the app's hello.
    Connected(u64),
    /// The relay took the session into its room on connection `n`. Said by the worker, once for each
    /// connection: one that is only open may be to a relay that is full, or doesn't answer.
    Answered(u64),
    Frame(Vec<u8>),
    /// More has come of a large frame that isn't here whole yet. The browser doesn't say.
    #[cfg(not(target_arch = "wasm32"))]
    Arriving,
    /// The connection closed or couldn't open; the next try is in `retry`.
    Dropped {
        why: String,
        retry: Duration,
    },
}

/// Opens a join link in a new window; the app's starts NodeCraft again, tests record it. The
/// browser joins in place instead.
pub(crate) type OpenWindow = Box<dyn FnMut(&str) -> Result<(), Error>>;

/// A host service handler, for the caller to register.
pub(crate) type Handler = Box<dyn FnMut(&serde_json::Value) -> Result<serde_json::Value, Error>>;

/// The most requests waiting for the next frame.
const MAX_ASKS: usize = 8;

enum Ask {
    Start(String),
    Resume,
    Join(JoinLink),
    Name(Option<String>),
    Stop,
}

/// What was asked for in the panel, done once it is drawn.
enum Act {
    Run(&'static str, serde_json::Value),
    /// Makes or changes the link as filled in, and copies a new one.
    PutLink,
    CopyLink(String),
    Ask(Question),
    GoTo(nodecraft_sync::Presence),
    KeepPrivate(CanvasId, bool),
}

/// What the services see between frames.
#[derive(Default)]
struct Shared {
    asks: VecDeque<Ask>,
    /// The relay settings name, if any.
    relay: Option<String>,
    /// Shared or joined, or asked to be.
    live: bool,
    /// The project was shared from here before, in a room it can go back to; or why it can't.
    resumable: bool,
    not_resumable: Option<&'static str>,
    status: serde_json::Value,
}

/// How the connection is going.
#[derive(Debug, Clone, PartialEq)]
enum State {
    Connecting,
    /// The relay has answered on this connection, not only accepted it.
    Connected(u64),
    /// Until the relay answers again: `at` is when the next try starts.
    Reconnecting {
        why: String,
        at: Instant,
    },
}

struct Live {
    link: JoinLink,
    worker: Worker,
    state: State,
    /// As of the worker's last report.
    status: Status,
    /// What this person may do, as last heard: while the connection is away, the relay hasn't
    /// said yet whether that still holds.
    role: Option<Role>,
    /// A joiner whose session hasn't yet taken up the shared project.
    joining: bool,
    /// The document being shared; sharing ends if another takes its place in this window.
    lineage: Option<DocumentLineage>,
    /// The session revision whose document the worker last had.
    sent: Option<u64>,
    /// A turn the worker hasn't answered yet.
    in_flight: bool,
    /// Something came in that the next turn settles.
    dirty: bool,
    /// Where this person last said they are, and when.
    said: Option<nodecraft_sync::Presence>,
    said_at: Option<Instant>,
    /// Shared from here, not joined: it can be shared again in the same room.
    from_here: bool,
    /// The relay took it into the room, now or before: until then there is no room to go back to.
    entered: bool,
    /// Links were changed while the relay was away, which hears of it on the next connection.
    links_unsaid: bool,
    #[cfg(not(target_arch = "wasm32"))]
    /// Its room is kept for after a restart too, once it was entered.
    keeps: bool,
    #[cfg(not(target_arch = "wasm32"))]
    room_kept: bool,
    #[cfg(not(target_arch = "wasm32"))]
    /// The session revision whose document was last kept with the room, and the file it was
    /// saved as.
    kept: Option<(u64, Blake3)>,
    /// What was agreed with the room, once the thread ended by itself.
    agreed: Option<Agreed>,
    /// Who a test says is in the room, whatever the connection reports meanwhile.
    #[cfg(test)]
    cast: Option<Vec<nodecraft_sync::Person>>,
}

/// How a session enters its room.
#[derive(Default)]
struct Entering {
    /// Joined, so it waits for the shared project.
    joining: bool,
    /// It was in this room before.
    again: bool,
    /// The share links the room already has.
    links: Links,
    keeper: Option<Keeper>,
}

/// The owner's share links, kept here so `share.links` is answered at once however busy the
/// worker is.
#[derive(Default)]
struct Desk {
    links: Links,
    role: Option<Role>,
    live: bool,
}

/// The share panel's view state.
#[derive(Default)]
pub(crate) struct Panel {
    pub(crate) open: bool,
    show_link: bool,
    relay: String,
    /// What the relay asks of who shares a project on it, as typed; kept in the keychain once
    /// used, and gone from here.
    token: String,
    join: String,
    /// What the others see, as typed; [`Sharing::called`] once it will do.
    name: String,
    links: links::LinksView,
    /// Every one of the people, and of the project's parts, is listed: the person asked for that.
    all_people: bool,
    all_parts: bool,
    /// What the project holds, for the document and revision it was looked through at.
    about: Option<((nodecraft_types::ProjectId, u64), About)>,
}

/// What the panel says about the project itself.
#[derive(Clone, Default)]
struct About {
    /// The Soul IDs in it.
    handles: nodecraft_engine::soul_ids::Handles,
    parts: visible::Parts,
}

pub(crate) struct Sharing {
    shared: Rc<RefCell<Shared>>,
    desk: Rc<RefCell<Desk>>,
    live: Option<Live>,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    open_window: OpenWindow,
    /// Where the relays' access tokens are kept.
    keys: Arc<dyn SecretStore>,
    pub(crate) panel: Panel,
    /// What this person is called to the others in a room they come into by the join link.
    called: Option<String>,
    /// The keys of the links made here, for the room it is or was last shared in.
    link_keys: links::Keys,
    question: Option<Question>,
    /// The room this window last shared the open project in.
    last: Option<Last>,
    /// The room it was last shared in before that, as kept in the settings folder.
    #[cfg(not(target_arch = "wasm32"))]
    disk: resume::Disk,
}

impl Sharing {
    /// Sharing with `open_window`, and the `share.session` and `share.links` handlers it answers
    /// through.
    pub(crate) fn new(open_window: OpenWindow, keys: Arc<dyn SecretStore>) -> (Self, [(&'static str, Handler); 2]) {
        let shared = Rc::new(RefCell::new(Shared { status: json!({"state": "off"}), ..Shared::default() }));
        let desk: Rc<RefCell<Desk>> = Rc::default();
        let asks = Rc::clone(&shared);
        let session: Handler = Box::new(move |request| ask(&asks, request));
        let links = Rc::clone(&desk);
        let links: Handler = Box::new(move |request| {
            let mut desk = links.try_borrow_mut().map_err(|_| Error::new(ErrorKind::Conflict, "live sharing is busy"))?;
            if !desk.live {
                return Err(Error::new(ErrorKind::Unsupported, "this project isn't shared live"));
            }
            let role = desk.role;
            desk.links.request(role, request, now())
        });
        let sharing = Self {
            shared,
            desk,
            live: None,
            open_window,
            keys,
            panel: Panel::default(),
            called: None,
            link_keys: links::Keys::new(),
            question: None,
            last: None,
            #[cfg(not(target_arch = "wasm32"))]
            disk: resume::Disk::default(),
        };
        (sharing, [(LIVE_SERVICE, session), (LINKS_SERVICE, links)])
    }

    /// Connects to `link`'s relay and takes part in its room through the [`Collab`] `make` makes.
    /// A session that can import `large` assets takes those too large for one frame.
    fn begin(
        &mut self,
        ctx: &egui::Context,
        link: JoinLink,
        make: impl FnOnce() -> Result<Collab, Error> + MaybeSend + 'static,
        entering: Entering,
        large: bool,
    ) -> Result<(), Error> {
        let Entering { joining, again, links, keeper } = entering;
        #[cfg(not(target_arch = "wasm32"))]
        let keeps = keeper.is_some();
        let wake = ctx.clone();
        let mut desk = self.desk.try_borrow_mut().map_err(|_| Error::new(ErrorKind::Conflict, "live sharing is busy"))?;
        // Who comes in by the room id owns it; a link's role comes from the relay.
        let status = Status { role: matches!(link.key(), Key::Room(_)).then_some(Role::Owner), ..Status::default() };
        // Assets too large for one frame come in parts, kept in files until the worker seals
        // them into the session's storage (#700, #842).
        #[cfg(not(target_arch = "wasm32"))]
        let make = move || make().map(|collab| if large { collab.with_spool(Box::new(spool::FileSpool::new())).sealing() } else { collab });
        // The browser has no files to keep them in: it takes only what fits in memory.
        #[cfg(target_arch = "wasm32")]
        let _ = large;
        let worker = Worker::spawn(link.relay().to_owned(), make, keeper, move || crate::wake::wake(&wake))?;
        *desk = Desk { links, role: status.role, live: true };
        drop(desk);
        if !again {
            // Those of another room.
            self.link_keys.clear();
        }
        self.question = None;
        self.panel.links = links::LinksView::default();
        self.live = Some(Live {
            link,
            worker,
            state: State::Connecting,
            role: status.role,
            status,
            joining,
            lineage: None,
            sent: None,
            in_flight: false,
            dirty: false,
            said: None,
            said_at: None,
            from_here: !joining,
            entered: again,
            links_unsaid: false,
            #[cfg(not(target_arch = "wasm32"))]
            keeps,
            #[cfg(not(target_arch = "wasm32"))]
            room_kept: false,
            #[cfg(not(target_arch = "wasm32"))]
            kept: None,
            agreed: None,
            #[cfg(test)]
            cast: None,
        });
        if let Ok(mut shared) = self.shared.try_borrow_mut() {
            shared.live = true;
        }
        Ok(())
    }

    /// The access token typed in the panel, taken from its field; one that isn't a token stays
    /// there, to be put right.
    fn typed_token(&mut self) -> Result<Option<(AccessToken, String)>, Error> {
        let typed = Some(self.panel.token.trim()).filter(|token| !token.is_empty()).map(str::parse::<AccessToken>).transpose()?;
        Ok(typed.map(|token| (token, std::mem::take(&mut self.panel.token))))
    }

    /// The relay settings name, which `share.start` uses when it isn't given one.
    pub(crate) fn set_relay(&mut self, relay: Option<String>) {
        if self.panel.relay.is_empty() {
            self.panel.relay = relay.clone().unwrap_or_default();
        }
        if let Ok(mut shared) = self.shared.try_borrow_mut() {
            shared.relay = relay;
        }
    }

    /// What this person is called to the others, as settings or `share.set_name` say.
    pub(crate) fn set_called(&mut self, name: Option<String>) {
        // What is being typed stays.
        if self.panel.name.trim() == self.called.as_deref().unwrap_or_default() {
            self.panel.name = name.clone().unwrap_or_default();
        }
        self.called = name;
    }

    /// The chip's words: "Share" while nothing is shared, else how sharing is going.
    pub(crate) fn chip(&self) -> String {
        #[cfg(not(target_arch = "wasm32"))]
        if self.disk.opening() {
            return "Connecting…".into();
        }
        let Some(live) = &self.live else { return "Share".into() };
        let status = &live.status;
        match &live.state {
            State::Connecting => "Connecting…".into(),
            State::Reconnecting { .. } => "Reconnecting…".into(),
            State::Connected(_) if status.waiting_for_assets > 0 => match status.asset_progress {
                (received, total) if total > 0 => format!("Live · {} files to come · {}%", status.waiting_for_assets, received.saturating_mul(100) / total),
                _ => format!("Live · {} files to come", status.waiting_for_assets),
            },
            State::Connected(_) if status.unusable_assets > 0 => format!("Live · {} files can't come", status.unusable_assets),
            State::Connected(_) if !live.caught_up() => "Live · catching up".into(),
            State::Connected(_) => "Live".into(),
        }
    }

    fn status(&self) -> serde_json::Value {
        #[cfg(not(target_arch = "wasm32"))]
        if self.disk.opening() {
            return json!({"state": "connecting"});
        }
        let Some(live) = &self.live else {
            return match self.resumable() {
                Some(room) if room.goes_on => json!({"state": "off", "resume": {"relay": room.relay, "shared": room.shared}}),
                Some(room) => json!({"state": "off", "last_room": {"relay": room.relay, "shared": room.shared}}),
                None => json!({"state": "off"}),
            };
        };
        let role = live.status.role;
        let waiting = live.status.waiting_for_assets;
        let state = match &live.state {
            State::Connecting => "connecting",
            State::Reconnecting { .. } => "reconnecting",
            State::Connected(_) if waiting > 0 => "waiting",
            State::Connected(_) if !live.caught_up() => "catching_up",
            State::Connected(_) => "live",
        };
        let (received, total) = live.status.asset_progress;
        let people: Vec<serde_json::Value> = live
            .status
            .people
            .iter()
            .map(|person| json!({"peer": person.peer, "name": person.name, "role": person.role, "canvas": person.presence.canvas, "cursor": person.presence.cursor, "selected": person.presence.selection.len()}))
            .collect();
        json!({
            "state": state,
            "role": role,
            "waiting_for_assets": waiting,
            "asset_bytes_received": received,
            "asset_bytes_total": total,
            "unusable_assets": live.status.unusable_assets,
            "people": people,
            "needs_newer": live.status.needs_newer.said().map(|_| json!({"parts": live.status.needs_newer.parts, "read_only": live.status.needs_newer.read_only})),
            "encrypted": !sent_in_the_open(live.link.relay()),
        })
    }
}

/// The `share.session` handler: checks what it can now and leaves the rest for the frame.
fn ask(shared: &Rc<RefCell<Shared>>, request: &serde_json::Value) -> Result<serde_json::Value, Error> {
    let mut shared = shared.try_borrow_mut().map_err(|_| Error::new(ErrorKind::Conflict, "live sharing is busy"))?;
    let op = request.get("op").and_then(serde_json::Value::as_str);
    if op == Some("status") {
        return Ok(shared.status.clone());
    }
    if shared.asks.len() >= MAX_ASKS {
        return Err(Error::new(ErrorKind::Conflict, "live sharing has too much to do; try again"));
    }
    match op {
        Some("start") => {
            if shared.live {
                return Err(Error::new(ErrorKind::Conflict, "this project is shared live already"));
            }
            let relay = match request.get("relay").and_then(serde_json::Value::as_str) {
                Some(relay) => relay.to_owned(),
                None => shared
                    .relay
                    .clone()
                    .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "no relay to share through: give one, or set `[share] relay` in settings"))?,
            };
            let relay = relay_to_share(&relay)?;
            reachable(&relay)?;
            shared.live = true;
            shared.status = json!({"state": "connecting"});
            shared.asks.push_back(Ask::Start(relay));
            Ok(json!({"sharing": true}))
        }
        Some("resume") => {
            if shared.live {
                return Err(Error::new(ErrorKind::Conflict, "this project is shared live already"));
            }
            if let Some(why) = shared.not_resumable {
                return Err(Error::new(ErrorKind::Conflict, why));
            }
            if !shared.resumable {
                return Err(Error::new(ErrorKind::NotFound, "no room is kept for this project on this computer; `share.start` shares it in a new one"));
            }
            shared.live = true;
            shared.status = json!({"state": "connecting"});
            shared.asks.push_back(Ask::Resume);
            Ok(json!({"sharing": true}))
        }
        Some("join") => {
            let link = request.get("link").and_then(serde_json::Value::as_str).unwrap_or_default().parse::<JoinLink>()?;
            reachable(link.relay())?;
            shared.asks.push_back(Ask::Join(link));
            Ok(json!({"opening": true}))
        }
        Some("name") => {
            let name = request.get("name").and_then(serde_json::Value::as_str).map(str::to_owned);
            shared.asks.push_back(Ask::Name(name.clone()));
            Ok(json!({"name": name}))
        }
        Some("stop") => {
            if !shared.live {
                return Err(Error::new(ErrorKind::Conflict, "this project isn't shared live"));
            }
            shared.asks.push_back(Ask::Stop);
            Ok(json!({"sharing": false}))
        }
        _ => Err(Error::new(ErrorKind::InvalidInput, "a live sharing request isn't readable")),
    }
}

/// The token to share through `relay` with: the one `typed` (as read and as text), which is kept
/// for the next time, else the one kept. The keychain may ask the person first, so this runs
/// away from the window.
fn access(keys: &dyn SecretStore, relay: &str, typed: Option<(AccessToken, String)>) -> Option<AccessToken> {
    let account = Account::server("relay", relay).ok()?;
    match typed {
        Some((token, text)) => {
            let kept = Secret::new(&text).and_then(|secret| keys.set(&account, &secret));
            if let Err(error) = kept {
                log::warn!("the relay's access token isn't kept: {error}");
            }
            Some(token)
        }
        None => keys.get(&account).ok()??.expose().parse().ok(),
    }
}

/// Whether this build can reach `relay`, told when asked rather than after: a page served over
/// https may open only `wss://`, or `ws://` to this machine. The desktop reaches both.
fn reachable(relay: &str) -> Result<(), Error> {
    #[cfg(not(target_arch = "wasm32"))]
    let secure_page = false;
    #[cfg(target_arch = "wasm32")]
    let secure_page = web_sys::window().and_then(|w| w.location().protocol().ok()).is_some_and(|p| p == "https:");
    can_reach(relay, secure_page)
}

fn can_reach(relay: &str, secure_page: bool) -> Result<(), Error> {
    if secure_page && !relay.starts_with("wss://") && !on_this_machine(relay) {
        return Err(Error::new(ErrorKind::Unsupported, "this page is served over https, so it can only reach a relay over wss://"));
    }
    Ok(())
}

/// Seconds since 1970, by this machine's clock: when share links run out.
#[cfg(not(target_arch = "wasm32"))]
fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Seconds since 1970, by the browser's clock; one before 1970 reads as 0, as on the desktop.
#[cfg(target_arch = "wasm32")]
fn now() -> u64 {
    // A float cast saturates: no clock reading panics.
    (js_sys::Date::now() / 1000.0) as u64
}

/// The browser has one window: it joins in place ([`NodeCraftApp::join_here`]).
#[cfg(target_arch = "wasm32")]
pub(crate) fn open_window(_link: &str) -> Result<(), Error> {
    Err(Error::new(ErrorKind::Unsupported, "the browser joins in the tab it was asked in"))
}

/// Starts NodeCraft again with `--join`, and writes `link` to its standard input.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_window(link: &str) -> Result<(), Error> {
    use std::io::Write;
    let exe = std::env::current_exe().map_err(|_| Error::new(ErrorKind::Unsupported, "NodeCraft can't tell where it is installed"))?;
    let mut child = std::process::Command::new(exe)
        .arg("--join")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .map_err(|_| Error::new(ErrorKind::Unsupported, "a new NodeCraft window can't be opened"))?;
    let written = child.stdin.take().map(|mut stdin| stdin.write_all(format!("{link}\n").as_bytes()));
    // Reaps the window when it closes; nothing waits for it.
    std::thread::Builder::new()
        .name("nodecraft-joined-window".into())
        .spawn(move || {
            let _ = child.wait();
        })
        .map_err(|_| Error::new(ErrorKind::Unsupported, "a new NodeCraft window can't be watched"))?;
    match written {
        Some(Ok(())) => Ok(()),
        _ => Err(Error::new(ErrorKind::Unsupported, "the new window didn't take the join link")),
    }
}

impl NodeCraftApp {
    /// Live sharing, its services registered on `services`; `None`, logged, if they can't be.
    pub(super) fn register_sharing(
        services: &mut nodecraft_engine::commands::Services,
        open_window: OpenWindow,
        keys: Arc<dyn SecretStore>,
    ) -> Option<Sharing> {
        let (sharing, handlers) = Sharing::new(open_window, keys);
        for (id, handler) in handlers {
            if let Err(error) = services.register(id, handler) {
                log::warn!("live sharing unavailable: {}", error.message);
                return None;
            }
        }
        Some(sharing)
    }

    /// Joins the project `link` shares (at startup, from `--join`), in place of the starter
    /// project this window opened with.
    pub fn join_live(&mut self, ctx: &egui::Context, link: &str) -> Result<(), Error> {
        let link: JoinLink = link.parse()?;
        let sharing = self.sharing.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "this window can't share live"))?;
        if sharing.live.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "this window is shared live already"));
        }
        let collab = link.join().called(sharing.called.clone());
        let large = self.session.assets().context().supports_large_assets();
        sharing.begin(ctx, link, move || Ok(collab), Entering { joining: true, ..Entering::default() }, large)?;
        // Nothing made here before the shared project comes would survive taking it in.
        self.session.set_access(Access::new(Role::View, None)?);
        Ok(())
    }

    /// Joins the project `link` shares in this tab, which must have nothing of its own to lose:
    /// the browser has no other window to open it in.
    #[cfg(target_arch = "wasm32")]
    fn join_here(&mut self, ctx: &egui::Context, link: JoinLink) -> Result<(), Error> {
        if !self.session.untouched() || self.web_unsaved() {
            return Err(Error::new(ErrorKind::Conflict, "this tab has changes of its own; save them, or join in a new tab"));
        }
        // As before a new project or another one: what is typed or filled in here and not yet in the
        // project would be lost.
        if !self.ready_to_leave(ctx, "joining a shared project") {
            if let Some(sharing) = &mut self.sharing {
                sharing.panel.join = link.reveal();
            }
            return Ok(());
        }
        self.join_live(ctx, &link.reveal())
    }

    fn start_sharing(&mut self, ctx: &egui::Context, relay: &str) -> Result<(), Error> {
        let link = JoinLink::new_room(relay)?;
        let sharing = self.sharing.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "this window can't share live"))?;
        if sharing.live.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "this project is shared live already"));
        }
        let typed = sharing.typed_token()?;
        let (keys, at, called) = (Arc::clone(&sharing.keys), relay.to_owned(), sharing.called.clone());
        let (project, revision) = (self.session.document().clone(), self.session.revision());
        let room = link.clone();
        let large = self.session.assets().context().supports_large_assets();
        let make = move || {
            let collab = room.share_project(&project, revision)?.called(called);
            Ok(match access(&*keys, &at, typed) {
                Some(token) => collab.with_access(token),
                None => collab,
            })
        };
        let entering = Entering { keeper: sharing.keeper(self.session.document().id(), &link), ..Entering::default() };
        sharing.begin(ctx, link, make, entering, large)?;
        sharing.panel.open = true;
        if let Some(live) = &mut sharing.live {
            live.lineage = Some(self.session.document_lineage());
        }
        // The relay someone shared through is the one they'll want next time.
        sharing.set_relay(Some(relay.to_owned()));
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(store) = &mut self.store {
            store.update(|settings| settings.share.relay = Some(relay.to_owned()));
        }
        Ok(())
    }

    /// Says why the project isn't shared after all, if it isn't.
    fn said_if_not_shared(&mut self, result: Result<(), Error>) {
        let Err(error) = result else { return };
        if let Some(sharing) = &self.sharing
            && sharing.live.is_none()
            && let Ok(mut shared) = sharing.shared.try_borrow_mut()
        {
            shared.live = false;
        }
        self.notice = self.notices.error(format!("Couldn't share live: {}", error.message));
    }

    /// Whether this project is shared live, and if so whether from this window.
    pub(super) fn shared_from_here(&self) -> Option<bool> {
        self.sharing.as_ref()?.live.as_ref().map(|live| live.from_here)
    }

    /// Ends live sharing because another project took the shared one's place; whether it was going on.
    pub(super) fn leave_sharing(&mut self) -> bool {
        let shared = self.shared_from_here().is_some();
        if shared {
            self.stop_sharing(None);
        }
        shared
    }

    /// Leaves the shared session; the project stays here as it is, the person's own again.
    fn stop_sharing(&mut self, said: Option<(NoticeKind, String)>) {
        // How many files hadn't come, when what ended was joined.
        let mut left: Option<usize> = None;
        let mut unsaid = false;
        if let Some(sharing) = &mut self.sharing {
            #[cfg(not(target_arch = "wasm32"))]
            sharing.disk.reset();
            sharing.question = None;
            if let Some(mut live) = sharing.live.take() {
                // What was changed about the links a moment ago still goes out, and is kept.
                if let Ok(mut desk) = sharing.desk.try_borrow_mut() {
                    // A worker that has gone is why the sharing ends.
                    let _ = live.say_links(&mut desk.links);
                    unsaid = live.links_unsaid;
                }
                let (role, from_here, joining, missing) = (live.role, live.from_here, live.joining, live.missing());
                let replaced = live.lineage.as_ref().is_some_and(|lineage| !self.session.is_current_document(lineage));
                let links = sharing.desk.try_borrow().map(|desk| desk.links.kept()).ok();
                // One the relay never took leaves the room before it to go back to.
                sharing.last = links.and_then(|links| Last::of(live, links, &self.session)).or(sharing.last.take());
                // One who hasn't taken the shared project up still has only their own here, and so has
                // one who opened another in its place.
                let own = from_here || joining || replaced;
                self.session.set_access(if own { Access::owner() } else { Access::left(role.unwrap_or(Role::View)) });
                left = (!own).then_some(missing);
            }
            if let Ok(mut desk) = sharing.desk.try_borrow_mut() {
                *desk = Desk::default();
            }
            sharing.panel.show_link = false;
            sharing.panel.links = links::LinksView::default();
            if let Ok(mut shared) = sharing.shared.try_borrow_mut() {
                shared.live = false;
                shared.status = json!({"state": "off"});
            }
        }
        if let Some((kind, said)) = said {
            self.notice = self.notices.notify(kind, said);
        }
        if unsaid {
            let resumes = self.sharing.as_ref().is_some_and(|sharing| sharing.last.is_some());
            let then = if resumes { "It will once you resume sharing." } else { "Links you revoked just now may still work there." };
            self.notice = self.notices.warning(format!("The relay wasn't reached, so it doesn't know what you last changed about links. {then}"));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(missing) = left {
            self.sharing_left(missing);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = left;
    }

    /// The files of the shared project that haven't come, while it is shared.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn sharing_missing(&self) -> Option<usize> {
        self.sharing.as_ref()?.live.as_ref().map(Live::missing)
    }

    /// One frame of live sharing: the requests that came, then the connection.
    pub(super) fn tick_sharing(&mut self, ctx: &egui::Context) {
        let Some(sharing) = &mut self.sharing else { return };
        let asks: Vec<Ask> = sharing.shared.try_borrow_mut().map(|mut shared| shared.asks.drain(..).collect()).unwrap_or_default();
        for ask in asks {
            match ask {
                Ask::Start(relay) => {
                    let started = self.start_sharing(ctx, &relay);
                    self.said_if_not_shared(started);
                }
                Ask::Resume => {
                    let resumed = self.resume_sharing(ctx);
                    self.said_if_not_shared(resumed);
                }
                Ask::Join(link) => {
                    // The new window reads the name just typed here from the settings file.
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Some(Err(error)) = self.store.as_mut().map(|store| store.flush()) {
                        log::warn!("settings weren't saved before joining: {error}");
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    let result = self.sharing.as_mut().map_or(Ok(()), |sharing| (sharing.open_window)(&link.reveal()));
                    #[cfg(target_arch = "wasm32")]
                    let result = self.join_here(ctx, link);
                    if let Err(error) = result {
                        self.notice = self.notices.error(format!("Couldn't join: {}", error.message));
                    }
                }
                Ask::Name(name) => {
                    if let Some(sharing) = &mut self.sharing {
                        sharing.set_called(name.clone());
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Some(store) = &mut self.store {
                        store.update(|settings| settings.share.name = name);
                    }
                    #[cfg(target_arch = "wasm32")]
                    drop(name);
                }
                Ask::Stop => {
                    let did = if self.shared_from_here() == Some(false) { "You left the shared project." } else { "Stopped sharing live." };
                    let said = if self.session.file_status().available {
                        (NoticeKind::Success, format!("{did} The project stays open here."))
                    } else {
                        (NoticeKind::Warning, format!("{did} The project stays open here, but only in this window: save a copy to keep it."))
                    };
                    self.stop_sharing(Some(said));
                }
            }
        }
        self.tick_resume(ctx);
        if let Err(why) = self.drive_sharing() {
            self.stop_sharing(Some((NoticeKind::Error, format!("Live sharing ended: {why}"))));
        }
        self.say_presence(ctx);
        if let Some(sharing) = &self.sharing {
            let status = sharing.status();
            if let Ok(mut shared) = sharing.shared.try_borrow_mut() {
                shared.status = status;
                let room = sharing.resumable().filter(|_| sharing.live.is_none());
                shared.resumable = room.as_ref().is_some_and(|room| room.goes_on);
                shared.not_resumable = room.filter(|room| !room.goes_on).and(resume::NOT_RESUMABLE);
            }
            // Someone else in the room may undo what `canvas_cmds::SharedLive` keeps from being cleaned up.
            self.session.swap_resource(sharing.live.is_some().then_some(nodecraft_engine::canvas_cmds::SharedLive));
            if sharing.live.is_some() {
                // Local edits go out, and the reconnect countdown moves, without input.
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
    }

    /// Takes in what the worker reported, applies what it planned, and hands it the session as
    /// it now is. An error ends the sharing.
    fn drive_sharing(&mut self) -> Result<(), String> {
        let Some(sharing) = &mut self.sharing else { return Ok(()) };
        let Some(live) = &mut sharing.live else { return Ok(()) };
        // While a background save writes, taking in a peer's edit would wait for the disk on
        // this thread (#367). The worker keeps the connection; its reports wait until the save
        // has settled.
        if self.session.file_status().saving {
            #[cfg(not(target_arch = "wasm32"))]
            live.keep_saved(&self.session)?;
            return Ok(());
        }
        let mut desk = sharing.desk.try_borrow_mut().map_err(|_| "live sharing is busy".to_string())?;
        let mut plans = Vec::new();
        for report in live.worker.reports()? {
            for event in report.events {
                match event {
                    // The relay forgets links while the room is empty; each connection tells it again.
                    Event::Connected(_) => live.worker.queue(desk.links.again())?,
                    // Only now has it heard any of that.
                    Event::Answered(n) => {
                        live.state = State::Connected(n);
                        live.links_unsaid = false;
                    }
                    Event::Dropped { why, retry } => live.state = State::Reconnecting { why, at: Instant::now() + retry },
                    Event::Frame(_) => {}
                    #[cfg(not(target_arch = "wasm32"))]
                    Event::Arriving => {}
                }
            }
            if let Some(why) = report.ended {
                live.agreed = report.agreed;
                return Err(why);
            }
            live.status = report.status;
            #[cfg(test)]
            if let Some(cast) = &live.cast {
                live.status.people.clone_from(cast);
            }
            // Who shares the project changed what this person's link lets them do.
            if let (Some(before), Some(now)) = (live.role, live.status.role)
                && before != now
                && !live.joining
            {
                self.notice = self.notices.notify(NoticeKind::Info, new_role(now));
            }
            live.role = live.status.role.or(live.role);
            live.entered |= report.entered;
            live.dirty |= report.dirty;
            if let Some(notice) = report.notices.into_iter().last() {
                self.notice = self.notices.warning(notice);
            }
            plans.extend(report.plans);
        }
        desk.role = live.status.role;
        if matches!(live.state, State::Connected(_)) {
            let lapsed = desk.links.expire(now());
            let said = match lapsed.as_slice() {
                [] => None,
                [one] => Some(format!("The link for “{}” has run out.", presence::plain(&one.name))),
                several => Some(format!("{} links have run out.", several.len())),
            };
            if let Some(said) = said {
                self.notice = self.notices.notify(NoticeKind::Info, format!("{said} Nobody can come in with it now, and who was here with it is put out."));
            }
        }
        live.say_links(&mut desk.links)?;
        drop(desk);
        // Opening another project here, or another copy of this one, must not send it into the
        // room.
        let replaced_here = live.lineage.as_ref().is_some_and(|lineage| !self.session.is_current_document(lineage));
        if !live.joining && (replaced_here || live.status.project_id.is_some_and(|id| id != self.session.document().id())) {
            return Err("another project was opened in this window".into());
        }
        // Before what came from the others is taken in: with that, the document is no longer the
        // one just saved.
        #[cfg(not(target_arch = "wasm32"))]
        live.keep_saved(&self.session)?;
        let mut replaced = false;
        if live.joining
            && let Some(id) = live.status.project_id
        {
            self.session.adopt_joined(joining(id).map_err(|e| e.message)?).map_err(|e| e.message)?;
            live.joining = false;
            #[cfg(not(target_arch = "wasm32"))]
            self.keep_copy.joined();
            live.lineage = Some(self.session.document_lineage());
            live.sent = None;
            replaced = true;
        }
        for plan in plans {
            // One made before the last turn leaves that turn's still to come.
            live.in_flight &= live.sent != Some(plan.base());
            let replaces = plan.replaces();
            match plan.take(&mut self.session).map_err(|e| e.message)? {
                Taken::Nothing => {}
                // Edited meanwhile: the next turn plans again from the newer document.
                Taken::Stale => {
                    live.worker.taken(self.session.revision(), None, false)?;
                    live.dirty = true;
                }
                Taken::Applied(applied) => {
                    applied.map_err(|e| e.message)?;
                    // Said now, with the document as taken: an edit before the next turn is
                    // the session's own, to publish.
                    let revision = self.session.revision();
                    live.worker.taken(revision, Some(self.session.document().clone()), true)?;
                    live.sent = Some(revision);
                    // A joiner took the shared project in whole: this window's document still.
                    if replaces {
                        live.lineage = Some(self.session.document_lineage());
                        replaced = true;
                    }
                }
            }
        }
        let revision = self.session.revision();
        let turn = matches!(live.state, State::Connected(_)) && (live.dirty || live.sent != Some(revision));
        if turn && !live.joining && !live.in_flight {
            live.turn(&self.session)?;
        }
        // A joiner shows the shared project's first canvas once it has one. One that was open here and
        // that someone removed is `keep_canvas`'s to leave, which says so.
        let never_here = self.sheet.present != Some(self.canvas) && !self.session.document().canvases().contains_key(&self.canvas);
        if replaced || never_here {
            if let Some(canvas) = sheet_view::home_canvas(self.session.document()) {
                self.canvas = canvas;
            }
            self.selection.clear();
            self.editors.clear();
            self.details.replaced();
            self.centred = false;
            self.forget_places();
        }
        Ok(())
    }

    /// The share panel, under its chip.
    pub(super) fn share_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        self.sharing_question(ctx, t);
        self.take_name(ctx);
        if !self.sharing.as_ref().is_some_and(|sharing| sharing.panel.open) {
            return;
        }
        // Looked through once per revision, not every frame.
        let key = (self.session.document().id(), self.session.revision());
        let about = match self.sharing.as_ref().and_then(|sharing| sharing.panel.about.as_ref()).filter(|(at, _)| *at == key) {
            Some((_, about)) => about.clone(),
            None => {
                let document = self.session.document();
                let about = About { handles: nodecraft_engine::soul_ids::handles(document), parts: visible::Parts::of(document, self.listed_canvases()) };
                if let Some(sharing) = &mut self.sharing {
                    sharing.panel.about = Some((key, about.clone()));
                }
                about
            }
        };
        let Some(sharing) = &mut self.sharing else { return };
        let links = sharing.links_now();
        if sharing.changed_link_is_gone(&links) {
            self.notice = self.notices.warning("The link you were changing was revoked or has run out.");
        }
        let mut open = true;
        let mut asked: Option<Act> = None;
        let width = t.side_panel_width.min(crate::floating::body_width(ctx, t));
        let mut stop = false;
        let from_here = sharing.live.as_ref().map(|live| live.from_here);
        let words = if from_here == Some(false) { "Leave" } else { "Stop sharing" };
        let footer = from_here.map(|_| |ui: &mut egui::Ui| stop = floating::flush(ui, t, controls::button(words).look(Look::Danger)).clicked());
        crate::floating::panel(ctx, "Share live", egui::Id::new("nodecraft.share"), crate::floating::Home::RightTop, t)
            .open(&mut open)
            .default_width(width)
            .show_with(
                ctx,
                |ui| {
                    let room = sharing.resumable();
                    match &sharing.live {
                        #[cfg(not(target_arch = "wasm32"))]
                        None if sharing.disk.opening() => state(ui, t, Icon::Clock, t.text_muted, "Connecting to the relay…"),
                        None => idle(ui, t, room.as_ref(), &about, &mut sharing.panel, &mut asked),
                        Some(live) => shared(ui, t, live, &about, &links, &sharing.link_keys, &mut sharing.panel, &mut asked),
                    }
                    account_bound(ui, t, about.handles);
                },
                footer,
            );
        sharing.panel.open &= open;
        // With links that still let people in, how to stop is asked first.
        if stop && !self.asks_before_stop() {
            asked = Some(Act::Run("share.stop", json!({})));
        }
        if let Some(act) = asked {
            self.share_act(ctx, act);
        }
    }

    /// Keeps the name typed in the panel, once it is left.
    fn take_name(&mut self, ctx: &egui::Context) {
        let Some(sharing) = &mut self.sharing else { return };
        let typed = sharing.panel.name.trim();
        if typed == sharing.called.as_deref().unwrap_or_default() || links::too_much(typed).is_some() || ctx.memory(|memory| memory.has_focus(name_id())) {
            return;
        }
        let name = (!typed.is_empty()).then(|| typed.to_owned());
        let kept = self.session.dispatch("share.set_name", &json!({"name": name}));
        match kept {
            // What comes of it is heard in the next frame; it isn't asked again meanwhile.
            Ok(_) => sharing.called = name,
            Err(error) => {
                sharing.panel.name = sharing.called.clone().unwrap_or_default();
                self.notice = self.notices.error(crate::palette::sentence(&error.message));
            }
        }
    }

    fn share_act(&mut self, ctx: &egui::Context, act: Act) {
        match act {
            Act::Run(id, params) => {
                if let Err(error) = self.session.dispatch(id, &params) {
                    self.notice = self.notices.error(error.message);
                }
            }
            Act::PutLink => self.put_link(ctx),
            Act::CopyLink(id) => self.copy_link(ctx, &id),
            Act::Ask(question) => {
                if let Some(sharing) = &mut self.sharing {
                    sharing.question = Some(question);
                }
                ctx.request_repaint();
            }
            Act::GoTo(presence) => self.go_to(&presence),
            Act::KeepPrivate(id, private) => self.keep_private(id, private),
        }
    }
}

/// Said to someone whose link now lets them do something else.
fn new_role(role: Role) -> &'static str {
    match role {
        Role::Owner => "You now have full control of this project.",
        Role::Edit => "Your link was changed: you can now edit this project.",
        Role::Comment => "Your link was changed: you can now look around and comment, not edit.",
        Role::View => "Your link was changed: you can now only look at this project.",
    }
}

impl Live {
    /// Sends what was changed about the links, and keeps them for the next time.
    fn say_links(&mut self, links: &mut Links) -> Result<(), String> {
        let frames = links.take();
        #[cfg(not(target_arch = "wasm32"))]
        if self.keeps && self.entered && !(self.room_kept && frames.is_empty()) {
            self.worker.keep_room(links.kept())?;
            self.room_kept = true;
        }
        // Without a connection they go nowhere; the next one is told all of it.
        let (some, connected) = (!frames.is_empty(), matches!(self.state, State::Connected(_)));
        let said = self.worker.queue(frames);
        self.links_unsaid |= some && (!connected || said.is_err());
        said
    }

    /// Hands the worker the session as it is.
    fn turn(&mut self, session: &Session) -> Result<(), String> {
        let revision = session.revision();
        // The copy is the one cost left here; it is made only when the document changed.
        let document = (self.sent != Some(revision)).then(|| session.document().clone());
        // A clone shares the session's storage: the worker reads assets the others ask for
        // from it, and seals those that came into it, away from this thread (#842).
        let assets = session.assets().clone();
        self.worker.turn(Turn { revision, document, assets })?;
        self.sent = Some(revision);
        self.in_flight = true;
        self.dirty = false;
        Ok(())
    }

    /// Keeps the file the project was last saved as with its room, once what the worker last had
    /// is exactly what that file holds. Kept with any other document, what differs would go out
    /// as changes made here when the file goes back into the room, over what others did since.
    ///
    /// The document being saved, or just saved, therefore goes to the worker before anything
    /// newer does, even with an earlier turn unanswered, and while the relay is away too: the
    /// next hello sends it.
    #[cfg(not(target_arch = "wasm32"))]
    fn keep_saved(&mut self, session: &Session) -> Result<(), String> {
        if !self.keeps || !self.entered || self.joining || !self.lineage.as_ref().is_some_and(|lineage| session.is_current_document(lineage)) {
            return Ok(());
        }
        let status = session.file_status();
        let revision = session.revision();
        let file = session.saved_file().filter(|_| !status.saving);
        if self.sent != Some(revision) && (status.saving || !status.dirty && file.is_some()) {
            self.turn(session)?;
        }
        let saved = if status.dirty { session.saved_revision() } else { Some(revision) };
        if let (Some(file), Some(sent)) = (file, self.sent)
            && saved == Some(sent)
            && self.kept != Some((sent, file))
        {
            self.worker.keep(file)?;
            self.kept = Some((sent, file));
        }
        Ok(())
    }

    /// The files of the project that haven't come, or can't.
    fn missing(&self) -> usize {
        self.status.waiting_for_assets.saturating_add(self.status.unusable_assets)
    }

    /// Whether this session holds what the room holds, as far as it has heard.
    fn caught_up(&self) -> bool {
        self.status.caught_up && !self.dirty
    }
}

const RELAY_HINT: &str = "wss://relay.example";
#[cfg(not(target_arch = "wasm32"))]
const JOIN_LABEL: &str = "Join a shared project in a new window";
#[cfg(target_arch = "wasm32")]
const JOIN_LABEL: &str = "Join a shared project in this tab";

/// Says that the project's Soul IDs go with it only as handles (#180): whoever it is shared
/// with sees them, but only the Higgsfield account that trained them can run them.
fn account_bound(ui: &mut egui::Ui, t: &Tokens, handles: nodecraft_engine::soul_ids::Handles) {
    if !handles.any() {
        return;
    }
    floating::rule(ui, t);
    quiet(
        ui,
        t,
        "This project uses Higgsfield Soul IDs. They work only on the account that trained them: others see the cards and settings, but runs on another account are refused before anything is paid.",
    );
}

/// A sentence that explains.
fn quiet(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    ui.add(egui::Label::new(Type::Hint.text(text, t.text_muted)).wrap());
}

/// How the sharing is going, after its sign.
fn state(ui: &mut egui::Ui, t: &Tokens, icon: Icon, color: egui::Color32, text: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().interact_size.y = 0.0;
        controls::mark(ui, t, icon, color, Type::Name.line_height());
        ui.add(egui::Label::new(Type::Name.text(text, t.text)).wrap());
    });
}

/// Said wherever a relay is named that others on the way could listen to.
const IN_THE_OPEN: &str = "This relay isn't encrypted and isn't on your local network: people on the way could read the project and the access token. Use a wss:// address if it has one.";

/// Warns that `relay` carries the project in the open, when it does.
fn open_warning(ui: &mut egui::Ui, t: &Tokens, relay: &str) {
    if relay_to_share(relay).is_ok_and(|relay| sent_in_the_open(&relay)) {
        remark(ui, t, Tone::Warning, IN_THE_OPEN);
    }
}

fn name_id() -> egui::Id {
    egui::Id::new("nodecraft.share.name")
}

/// What this person is called to the others.
fn name_field(ui: &mut egui::Ui, t: &Tokens, name: &mut String) {
    controls::Field {
        label: "Your name",
        empty: Some("Owner"),
        hint: Some("The others see it on your pointer. If you join with someone's link, they see the name that link has."),
        error: links::too_much(name),
        limit: Some(links::NAME_CHARS),
        id: Some(name_id()),
        ..Default::default()
    }
    .text(ui, t, name);
}

/// Nothing shared: go back to the `room` it was last shared in, share through a relay, or join
/// with a link.
fn idle(ui: &mut egui::Ui, t: &Tokens, room: Option<&resume::Room>, about: &About, panel: &mut Panel, asked: &mut Option<Act>) {
    // Before anything is shared, by whichever way: this is what the others will have.
    let parts = |ui: &mut egui::Ui, all: &mut bool, asked: &mut Option<Act>| visible::section(ui, t, &about.parts, false, all, asked);
    if let Some(room) = room {
        let ago = resume::ago(room.shared, now());
        let kept = room.goes_on;
        floating::facts(ui, t, |ui| {
            let said = if kept { "." } else { ", but not from the project as it is open here." };
            ui.add(egui::Label::new(Type::Name.text(format!("Last shared {ago} through {}{said}", room.relay), t.text)).wrap());
            quiet(
                ui,
                t,
                if kept {
                    "Links to it work again once you resume. What you changed here since goes to everyone in the room, and their changes come in."
                } else {
                    "This is a recovered project, or another copy than the one last saved. Going back into the room from it could undo what others did there. To go back, open the file you last saved."
                },
            );
        });
        if kept {
            open_warning(ui, t, &room.relay);
            parts(ui, &mut panel.all_parts, asked);
            if controls::button("Resume sharing").look(Look::Primary).show(ui, t).clicked() {
                *asked = Some(Act::Run("share.resume", json!({})));
            }
        }
    }
    if room.is_some() {
        controls::section_head(ui, t, "Or share it in a new room", "");
    }
    quiet(
        ui,
        t,
        if room.is_some() {
            "It gets links of its own. Links to the last room don't lead there."
        } else {
            "Share this project with others through a relay. Once it is shared, you make a link for each person: to look, comment or edit."
        },
    );
    controls::Field { label: "Relay", empty: Some(RELAY_HINT), ..Default::default() }.text(ui, t, &mut panel.relay);
    open_warning(ui, t, &panel.relay);
    controls::Field { label: "Access token", empty: Some("Only if the relay asks for one"), secret: true, ..Default::default() }
        .text(ui, t, &mut panel.token)
        .on_hover_text("Whoever runs the relay gives it to you. NodeCraft keeps it in your keychain. People who join don't need it.");
    name_field(ui, t, &mut panel.name);
    // Going back is what most want, when that is offered.
    let resumes = room.is_some_and(|room| room.goes_on);
    if !resumes {
        parts(ui, &mut panel.all_parts, asked);
    }
    let why_not = panel.relay.trim().is_empty().then_some("Type the relay's address first");
    let share = controls::button(if room.is_some() { "New room" } else { "Share" }).look(if resumes { Look::Secondary } else { Look::Primary });
    if share.enabled(why_not).show(ui, t).clicked() {
        *asked = Some(Act::Run("share.start", json!({"relay": panel.relay.trim()})));
    }
    controls::section_head(ui, t, JOIN_LABEL, "");
    // Masked: whoever sees a join link can use it.
    controls::Field { label: "Link", empty: Some("Paste the link you were given"), secret: true, ..Default::default() }.text(ui, t, &mut panel.join);
    let why_not = panel.join.trim().is_empty().then_some("Paste a link first");
    if controls::button("Join").enabled(why_not).show(ui, t).clicked() {
        *asked = Some(Act::Run("share.join", json!({"link": panel.join.trim()})));
        panel.join.clear();
    }
}

/// Shared or joined: how it's going, who is here, the links that let others in and what they see. Stop
/// is in the footer.
#[allow(clippy::too_many_arguments)]
fn shared(
    ui: &mut egui::Ui,
    t: &Tokens,
    live: &Live,
    about: &About,
    links: &[(String, nodecraft_sync::Grant)],
    keys: &links::Keys,
    panel: &mut Panel,
    asked: &mut Option<Act>,
) {
    match &live.state {
        State::Connecting => state(ui, t, Icon::Clock, t.text_muted, "Connecting to the relay…"),
        State::Connected(_) if live.joining => state(ui, t, Icon::Clock, t.text_muted, "Connected; waiting for the project…"),
        State::Connected(_) => state(ui, t, Icon::Success, t.done, "Connected."),
        State::Reconnecting { why, at } => {
            let left = at.saturating_duration_since(Instant::now());
            let when = if left.is_zero() { "now".to_owned() } else { format!("in {} s", left.as_secs()) };
            state(ui, t, Icon::Warning, t.stale, &format!("Disconnected: {why}. Trying again {when}; your changes here are kept."));
        }
    };
    let role = live.status.role;
    let says = match role {
        // Said below, with why.
        Some(Role::Owner | Role::Edit | Role::Comment) if live.status.needs_newer.read_only => "You can look at this project, not change it.",
        Some(Role::Owner) => "You share this project: you edit it and manage its links.",
        Some(Role::Edit) => "You can edit this project.",
        Some(Role::Comment) => "You can read this project and discuss it.",
        Some(Role::View) => "You can look at this project; changes aren't yours to make.",
        None => "Waiting for the relay to say what you may do.",
    };
    quiet(ui, t, says);
    open_warning(ui, t, live.link.relay());
    if let Some(newer) = live.status.needs_newer.said() {
        remark(ui, t, Tone::Warning, newer);
    }
    // Until the relay has taken the project in there is nobody to see and nothing to invite to.
    if !live.entered || live.joining {
        return;
    }
    // Where the others were is out of date while the relay is away.
    if matches!(live.state, State::Connected(_)) {
        presence::section(ui, t, live, links, &mut panel.all_people, asked);
    }
    if role == Some(Role::Owner) {
        links::section(ui, t, live, links, keys, &mut panel.links, asked);
    }
    if role.is_some_and(Role::edits) {
        visible::section(ui, t, &about.parts, true, &mut panel.all_parts, asked);
    }
    if matches!(live.link.key(), Key::Room(_)) {
        controls::section_head(ui, t, "Your other devices", "");
        quiet(
            ui,
            t,
            "The join link opens this project with full control, links included. It can't be changed or taken back, so keep it to yourself and give other people a link of their own.",
        );
        if panel.show_link {
            floating::facts(ui, t, |ui| ui.add(egui::Label::new(egui::RichText::new(live.link.reveal()).monospace()).wrap()));
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(t.space_s);
            if controls::button("Copy join link").icon(Icon::Copy).show(ui, t).clicked() {
                ui.ctx().copy_text(live.link.reveal());
            }
            let toggle = if panel.show_link { "Hide" } else { "Show" };
            let button = controls::button(toggle).look(Look::Quiet).size(Size::Card);
            if button.show(ui, t).clicked() {
                panel.show_link = !panel.show_link;
            }
        });
    }
}

#[cfg(test)]
pub(super) mod tests;
