//! Where the relay keeps its rooms across a restart (#1068), when it is given a folder to keep
//! them in. Each room is a folder named by a hash of its id (the id itself, the key to the room,
//! is never written): `links.json` holds its share links with their terms, those taken back, and
//! when it was last used, `room` its document as one update, `log` the updates since, and `assets/` the media it
//! held, one file per content hash. A room that changes is saved by adding what changed to its
//! log, so a large one costs no more than its edits. A log that has grown to half the size of the
//! document is folded into it ([`Folding`]), from the files alone: nobody waits for that. Every
//! other write goes to a new file that replaces the old one whole, and each part of a log carries
//! its hash, so a crash leaves the last complete copy. An update merged twice changes nothing, so
//! a crash between a new document and the end of its old log costs nothing either.
//!
//! The store is bounded: a room nobody used for `keep` is forgotten, and when what a save would
//! add goes past the most rooms or bytes, the rooms used longest ago go first, if nobody used
//! them for [`MIN_AGE`]. A room someone is in is never forgotten. What is read back is hostile:
//! sizes are capped before reading, and the room checks what it restores ([`Room::restore`]).
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nodecraft_sync::{Frame, Grant, Kept as Asset, Room, RoomId};
use serde_json::{Value, json};

/// A room's name in the store and in the relay's memory: a hash of its id.
pub type RoomKey = [u8; 32];

/// The share links of a room, by the hash of each one's key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Links {
    /// Those that let people in, with their terms.
    pub open: Vec<([u8; 32], Grant)>,
    /// Those taken back, the latest last: an older copy of the project must not bring one back.
    pub revoked: Vec<[u8; 32]>,
}

impl Links {
    pub fn of(room: &Room) -> Self {
        Self { open: room.links().map(|(hash, grant)| (*hash, grant.clone())).collect(), revoked: room.revoked().copied().collect() }
    }
}

/// The most rooms the store keeps.
pub const MAX_STORED_ROOMS: usize = 256;
/// How long a room must have gone unused, in seconds, before another that grows may take its
/// place: seven days. Anyone can open a room and fill it, so growing isn't enough to push out
/// what others still use.
const MIN_AGE: u64 = 7 * 24 * 3600;
/// The most bytes one room's document may take on disk, as a room holds at most.
const MAX_DOCUMENT_BYTES: u64 = 512 << 20;
/// The most bytes one room's assets may take on disk, as a room keeps at most.
const MAX_ASSET_BYTES: u64 = 512 << 20;
/// The most bytes a links file may take: a room's 256 links, the 1024 taken back, and then some.
const MAX_LINKS_BYTES: u64 = 1 << 20;
/// What a room's document file starts with.
const MAGIC: &[u8; 8] = b"NCRROOM1";
/// A log is folded into its document once it is half as large, and past this.
const FOLD_PAST: u64 = 1 << 20;
/// What goes before each part of a log: its length and its hash.
const PART_HEAD: usize = 8 + 32;

/// The key of the room `id`.
pub fn key(id: &RoomId) -> RoomKey {
    let mut hasher = blake3::Hasher::new_derive_key("nodecraft relay room key 2026-11-06");
    hasher.update(id.as_str().as_bytes());
    *hasher.finalize().as_bytes()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        let at = index.checked_mul(2)?;
        *byte = u8::from_str_radix(text.get(at..at.checked_add(2)?)?, 16).ok()?;
    }
    Some(out)
}

/// What the store knows of one room without reading its document.
#[derive(Clone, Debug)]
struct Kept {
    links: Links,
    /// When it was last used, in seconds since 1970.
    used: u64,
    /// Bytes on disk: its document, log and assets.
    bytes: u64,
    /// The bytes of its document file, and of its log up to where it reads back.
    document: u64,
    log: u64,
    /// Whether the log was read through, or written, since the store was opened: only then is
    /// `log` where its next part goes.
    read: bool,
    /// How large the log may grow before it is folded.
    fold_past: u64,
    /// The assets already on disk.
    assets: BTreeSet<[u8; 32]>,
}

/// A room as the relay hands it over to be kept.
pub struct Snapshot {
    pub document: Document,
    pub links: Links,
    /// Assets not yet on disk: the room's own copies.
    pub assets: Vec<([u8; 32], Asset)>,
    pub used: u64,
}

/// A room's document, as it is to be kept.
pub enum Document {
    /// All of it as one update.
    Whole(Vec<u8>),
    /// The updates it took in since the last save, or since it was opened: nothing but
    /// [`Frame::Update`]s.
    More(Vec<Arc<Frame>>),
}

/// Why a save didn't keep a room.
#[derive(Debug, PartialEq, Eq)]
pub enum NotKept {
    /// The store is full of rooms in use, or the room alone is past what it holds.
    Full,
    /// Writing failed: the disk is full, or the folder can't be written.
    Io,
}

pub struct Store {
    dir: PathBuf,
    rooms: BTreeMap<RoomKey, Kept>,
    /// How long a room nobody uses is kept, in seconds.
    keep: u64,
    /// The most bytes every room together may take.
    max_bytes: u64,
}

impl Store {
    /// Opens the store in `dir`, making it if it isn't there, and forgets the rooms nobody used
    /// within `keep` seconds of `now`. Folders that aren't rooms are left alone; a room that
    /// can't be read is forgotten.
    pub fn open(dir: &Path, keep: u64, max_bytes: u64, now: u64) -> Result<Self, String> {
        fs::create_dir_all(dir).map_err(|_| "the relay can't make its store folder".to_owned())?;
        let entries = fs::read_dir(dir).map_err(|_| "the relay can't read its store folder".to_owned())?;
        let mut store = Self { dir: dir.to_owned(), rooms: BTreeMap::new(), keep, max_bytes };
        for entry in entries.flatten() {
            let Some(key) = entry.file_name().to_str().and_then(unhex) else { continue };
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            match store.read_kept(&key) {
                Some(kept) if store.rooms.len() < MAX_STORED_ROOMS => {
                    store.rooms.insert(key, kept);
                }
                _ => store.remove(&key),
            }
        }
        store.expire(now, &BTreeSet::new());
        Ok(store)
    }

    fn room_dir(&self, key: &RoomKey) -> PathBuf {
        self.dir.join(hex(key))
    }

    fn read_kept(&self, key: &RoomKey) -> Option<Kept> {
        let dir = self.room_dir(key);
        let links = read_capped(&dir.join("links.json"), MAX_LINKS_BYTES)?;
        let value: Value = serde_json::from_slice(&links).ok()?;
        let used = value.get("used")?.as_u64()?;
        let mut links = Links::default();
        for link in value.get("links")?.as_array()?.iter().take(nodecraft_sync::MAX_LINKS) {
            let hash = unhex(link.get("hash")?.as_str()?)?;
            let grant: Grant = serde_json::from_value(link.get("grant")?.clone()).ok()?;
            links.open.push((hash, grant));
        }
        // Not in what a relay from before it wrote.
        if let Some(revoked) = value.get("revoked") {
            for hash in revoked.as_array()?.iter().take(nodecraft_sync::MAX_REVOKED) {
                links.revoked.push(unhex(hash.as_str()?)?);
            }
        }
        let len = |name: &str| fs::metadata(dir.join(name)).map(|meta| meta.len()).unwrap_or(0);
        let (document, log) = (len("room"), len("log"));
        let mut assets = BTreeSet::new();
        let mut bytes = document.saturating_add(log);
        for entry in fs::read_dir(dir.join("assets")).into_iter().flatten().flatten() {
            let Some(hash) = entry.file_name().to_str().and_then(unhex) else { continue };
            bytes = bytes.saturating_add(entry.metadata().map(|meta| meta.len()).unwrap_or(0));
            assets.insert(hash);
        }
        Some(Kept { links, used, bytes, document, log, read: false, fold_past: fold_past(document), assets })
    }

    /// Whether the store keeps the room `key`.
    pub fn has(&self, key: &RoomKey) -> bool {
        self.rooms.contains_key(key)
    }

    /// Reads the room `key` back. A room that can't be read is forgotten.
    pub fn load(&mut self, key: &RoomKey) -> Option<Room> {
        let kept = self.rooms.get(key)?.clone();
        let dir = self.room_dir(key);
        let room = (|| {
            let (updates, log) = read_document(&dir)?;
            let mut assets = Vec::new();
            let mut total = 0u64;
            for hash in &kept.assets {
                let Some(bytes) = read_capped(&dir.join("assets").join(hex(hash)), MAX_ASSET_BYTES.saturating_sub(total)) else { continue };
                total = total.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
                assets.push((*hash, bytes));
            }
            Some((Room::restore(&updates, kept.links.open.clone(), assets).ok()?.with_revoked(kept.links.revoked.iter().copied()), log))
        })();
        match (room, self.rooms.get_mut(key)) {
            (Some((room, log)), Some(kept)) => {
                kept.bytes = kept.bytes.saturating_sub(kept.log).saturating_add(log);
                kept.log = log;
                kept.read = true;
                Some(room)
            }
            _ => {
                self.remove(key);
                None
            }
        }
    }

    /// Keeps `snapshot` as the room `key`, making space by forgetting rooms nobody used for
    /// [`MIN_AGE`], the longest unused first, but never one in `busy`. When it can't be kept,
    /// what the store had of the room may be partly replaced: say so with
    /// [`Self::keep_links`].
    pub fn save(&mut self, key: RoomKey, snapshot: Snapshot, busy: &BTreeSet<RoomKey>) -> Result<(), NotKept> {
        let dir = self.room_dir(&key);
        let old = self.rooms.get(&key);
        let mut assets = old.map(|kept| kept.assets.clone()).unwrap_or_default();
        let new_assets: Vec<&([u8; 32], Asset)> = snapshot.assets.iter().filter(|(hash, _)| !assets.contains(hash)).collect();
        let part = match &snapshot.document {
            Document::Whole(_) => Vec::new(),
            Document::More(updates) => log_part(updates),
        };
        let (old_document, old_log) = old.map_or((0, 0), |kept| (kept.document, kept.log));
        let (document_len, log) = match &snapshot.document {
            Document::Whole(document) => (byte_len(document).saturating_add(byte_len(MAGIC)), 0),
            // Where its log ends isn't known: only the whole document will do.
            Document::More(_) if old.is_some_and(|kept| !kept.read) => return Err(NotKept::Io),
            Document::More(_) => (old_document, old_log.saturating_add(byte_len(&part))),
        };
        let added: u64 = new_assets.iter().map(|(_, bytes)| u64::try_from(bytes.len()).unwrap_or(u64::MAX)).fold(0, u64::saturating_add);
        let media = old.map_or(0, |kept| kept.bytes.saturating_sub(old_document).saturating_sub(old_log));
        let bytes = media.saturating_add(document_len).saturating_add(log).saturating_add(added);
        if document_len.max(log) > MAX_DOCUMENT_BYTES.saturating_add(8) || bytes > self.max_bytes {
            return Err(NotKept::Full);
        }
        // Make space: the rooms used longest ago go first, never this one or one in use. A room
        // the store doesn't keep yet takes only free space, so new rooms (anyone can open one)
        // never push out kept ones.
        let mut others: u64 = self.rooms.iter().filter(|(k, _)| **k != key).map(|(_, kept)| kept.bytes).fold(0, u64::saturating_add);
        let mut count = self.rooms.len();
        let mut idle: Vec<(u64, RoomKey, u64)> = Vec::new();
        if self.rooms.contains_key(&key) {
            let may_go = |k: &RoomKey, kept: &Kept| *k != key && !busy.contains(k) && snapshot.used.saturating_sub(kept.used) >= MIN_AGE;
            idle = self.rooms.iter().filter(|(k, kept)| may_go(k, kept)).map(|(k, kept)| (kept.used, *k, kept.bytes)).collect();
            idle.sort_unstable();
        } else {
            count = count.saturating_add(1);
        }
        // Which rooms go is settled before any does: if all of them wouldn't be enough, none is
        // forgotten for nothing.
        let mut going = Vec::new();
        let mut idle = idle.into_iter();
        while others.saturating_add(bytes) > self.max_bytes || count > MAX_STORED_ROOMS {
            let Some((_, oldest, freed)) = idle.next() else { return Err(NotKept::Full) };
            others = others.saturating_sub(freed);
            count = count.saturating_sub(1);
            going.push(oldest);
        }
        for oldest in going {
            self.remove(&oldest);
        }
        fs::create_dir_all(dir.join("assets")).map_err(|_| NotKept::Io)?;
        for (hash, bytes) in new_assets {
            replace(&dir.join("assets"), &hex(hash), &[bytes])?;
            assets.insert(*hash);
        }
        let known = self.rooms.contains_key(&key);
        match &snapshot.document {
            Document::Whole(document) => {
                replace(&dir, "room", &[MAGIC.as_slice(), document])?;
                drop_file(&dir.join("log"));
            }
            Document::More(_) => {
                // Files the store knows nothing of, that it couldn't remove once.
                if !known && dir.join("room").exists() {
                    fs::remove_file(dir.join("room")).map_err(|_| NotKept::Io)?;
                }
                if !part.is_empty() || !known {
                    append(&dir.join("log"), old_log, &part)?;
                }
            }
        }
        // The links go last: they are what lets anyone in, and what a revocation takes away.
        write_links(&dir, &snapshot.links, snapshot.used)?;
        let fold_past = self.rooms.get(&key).filter(|kept| kept.document == document_len).map_or_else(|| fold_past(document_len), |kept| kept.fold_past);
        self.rooms.insert(key, Kept { links: snapshot.links, used: snapshot.used, bytes, document: document_len, log, read: true, fold_past, assets });
        Ok(())
    }

    /// The room's log, if it has grown enough to be folded into its document: to be folded
    /// without the store held, and handed to [`Self::folded`] before the room's next save.
    pub fn to_fold(&self, key: &RoomKey) -> Option<Folding> {
        let kept = self.rooms.get(key)?;
        (kept.read && kept.log > kept.fold_past).then(|| Folding { dir: self.room_dir(key) })
    }

    /// Takes up what [`Folding::run`] made of the room's log. When it couldn't, the log grows on,
    /// and is tried again at twice the size.
    pub fn folded(&mut self, key: &RoomKey, folded: Option<Folded>) {
        let dir = self.room_dir(key);
        let Some(kept) = self.rooms.get_mut(key) else { return };
        match folded.and_then(|Folded { file, len }| file.persist(dir.join("room")).ok().map(|_| len)) {
            Some(document) => {
                // What stays of the old log changes nothing, and the next part goes over it.
                drop_file(&dir.join("log"));
                kept.bytes = kept.bytes.saturating_sub(kept.document).saturating_sub(kept.log).saturating_add(document);
                kept.document = document;
                kept.log = 0;
                kept.fold_past = fold_past(document);
            }
            None => kept.fold_past = kept.log.saturating_mul(2),
        }
    }

    /// After a save that failed: keeps the room `key` as the store last had it, but with `links`,
    /// so a link taken back since stays so. A room the store never had is forgotten, and so is
    /// one whose links have changed and can't be written either: what is on disk could let
    /// someone in who no longer may.
    pub fn keep_links(&mut self, key: &RoomKey, links: &Links, used: u64) {
        let kept = self.rooms.get(key).is_some_and(|kept| {
            // Written even when they are the same, for when the room was used; but a full disk
            // then costs it nothing.
            write_links(&self.room_dir(key), links, used).is_ok() || kept.links == *links
        });
        // Read again: the save may have written some of what it was to.
        match kept.then(|| self.read_kept(key)).flatten() {
            Some(kept) => {
                self.rooms.insert(*key, Kept { used, ..kept });
            }
            None => self.remove(key),
        }
    }

    /// The rooms the store keeps, and which of them holds each share link.
    pub fn index(&self) -> (BTreeSet<RoomKey>, BTreeMap<[u8; 32], RoomKey>) {
        let links = self.rooms.iter().flat_map(|(key, kept)| kept.links.open.iter().map(|(hash, _)| (*hash, *key))).collect();
        (self.rooms.keys().copied().collect(), links)
    }

    /// Forgets the rooms nobody used within the store's keep of `now`, except those in `busy`.
    pub fn expire(&mut self, now: u64, busy: &BTreeSet<RoomKey>) {
        let gone: Vec<RoomKey> =
            self.rooms.iter().filter(|(key, kept)| !busy.contains(*key) && now.saturating_sub(kept.used) > self.keep).map(|(key, _)| *key).collect();
        for key in gone {
            self.remove(&key);
        }
    }

    /// The assets the room `key` has on disk.
    pub fn assets_of(&self, key: &RoomKey) -> BTreeSet<[u8; 32]> {
        self.rooms.get(key).map(|kept| kept.assets.clone()).unwrap_or_default()
    }

    /// How many rooms, and how many bytes, the store keeps.
    #[cfg(test)]
    pub fn held(&self) -> (usize, u64) {
        (self.rooms.len(), self.rooms.values().map(|kept| kept.bytes).fold(0, u64::saturating_add))
    }

    fn remove(&mut self, key: &RoomKey) {
        self.rooms.remove(key);
        let _ = fs::remove_dir_all(self.room_dir(key));
    }
}

/// A room's log to be folded into its document.
pub struct Folding {
    dir: PathBuf,
}

/// The document with its log folded in, in a file beside it.
pub struct Folded {
    file: tempfile::NamedTempFile,
    len: u64,
}

impl Folding {
    /// Reads both and writes the document they make: as long as the store wrote neither
    /// meanwhile, which takes the one thread that saves.
    pub fn run(&self) -> Option<Folded> {
        let (updates, _) = read_document(&self.dir)?;
        let document = Room::restore(&updates, [], []).ok()?.document()?;
        drop(updates);
        let file = write_new(&self.dir, &[MAGIC.as_slice(), &document]).ok()?;
        Some(Folded { file, len: byte_len(&document).saturating_add(byte_len(MAGIC)) })
    }
}

fn byte_len(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).unwrap_or(u64::MAX)
}

fn fold_past(document: u64) -> u64 {
    FOLD_PAST.max(document / 2)
}

/// The room's document in `dir` as the updates that make it up, and how far its log reads back.
/// A room nothing was shared in has none; `None` for one that can't be read.
fn read_document(dir: &Path) -> Option<(Vec<Vec<u8>>, u64)> {
    let read = |name: &str| match read_capped(&dir.join(name), MAX_DOCUMENT_BYTES.saturating_add(8)) {
        None if !dir.join(name).exists() => Some(None),
        read => read.map(Some),
    };
    let mut updates = Vec::new();
    if let Some(document) = read("room")? {
        updates.push(document.strip_prefix(MAGIC.as_slice())?.to_vec());
    }
    let log = read("log")?.unwrap_or_default();
    let mut left = log.as_slice();
    // A relay that was stopped while it wrote leaves part of a part: what is before it counts.
    while let Some((part, rest)) = next_part(left) {
        updates.extend(part);
        left = rest;
    }
    let end = byte_len(&log).saturating_sub(byte_len(left));
    Some((updates, end))
}

/// What one save adds to a log: how long it is, its hash, and each update with its length.
fn log_part(updates: &[Arc<Frame>]) -> Vec<u8> {
    let mut body = Vec::new();
    for update in updates {
        if let Frame::Update(update) = &**update
            && let Ok(len) = u32::try_from(update.len())
        {
            body.extend_from_slice(&len.to_le_bytes());
            body.extend_from_slice(update);
        }
    }
    if body.is_empty() {
        return body;
    }
    let mut part = Vec::with_capacity(body.len().saturating_add(PART_HEAD));
    part.extend_from_slice(&byte_len(&body).to_le_bytes());
    part.extend_from_slice(blake3::hash(&body).as_bytes());
    part.append(&mut body);
    part
}

/// The updates of the first part of `log`, and what follows it; `None` at its end, or where it
/// doesn't read back.
fn next_part(log: &[u8]) -> Option<(Vec<Vec<u8>>, &[u8])> {
    let (len, rest) = log.split_first_chunk::<8>()?;
    let (hash, rest) = rest.split_first_chunk::<32>()?;
    let (body, rest) = rest.split_at_checked(usize::try_from(u64::from_le_bytes(*len)).ok()?)?;
    if blake3::hash(body).as_bytes() != hash {
        return None;
    }
    let mut updates = Vec::new();
    let mut left = body;
    while !left.is_empty() {
        let (len, after) = left.split_first_chunk::<4>()?;
        let (update, after) = after.split_at_checked(usize::try_from(u32::from_le_bytes(*len)).ok()?)?;
        updates.push(update.to_vec());
        left = after;
    }
    Some((updates, rest))
}

/// Writes `part` at `end` of the log at `path`, over whatever a write that failed left there.
fn append(path: &Path, end: u64, part: &[u8]) -> Result<(), NotKept> {
    let write = || {
        let mut file = fs::OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
        file.set_len(end)?;
        file.seek(SeekFrom::Start(end))?;
        file.write_all(part)?;
        file.sync_all()
    };
    write().map_err(|_| NotKept::Io)
}

fn drop_file(path: &Path) {
    let _ = fs::remove_file(path);
}

fn write_links(dir: &Path, links: &Links, used: u64) -> Result<(), NotKept> {
    let revoked: Vec<String> = links.revoked.iter().map(|hash| hex(hash)).collect();
    let links: Vec<Value> = links.open.iter().map(|(hash, grant)| json!({"hash": hex(hash), "grant": grant})).collect();
    let file = serde_json::to_vec(&json!({"version": 1, "used": used, "links": links, "revoked": revoked})).map_err(|_| NotKept::Io)?;
    replace(dir, "links.json", &[&file])
}

/// Reads `path` whole if it holds at most `cap` bytes.
fn read_capped(path: &Path, cap: u64) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > cap {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes).ok()?;
    (u64::try_from(bytes.len()).ok()? <= cap).then_some(bytes)
}

/// Writes `parts` as the file `name` in `dir`, replacing what was there whole.
fn replace(dir: &Path, name: &str, parts: &[&[u8]]) -> Result<(), NotKept> {
    write_new(dir, parts)?.persist(dir.join(name)).map_err(|_| NotKept::Io)?;
    Ok(())
}

/// Writes `parts` to a new file in `dir`, gone again unless it is given a name.
fn write_new(dir: &Path, parts: &[&[u8]]) -> Result<tempfile::NamedTempFile, NotKept> {
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| NotKept::Io)?;
    for part in parts {
        file.write_all(part).map_err(|_| NotKept::Io)?;
    }
    file.as_file().sync_all().map_err(|_| NotKept::Io)?;
    Ok(file)
}

#[cfg(test)]
mod tests;
