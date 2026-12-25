//! Sharing a project again in the room it was last shared in (`share.resume`).
//!
//! A window that stops sharing keeps the room, its share links and what the session and the room
//! last agreed on ([`Last`]), so it goes on from there: what was changed here since goes out, and
//! nothing the others did is put back to how it was. The desktop keeps the same for after a
//! restart ([`Disk`]), as of each time the project is saved: only then does the file on disk go on
//! from what was agreed. Which file that is is kept too, so a recovered project, an older copy or
//! a file whose room couldn't be kept isn't taken for it: what others did, and it holds or lacks,
//! would go out as this side's own changes. The room id goes to the keychain, the rest to the settings folder
//! ([`nodecraft_engine::collab::Rooms`]). Sharing in a new room forgets the last one.
use super::*;
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_engine::collab::Rooms;
use nodecraft_types::ProjectId;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// How long resuming waits for the last connection's thread to say what was agreed.
const AGREED_WAIT: Duration = Duration::from_secs(60);
/// How long closing the window waits for the room to be kept.
#[cfg(not(target_arch = "wasm32"))]
const CLOSE_WAIT: Duration = Duration::from_secs(3);

/// A room the open project can be shared in again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Room {
    pub(super) relay: String,
    /// When it was last shared, in seconds since 1970.
    pub(super) shared: u64,
    /// The project open here goes on from what was agreed there. If not, it can't go back.
    pub(super) goes_on: bool,
}

/// Why [`Room::goes_on`] is false, for whoever asks to resume anyway.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const NOT_RESUMABLE: Option<&str> = Some(nodecraft_engine::collab::NOT_FROM_HERE);
/// The browser keeps rooms only in the window that shared.
#[cfg(target_arch = "wasm32")]
pub(super) const NOT_RESUMABLE: Option<&str> = None;

/// The room this window last shared its project in.
pub(super) struct Last {
    link: JoinLink,
    /// As [`Links::kept`] gives them.
    links: serde_json::Value,
    /// The document that was shared: another one opened here isn't.
    lineage: DocumentLineage,
    shared: u64,
    held: Held,
    /// The file it is kept with for after a restart; none before the project is next saved.
    #[cfg(not(target_arch = "wasm32"))]
    file: Option<Blake3>,
}

/// What the session and the room agreed on.
enum Held {
    /// On its way from the thread.
    Coming(worker::Finishing),
    Here(Arc<Agreed>),
}

impl Held {
    fn wait(self) -> Result<Arc<Agreed>, Error> {
        match self {
            Self::Here(agreed) => Some(agreed),
            Self::Coming(coming) => Instant::now().checked_add(AGREED_WAIT).and_then(|deadline| coming.wait(deadline)).map(Arc::new),
        }
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "what the last room held isn't known any more; share the project in a new room"))
    }
}

impl Last {
    /// What `live`, now let go, leaves to go back to; `None` for a room joined rather than shared
    /// from here, one the relay never took it into, or when another document is open.
    pub(super) fn of(live: Live, links: serde_json::Value, session: &Session) -> Option<Self> {
        #[cfg(not(target_arch = "wasm32"))]
        let file = live.kept.filter(|(revision, _)| *revision == session.revision()).map(|(_, file)| file);
        let Live { link, worker, lineage, from_here, entered, agreed, .. } = live;
        let lineage = lineage.filter(|lineage| from_here && entered && session.is_current_document(lineage))?;
        let held = match agreed {
            Some(agreed) => Held::Here(Arc::new(agreed)),
            None => Held::Coming(worker.finish()?),
        };
        Some(Self {
            link,
            links,
            lineage,
            shared: now(),
            held,
            #[cfg(not(target_arch = "wasm32"))]
            file,
        })
    }
}

/// The room kept in the settings folder for after a restart.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) struct Disk {
    rooms: Option<Rooms>,
    /// What is kept for the open document, looked up once for each.
    found: Option<Found>,
    /// The room being read for the open document, with its key from the keychain, which may ask
    /// the person first.
    opening: Option<(DocumentLineage, Receiver<Result<Opened, Error>>)>,
    /// The last reading or writing of what is kept: the next one waits for it.
    writing: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(target_arch = "wasm32"))]
struct Found {
    lineage: DocumentLineage,
    /// The file the document was opened from, or last saved to.
    file: Option<Blake3>,
    room: Option<Room>,
}

#[cfg(not(target_arch = "wasm32"))]
struct Opened {
    link: JoinLink,
    links: Links,
    agreed: Agreed,
}

#[cfg(not(target_arch = "wasm32"))]
impl Disk {
    pub(super) fn opening(&self) -> bool {
        self.opening.is_some()
    }

    /// Gives up opening a room, and looks again for what is kept.
    pub(super) fn reset(&mut self) {
        self.opening = None;
        self.found = None;
    }

    /// Runs `write` away from the window, after what was asked to be written before it.
    pub(super) fn write(&mut self, write: impl FnOnce() -> Result<(), Error> + Send + 'static) {
        let before = self.writing.take();
        let spawned = std::thread::Builder::new().name("nodecraft-share-keep".into()).spawn(move || {
            if let Some(before) = before {
                // One that failed left what was there.
                let _ = before.join();
            }
            if let Err(error) = write() {
                log::warn!("the shared room isn't kept for the next time: {}", error.message);
            }
        });
        match spawned {
            Ok(writing) => self.writing = Some(writing),
            Err(error) => log::warn!("the shared room isn't kept for the next time: {error}"),
        }
    }

    /// Waits until `deadline` for what is being written.
    fn written(&self, deadline: Instant) {
        while self.writing.as_ref().is_some_and(|writing| !writing.is_finished()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The keychain entry holding the id of the room `project` is shared in.
#[cfg(not(target_arch = "wasm32"))]
fn account(project: ProjectId) -> Result<Account, Error> {
    Account::new(&format!("shared-room:{project}")).map_err(|_| Error::new(ErrorKind::Internal, "the room's key has no name to be kept under"))
}

#[cfg(not(target_arch = "wasm32"))]
fn open(rooms: &Rooms, keys: &dyn SecretStore, project: ProjectId, file: Option<Blake3>, relay: &str) -> Result<Opened, Error> {
    let no_key = |why: String| {
        Error::new(ErrorKind::NotFound, format!("the key to the last room can't be read from the keychain ({why}); try again, or share in a new room"))
    };
    let key = keys.get(&account(project)?).map_err(|e| no_key(e.to_string()))?.ok_or_else(|| no_key("it isn't there".into()))?;
    let room: nodecraft_sync::RoomId = key.expose().parse()?;
    let (links, agreed) = rooms.load(project, &room, file)?;
    Ok(Opened { link: JoinLink::new(relay, Key::Room(room))?, links, agreed })
}

impl Sharing {
    /// The room the open project was last shared in, and whether it can be shared there again.
    pub(super) fn resumable(&self) -> Option<Room> {
        if let Some(last) = &self.last {
            return Some(Room { relay: last.link.relay().to_owned(), shared: last.shared, goes_on: true });
        }
        #[cfg(not(target_arch = "wasm32"))]
        return self.disk.found.as_ref().and_then(|found| found.room.clone());
        #[cfg(target_arch = "wasm32")]
        None
    }

    /// Keeps the rooms projects are shared in, in `dir`, for after a restart.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn keep_rooms_in(&mut self, dir: std::path::PathBuf) {
        self.disk = Disk { rooms: Some(Rooms::new(dir)), ..Disk::default() };
    }

    /// What keeps the room `link` opens for the next time `project` is shared; `None` when there
    /// is nowhere to.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn keeper(&self, project: ProjectId, link: &JoinLink) -> Option<Keeper> {
        let rooms = self.disk.rooms.clone()?;
        let Key::Room(room) = link.key().clone() else { return None };
        let (relay, keys) = (link.relay().to_owned(), Arc::clone(&self.keys));
        let mut keyed = false;
        let mut keep = move |keep| -> Result<(), Error> {
            match keep {
                worker::Keep::Room(links) => {
                    // Without its key the room couldn't be opened again.
                    if !keyed {
                        let key = Secret::new(room.as_str()).and_then(|key| keys.set(&account_or(project)?, &key));
                        key.map_err(|e| Error::new(ErrorKind::Internal, e.to_string()))?;
                        keyed = true;
                    }
                    for gone in rooms.keep(project, &room, &relay, &links, now())? {
                        let _ = account_or(gone).and_then(|account| keys.delete(&account));
                    }
                    Ok(())
                }
                worker::Keep::Agreed(agreed, file) => rooms.agree(project, &room, &agreed, file),
            }
        };
        Some(Box::new(move |what| {
            if let Err(error) = keep(what) {
                log::warn!("the shared room isn't kept for the next time: {}", error.message);
            }
        }))
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn keeper(&self, _project: ProjectId, _link: &JoinLink) -> Option<Keeper> {
        None
    }
}

/// [`account`], failing as the keychain does.
#[cfg(not(target_arch = "wasm32"))]
fn account_or(project: ProjectId) -> Result<Account, nodecraft_engine::secrets::SecretError> {
    account(project).map_err(|e| nodecraft_engine::secrets::SecretError::Invalid(e.message))
}

impl NodeCraftApp {
    /// Shares the project again in the room it was last shared in.
    pub(super) fn resume_sharing(&mut self, ctx: &egui::Context) -> Result<(), Error> {
        let sharing = self.sharing.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "this window can't share live"))?;
        if sharing.live.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "this project is shared live already"));
        }
        // One that isn't a token is said before the room is taken, which could then be lost.
        let typed = sharing.panel.token.trim();
        if !typed.is_empty() {
            typed.parse::<AccessToken>()?;
        }
        if let Some(Last { link, links, held, shared, .. }) = sharing.last.take() {
            #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
            let mut links = Links::restore(&links)?;
            // Another window may have shared the project there since: a link it revoked must not be
            // brought back from here. The browser keeps nothing another tab could read.
            #[cfg(not(target_arch = "wasm32"))]
            if let (Some(rooms), Key::Room(room)) = (&sharing.disk.rooms, link.key())
                && let Some((kept, at)) = rooms.links(self.session.document().id(), room)
            {
                links.learn(kept, at > shared);
            }
            #[cfg(target_arch = "wasm32")]
            let _ = shared;
            return self.enter_again(ctx, link, links, held);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(Found { lineage, file, room: Some(room) }) = &sharing.disk.found
            && self.session.is_current_document(lineage)
            && let Some(rooms) = sharing.disk.rooms.clone()
        {
            let (project, file, relay, keys, wake) = (self.session.document().id(), *file, room.relay.clone(), Arc::clone(&sharing.keys), ctx.clone());
            let lineage = lineage.clone();
            let (to, from) = channel();
            let before = sharing.disk.writing.take();
            let reading = std::thread::Builder::new()
                .name("nodecraft-share-resume".into())
                .spawn(move || {
                    // A save just made is named by what is kept first: `file` is that one.
                    if let Some(before) = before {
                        let _ = before.join();
                    }
                    // Gone only if the person stopped meanwhile.
                    let _ = to.send(open(&rooms, &*keys, project, file, &relay));
                    crate::wake::wake(&wake);
                })
                .map_err(|e| Error::new(ErrorKind::Unsupported, format!("can't start live sharing: {e}")))?;
            sharing.disk.writing = Some(reading);
            sharing.disk.opening = Some((lineage, from));
            return Ok(());
        }
        Err(Error::new(ErrorKind::NotFound, "no room is kept for this project on this computer; share it in a new one"))
    }

    fn enter_again(&mut self, ctx: &egui::Context, link: JoinLink, links: Links, held: Held) -> Result<(), Error> {
        let large = self.session.assets().context().supports_large_assets();
        let sharing = self.sharing.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "this window can't share live"))?;
        let typed = sharing.typed_token()?;
        let Key::Room(room) = link.key().clone() else { return Err(Error::new(ErrorKind::InvalidInput, "a share link joins a project; it can't share one")) };
        let (keys, relay, called) = (Arc::clone(&sharing.keys), link.relay().to_owned(), sharing.called.clone());
        let make = move || {
            let collab = Collab::resume(room, &*held.wait()?)?.called(called);
            Ok(match access(&*keys, &relay, typed) {
                Some(token) => collab.with_access(token),
                None => collab,
            })
        };
        let entering = Entering { joining: false, again: true, links, keeper: sharing.keeper(self.session.document().id(), &link) };
        sharing.begin(ctx, link, make, entering, large)?;
        sharing.panel.open = true;
        if let Some(live) = &mut sharing.live {
            live.lineage = Some(self.session.document_lineage());
        }
        Ok(())
    }

    /// Keeps what there is to go back to up with the open project, and goes back once a room
    /// being opened is there.
    pub(super) fn tick_resume(&mut self, ctx: &egui::Context) {
        let Some(sharing) = &mut self.sharing else { return };
        if let Some(last) = &mut sharing.last
            && let Held::Coming(coming) = &mut last.held
            && let Some(agreed) = coming.poll()
        {
            match agreed {
                Some(agreed) => last.held = Held::Here(Arc::new(agreed)),
                None => sharing.last = None,
            }
        }
        if sharing.last.as_ref().is_some_and(|last| !self.session.is_current_document(&last.lineage)) {
            sharing.last = None;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
        #[cfg(not(target_arch = "wasm32"))]
        self.tick_kept_room(ctx);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn tick_kept_room(&mut self, ctx: &egui::Context) {
        let Some(sharing) = &mut self.sharing else { return };
        sharing.saved_since(&self.session);
        // While this window has the room itself, what is kept of it isn't looked at.
        if sharing.live.is_none()
            && sharing.last.is_none()
            && !sharing.disk.found.as_ref().is_some_and(|found| self.session.is_current_document(&found.lineage))
        {
            let file = self.session.saved_file();
            let room = sharing.disk.rooms.as_ref().and_then(|rooms| rooms.find(self.session.document().id(), file));
            let room = room.map(|room| Room { relay: room.relay, shared: room.shared, goes_on: room.goes_on });
            sharing.disk.found = Some(Found { lineage: self.session.document_lineage(), file, room });
        }
        let current = sharing.disk.opening.as_ref().is_some_and(|(lineage, _)| self.session.is_current_document(lineage));
        let opened = match sharing.disk.opening.as_ref().map(|(_, opening)| opening.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(opened)) => opened,
            Some(Err(TryRecvError::Disconnected)) => Err(Error::new(ErrorKind::Internal, "opening the last room stopped unexpectedly")),
        };
        sharing.disk.opening = None;
        let resumed = opened.and_then(|Opened { link, links, agreed }| {
            if !current {
                return Err(Error::new(ErrorKind::Conflict, "another project was opened in this window"));
            }
            self.enter_again(ctx, link, links, Held::Here(Arc::new(agreed)))
        });
        self.said_if_not_shared(resumed);
    }

    /// The window is closing: what was saved is kept with its room, for a moment at most.
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::app) fn close_sharing(&mut self) {
        let file = self.session.saved_file().filter(|_| !self.session.file_status().dirty);
        let Some(sharing) = &mut self.sharing else { return };
        let Some(deadline) = Instant::now().checked_add(CLOSE_WAIT) else { return };
        if let Some(mut live) = sharing.live.take() {
            if !live.keeps || !live.entered || live.keep_saved(&self.session).is_err() {
                return;
            }
            // It says so once all it was asked is done, a save kept a moment ago included.
            let _ = live.worker.finish().and_then(|finishing| finishing.wait(deadline));
        } else {
            // A room still being opened isn't gone back to any more. Its thread may be waiting for the
            // keychain to ask the person, and what was saved meanwhile needn't.
            if sharing.disk.opening.take().is_some() {
                sharing.disk.writing = None;
            }
            if let Some(last) = sharing.last.as_mut().filter(|last| file.is_some() && last.file != file) {
                let Some(held) = last.wait_until(deadline) else { return };
                last.held = held;
            }
            sharing.saved_since(&self.session);
            sharing.disk.written(deadline);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Last {
    /// What was agreed, waited for until `deadline`.
    fn wait_until(&mut self, deadline: Instant) -> Option<Held> {
        loop {
            match &mut self.held {
                Held::Here(agreed) => return Some(Held::Here(Arc::clone(agreed))),
                Held::Coming(coming) => match coming.poll() {
                    Some(agreed) => return agreed.map(|agreed| Held::Here(Arc::new(agreed))),
                    None if Instant::now() >= deadline => return None,
                    None => std::thread::sleep(Duration::from_millis(10)),
                },
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Sharing {
    /// Keeps which file the last room goes with up with the session, when it was saved while it
    /// wasn't shared: that file goes on from what was agreed as the one before it did. While the
    /// room is being opened with the file before, that one stays: the new one is kept once it is
    /// shared again, or here if it can't be.
    fn saved_since(&mut self, session: &Session) {
        if self.disk.opening() {
            return;
        }
        let Some(rooms) = self.disk.rooms.clone() else { return };
        let Some(file) = session.saved_file().filter(|_| self.live.is_none() && !session.file_status().dirty) else { return };
        let project = session.document().id();
        let before = if let Some(last) = &mut self.last {
            // Until the last connection's thread has ended, it may still be keeping the room.
            let Held::Here(agreed) = &last.held else { return };
            if last.file == Some(file) || !session.is_current_document(&last.lineage) {
                return;
            }
            let Some(before) = last.file.replace(file) else {
                let Key::Room(room) = last.link.key().clone() else { return };
                let agreed = Arc::clone(agreed);
                self.disk.write(move || rooms.agree(project, &room, &agreed, file));
                return;
            };
            before
        } else {
            let Some(found) = &mut self.disk.found else { return };
            let goes_on = found.room.as_ref().is_some_and(|room| room.goes_on);
            if !goes_on || found.file == Some(file) || !session.is_current_document(&found.lineage) {
                return;
            }
            let Some(before) = found.file.replace(file) else { return };
            before
        };
        self.disk.write(move || rooms.saved_again(project, before, file));
    }
}

/// How long ago `then` was at `now`, both in seconds since 1970, in words.
pub(super) fn ago(then: u64, now: u64) -> String {
    let minutes = now.saturating_sub(then) / 60;
    let (n, unit) = match minutes {
        0 => return "just now".into(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}
