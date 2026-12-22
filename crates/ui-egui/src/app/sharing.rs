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
//! Everyone in the room sees where the others are ([`presence`], #120).
//!
//! The Share chip beside API keys opens the panel: how the session is doing, the join link
//! (hidden until asked for), and Stop. The room id never reaches a log, a notice or a command's
//! result.
use super::*;
use nodecraft_engine::access::Access;
use nodecraft_engine::collab::{Collab, JoinLink, Key, LINKS_SERVICE, Links, Taken, joining, on_this_machine, relay_to_share, sent_in_the_open};
use nodecraft_engine::live_cmds::LIVE_SERVICE;
use nodecraft_engine::secrets::{Account, Secret, SecretStore};
use nodecraft_engine::session::DocumentLineage;
use nodecraft_sync::{AccessToken, Role};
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
mod presence;
#[cfg(not(target_arch = "wasm32"))]
mod spool;
#[cfg(not(target_arch = "wasm32"))]
mod tls;
#[cfg(target_arch = "wasm32")]
use browser as connection;
mod worker;

use worker::{Status, Turn, Worker};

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
    Join(JoinLink),
    Stop,
}

/// What the services see between frames.
#[derive(Default)]
struct Shared {
    asks: VecDeque<Ask>,
    /// The relay settings name, if any.
    relay: Option<String>,
    /// Shared or joined, or asked to be.
    live: bool,
    status: serde_json::Value,
}

/// How the connection is going.
#[derive(Debug, Clone, PartialEq)]
enum State {
    Connecting,
    Connected(u64),
    Reconnecting { why: String, at: Instant },
}

struct Live {
    link: JoinLink,
    worker: Worker,
    state: State,
    /// As of the worker's last report.
    status: Status,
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
    /// The Soul IDs the project holds, for the document and revision they were counted at.
    bound: Option<((nodecraft_types::ProjectId, u64), nodecraft_engine::soul_ids::Handles)>,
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
        let sharing = Self { shared, desk, live: None, open_window, keys, panel: Panel::default() };
        (sharing, [(LIVE_SERVICE, session), (LINKS_SERVICE, links)])
    }

    /// Connects to `link`'s relay and takes part in its room through the [`Collab`] `make` makes.
    /// A session that can import `large` assets takes those too large for one frame.
    fn begin(
        &mut self,
        ctx: &egui::Context,
        link: JoinLink,
        make: impl FnOnce() -> Result<Collab, Error> + MaybeSend + 'static,
        joining: bool,
        large: bool,
    ) -> Result<(), Error> {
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
        let worker = Worker::spawn(link.relay().to_owned(), make, move || wake.request_repaint())?;
        *desk = Desk { links: Links::default(), role: status.role, live: true };
        drop(desk);
        self.live = Some(Live {
            link,
            worker,
            state: State::Connecting,
            status,
            joining,
            lineage: None,
            sent: None,
            in_flight: false,
            dirty: false,
            said: None,
            said_at: None,
        });
        if let Ok(mut shared) = self.shared.try_borrow_mut() {
            shared.live = true;
        }
        Ok(())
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

    /// The chip's words: "Share" while nothing is shared, else how sharing is going.
    pub(crate) fn chip(&self) -> String {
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
        let Some(live) = &self.live else { return json!({"state": "off"}) };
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
        Some("join") => {
            let link = request.get("link").and_then(serde_json::Value::as_str).unwrap_or_default().parse::<JoinLink>()?;
            reachable(link.relay())?;
            shared.asks.push_back(Ask::Join(link));
            Ok(json!({"opening": true}))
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
        let collab = link.join();
        let large = self.session.assets().context().supports_large_assets();
        sharing.begin(ctx, link, move || Ok(collab), true, large)?;
        // Nothing made here before the shared project comes would survive taking it in.
        self.session.set_access(Access::new(Role::View, None)?);
        Ok(())
    }

    /// Joins the project `link` shares in this tab, which must have nothing of its own to lose:
    /// the browser has no other window to open it in.
    #[cfg(target_arch = "wasm32")]
    fn join_here(&mut self, ctx: &egui::Context, link: JoinLink) -> Result<(), Error> {
        if self.session.can_undo() || self.session.can_redo() || self.web_unsaved() {
            return Err(Error::new(ErrorKind::Conflict, "this tab has changes of its own; save them, or join in a new tab"));
        }
        self.join_live(ctx, &link.reveal())
    }

    fn start_sharing(&mut self, ctx: &egui::Context, relay: &str) -> Result<(), Error> {
        let link = JoinLink::new_room(relay)?;
        let sharing = self.sharing.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "this window can't share live"))?;
        if sharing.live.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "this project is shared live already"));
        }
        // One that isn't a token stays in its field, to be put right.
        let typed = Some(sharing.panel.token.trim()).filter(|token| !token.is_empty()).map(str::parse::<AccessToken>).transpose()?;
        let typed = typed.map(|token| (token, std::mem::take(&mut sharing.panel.token)));
        let (keys, at) = (Arc::clone(&sharing.keys), relay.to_owned());
        let (project, revision) = (self.session.document().clone(), self.session.revision());
        let room = link.clone();
        let large = self.session.assets().context().supports_large_assets();
        let make = move || {
            let collab = room.share_project(&project, revision)?;
            Ok(match access(&*keys, &at, typed) {
                Some(token) => collab.with_access(token),
                None => collab,
            })
        };
        sharing.begin(ctx, link, make, false, large)?;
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

    /// Leaves the shared session; the project stays here as it is, the person's own again.
    fn stop_sharing(&mut self, said: Option<(NoticeKind, String)>) {
        if let Some(sharing) = &mut self.sharing {
            if sharing.live.take().is_some() {
                self.session.set_access(Access::owner());
            }
            if let Ok(mut desk) = sharing.desk.try_borrow_mut() {
                *desk = Desk::default();
            }
            sharing.panel.show_link = false;
            if let Ok(mut shared) = sharing.shared.try_borrow_mut() {
                shared.live = false;
                shared.status = json!({"state": "off"});
            }
        }
        if let Some((kind, said)) = said {
            self.notice = self.notices.notify(kind, said);
        }
    }

    /// One frame of live sharing: the requests that came, then the connection.
    pub(super) fn tick_sharing(&mut self, ctx: &egui::Context) {
        let Some(sharing) = &mut self.sharing else { return };
        let asks: Vec<Ask> = sharing.shared.try_borrow_mut().map(|mut shared| shared.asks.drain(..).collect()).unwrap_or_default();
        for ask in asks {
            match ask {
                Ask::Start(relay) => {
                    if let Err(error) = self.start_sharing(ctx, &relay) {
                        if self.sharing.as_ref().is_some_and(|sharing| sharing.live.is_none())
                            && let Some(Ok(mut shared)) = self.sharing.as_ref().map(|sharing| sharing.shared.try_borrow_mut())
                        {
                            shared.live = false;
                        }
                        self.notice = self.notices.error(format!("Couldn't share live: {}", error.message));
                    }
                }
                Ask::Join(link) => {
                    #[cfg(not(target_arch = "wasm32"))]
                    let result = self.sharing.as_mut().map_or(Ok(()), |sharing| (sharing.open_window)(&link.reveal()));
                    #[cfg(target_arch = "wasm32")]
                    let result = self.join_here(ctx, link);
                    if let Err(error) = result {
                        self.notice = self.notices.error(format!("Couldn't join: {}", error.message));
                    }
                }
                Ask::Stop => {
                    let said = if self.session.file_status().available {
                        (NoticeKind::Success, "Stopped sharing live. The project stays open here.")
                    } else {
                        (NoticeKind::Warning, "Stopped sharing live. The project stays open here, but this window can't save it.")
                    };
                    self.stop_sharing(Some((said.0, said.1.into())));
                }
            }
        }
        if let Err(why) = self.drive_sharing() {
            self.stop_sharing(Some((NoticeKind::Error, format!("Live sharing ended: {why}"))));
        }
        self.say_presence(ctx);
        if let Some(sharing) = &self.sharing {
            let status = sharing.status();
            if let Ok(mut shared) = sharing.shared.try_borrow_mut() {
                shared.status = status;
            }
            if sharing.live.is_some() {
                // Local edits go out, and the reconnect countdown moves, without input.
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
    }

    /// Takes in what the worker reported, applies what it planned, and hands it the session as
    /// it now is. An error ends the sharing.
    fn drive_sharing(&mut self) -> Result<(), String> {
        // While a background save writes, taking in a peer's edit would wait for the disk on
        // this thread (#367). The worker keeps the connection; its reports wait until the save
        // has settled, and the session it is handed is then the saved one.
        if self.session.file_status().saving {
            return Ok(());
        }
        let Some(sharing) = &mut self.sharing else { return Ok(()) };
        let Some(live) = &mut sharing.live else { return Ok(()) };
        let mut desk = sharing.desk.try_borrow_mut().map_err(|_| "live sharing is busy".to_string())?;
        let mut plans = Vec::new();
        for report in live.worker.reports()? {
            for event in report.events {
                match event {
                    // The relay forgets links while the room is empty; each connection tells it again.
                    Event::Connected(n) => {
                        live.state = State::Connected(n);
                        live.worker.queue(desk.links.again())?;
                    }
                    Event::Dropped { why, retry } => live.state = State::Reconnecting { why, at: Instant::now() + retry },
                    Event::Frame(_) => {}
                    #[cfg(not(target_arch = "wasm32"))]
                    Event::Arriving => {}
                }
            }
            if let Some(why) = report.ended {
                return Err(why);
            }
            live.status = report.status;
            live.dirty |= report.dirty;
            if let Some(notice) = report.notices.into_iter().last() {
                self.notice = self.notices.warning(notice);
            }
            plans.extend(report.plan);
        }
        desk.role = live.status.role;
        live.worker.queue(desk.links.take())?;
        drop(desk);
        // Opening another project here, or another copy of this one, must not send it into the
        // room.
        let replaced_here = live.lineage.as_ref().is_some_and(|lineage| !self.session.is_current_document(lineage));
        if !live.joining && (replaced_here || live.status.project_id.is_some_and(|id| id != self.session.document().id())) {
            return Err("another project was opened in this window".into());
        }
        let mut replaced = false;
        if live.joining
            && let Some(id) = live.status.project_id
        {
            self.session.adopt_joined(joining(id).map_err(|e| e.message)?).map_err(|e| e.message)?;
            live.joining = false;
            live.lineage = Some(self.session.document_lineage());
            live.sent = None;
            replaced = true;
        }
        for plan in plans {
            live.in_flight = false;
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
        if matches!(live.state, State::Connected(_)) && !live.joining && !live.in_flight && (live.dirty || live.sent != Some(self.session.revision())) {
            let revision = self.session.revision();
            // The copy is the one cost left here; it is made only when the document changed.
            let document = (live.sent != Some(revision)).then(|| self.session.document().clone());
            // A clone shares the session's storage: the worker reads assets the others ask for
            // from it, and seals those that came into it, away from this thread (#842).
            let assets = self.session.assets().clone();
            live.worker.turn(Turn { revision, document, assets })?;
            live.sent = Some(revision);
            live.in_flight = true;
            live.dirty = false;
        }
        // A joiner shows the shared project's first canvas once it has one.
        if replaced || !self.session.document().canvases().contains_key(&self.canvas) {
            if let Some(canvas) = sheet_view::home_canvas(self.session.document()) {
                self.canvas = canvas;
            }
            self.selection.clear();
            self.editors.clear();
            self.centred = false;
        }
        Ok(())
    }

    /// The share panel, under its chip.
    pub(super) fn share_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(sharing) = &self.sharing else { return };
        if !sharing.panel.open {
            return;
        }
        // Counted once per revision, not every frame.
        let key = (self.session.document().id(), self.session.revision());
        let handles = match &mut self.sharing {
            Some(sharing) => match sharing.panel.bound {
                Some((counted, handles)) if counted == key => handles,
                _ => {
                    let handles = nodecraft_engine::soul_ids::handles(self.session.document());
                    sharing.panel.bound = Some((key, handles));
                    handles
                }
            },
            None => return,
        };
        let mut open = true;
        let mut command: Option<(&'static str, serde_json::Value)> = None;
        crate::floating::panel(ctx, "Share live", egui::Id::new("nodecraft.share"), crate::floating::Home::RightTop, t).open(&mut open).show(ctx, |ui| {
            ui.set_max_width(t.minimap_height * 2.5);
            ui.horizontal(|ui| self.people_avatars(ui, t));
            let Some(sharing) = &mut self.sharing else { return };
            match &sharing.live {
                None => idle(ui, t, &mut sharing.panel, &mut command),
                Some(live) => shared(ui, t, live, live.status.role, &mut sharing.panel, &mut command),
            }
            account_bound(ui, t, handles);
        });
        if let Some(sharing) = &mut self.sharing {
            sharing.panel.open &= open;
        }
        if let Some((id, params)) = command
            && let Err(error) = self.session.dispatch(id, &params)
        {
            self.notice = self.notices.error(error.message);
        }
    }
}

impl Live {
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
    ui.separator();
    ui.label(
        egui::RichText::new(
            "This project uses Higgsfield Soul IDs. They work only on the account that trained them: others see the cards and settings, but runs on another account are refused before anything is paid.",
        )
        .small()
        .color(t.text_muted),
    );
}

/// Said wherever a relay is named that others on the way could listen to.
const IN_THE_OPEN: &str =
    "This relay isn't encrypted and isn't on your local network: people on the way could read the project and the access token. Use a wss:// address if it has one.";

/// Warns that `relay` carries the project in the open, when it does.
fn open_warning(ui: &mut egui::Ui, t: &Tokens, relay: &str) {
    if relay_to_share(relay).is_ok_and(|relay| sent_in_the_open(&relay)) {
        ui.label(egui::RichText::new(IN_THE_OPEN).color(t.stale));
    }
}

/// Nothing shared: share through a relay, or join with a link.
fn idle(ui: &mut egui::Ui, t: &Tokens, panel: &mut Panel, command: &mut Option<(&'static str, serde_json::Value)>) {
    ui.label(egui::RichText::new("Share this project with others through a relay. Everyone with the join link can edit it.").color(t.text_muted));
    ui.horizontal(|ui| {
        ui.label("Relay");
        ui.add(egui::TextEdit::singleline(&mut panel.relay).hint_text(RELAY_HINT).desired_width(t.minimap_height * 1.5));
    });
    open_warning(ui, t, &panel.relay);
    ui.horizontal(|ui| {
        let label = ui.label("Access token");
        ui.add(egui::TextEdit::singleline(&mut panel.token).password(true).hint_text("Only if the relay asks for one").desired_width(t.minimap_height * 1.5))
            .labelled_by(label.id)
            .on_hover_text("Whoever runs the relay gives it to you. NodeCraft keeps it in your keychain. People who join don't need it.");
    });
    if ui.add_enabled(!panel.relay.trim().is_empty(), egui::Button::new("Share")).clicked() {
        *command = Some(("share.start", json!({"relay": panel.relay.trim()})));
    }
    ui.separator();
    ui.label(egui::RichText::new(JOIN_LABEL).color(t.text_muted));
    ui.horizontal(|ui| {
        // Masked: whoever sees a join link can use it.
        ui.add(egui::TextEdit::singleline(&mut panel.join).password(true).hint_text("Paste a join link").desired_width(t.minimap_height * 1.5));
        if ui.add_enabled(!panel.join.trim().is_empty(), egui::Button::new("Join")).clicked() {
            *command = Some(("share.join", json!({"link": panel.join.trim()})));
            panel.join.clear();
        }
    });
}

/// Shared or joined: how it's going, the join link on request, and Stop.
fn shared(ui: &mut egui::Ui, t: &Tokens, live: &Live, role: Option<Role>, panel: &mut Panel, command: &mut Option<(&'static str, serde_json::Value)>) {
    let state = match &live.state {
        State::Connecting => "Connecting to the relay…".to_string(),
        State::Connected(_) if live.joining => "Connected; waiting for the project…".into(),
        State::Connected(_) => "Connected.".into(),
        State::Reconnecting { why, at } => {
            let secs = at.saturating_duration_since(Instant::now()).as_secs();
            format!("Disconnected: {why}. Trying again in {secs} s; your changes here are kept.")
        }
    };
    ui.label(state);
    let role = match role {
        // Said below, with why.
        Some(Role::Owner | Role::Edit | Role::Comment) if live.status.needs_newer.read_only => "You can look at this project, not change it.",
        Some(Role::Owner) => "You share this project: you edit it and manage its links.",
        Some(Role::Edit) => "You can edit this project.",
        Some(Role::Comment) => "You can read this project and discuss it.",
        Some(Role::View) => "You can look at this project; changes aren't yours to make.",
        None => "Waiting for the relay to say what you may do.",
    };
    ui.label(egui::RichText::new(role).color(t.text_muted));
    open_warning(ui, t, live.link.relay());
    if let Some(newer) = live.status.needs_newer.said() {
        ui.label(egui::RichText::new(newer).color(t.stale));
    }
    if matches!(live.link.key(), Key::Room(_)) {
        ui.separator();
        ui.label(egui::RichText::new("Anyone with the join link can open and edit this project.").color(t.text_muted));
        ui.horizontal(|ui| {
            if ui.button("Copy join link").clicked() {
                ui.ctx().copy_text(live.link.reveal());
            }
            let toggle = if panel.show_link { "Hide" } else { "Show" };
            if ui.button(toggle).clicked() {
                panel.show_link = !panel.show_link;
            }
        });
        if panel.show_link {
            ui.add(egui::Label::new(egui::RichText::new(live.link.reveal()).monospace()).wrap());
        }
    }
    ui.separator();
    if ui.button("Stop sharing").clicked() {
        *command = Some(("share.stop", json!({})));
    }
}

#[cfg(test)]
pub(super) mod tests;
