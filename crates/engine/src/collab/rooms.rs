//! Where the app keeps, per project, the room it was last shared in, so it can be shared again
//! there after a restart: [`Rooms`].
//!
//! Outside the project file, which goes to other people. Each project has two files in the
//! folder: `<project>.json` says which relay, when, and the share links by hash; `<project>.room`
//! holds what the session and the room agreed on ([`Agreed`]) when the project was last saved.
//! The first also says which file that was, by a hash of its bytes: only from that file, or one
//! saved from it since, is what differs from the agreement a change made here. In a recovered
//! project, an older copy or one saved elsewhere it may be what others did, which going back
//! would undo; [`KeptRoom::goes_on`] tells them apart.
//!
//! Neither holds the room id, which lets anyone in as the owner: the host keeps that in the
//! keychain, and both files only name it by a hash, so one left over from another room is never
//! taken for this one's.
//!
//! What is read back is checked: sizes first, then a hash over the whole.
use std::fs::{self, File};
use std::io::{ErrorKind as Io, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nodecraft_sync::{Agreed, RoomId};
use nodecraft_types::{Blake3, Error, ErrorKind, ProjectId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::links::{Links, hex, unhex};
use super::relay_address;

/// The most projects whose room is kept; past it, the one shared longest ago goes.
const MAX_KEPT: usize = 64;
/// The most files looked at in the folder.
const MAX_LISTED: usize = 4096;
/// The most bytes the settings of a room take: its links and then some.
const MAX_ABOUT_BYTES: u64 = 1 << 20;
/// The most bytes kept of one shared project, as much as a relay keeps of one twice over.
const MAX_ROOM_BYTES: u64 = 1 << 30;
const MAGIC: &[u8; 8] = b"NCROOM1\n";
/// What a room file starts with: [`MAGIC`], a hash of all that follows, the room by its hash, and
/// how long the document is.
const HEAD: usize = 8 + 32 + 32 + 8;
const VERSION: u32 = 1;

/// Said of a project whose room is kept, when what is open isn't the file last saved with it.
pub const NOT_FROM_HERE: &str = "this isn't the file last saved with the room, but a recovered project or another copy of it, and going back from here could undo what others did; open the file you last saved to go back, or share this one in a new room";

/// The folder the rooms are kept in.
#[derive(Clone, Debug)]
pub struct Rooms {
    dir: PathBuf,
    /// Held while a project's settings are read and written again: more than one thread does.
    writing: Arc<Mutex<()>>,
}

/// A room a project can be shared in again, for the person to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptRoom {
    pub relay: String,
    /// When it was last shared, in seconds since 1970.
    pub shared: u64,
    /// The file asked about is the one last saved with the room, so it can be shared there again.
    pub goes_on: bool,
}

#[derive(Serialize, Deserialize)]
struct About {
    version: u32,
    relay: String,
    room: String,
    shared: u64,
    links: Value,
    #[serde(default)]
    saved: Option<Saved>,
}

/// Which file goes on from what was agreed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    /// The agreement, by the hash its file starts with: one written since, or before, isn't it.
    agreed: Blake3,
    /// The project file ([`crate::Session::saved_file`]).
    file: Blake3,
}

/// How the file holding what was agreed starts.
struct Head {
    agreed: Blake3,
    /// The room, by its hash.
    room: [u8; 32],
}

impl Rooms {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, writing: Arc::default() }
    }

    fn write(&self) -> MutexGuard<'_, ()> {
        // Nothing is left half done by one that panicked: each file is replaced whole.
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps that `project` is shared in `room` on `relay` at `now` (seconds since 1970), with
    /// its share links as [`Links::kept`] gives them. What was agreed in another room goes.
    /// Returns the projects let go to make room, whose room ids the host may forget too.
    pub fn keep(&self, project: ProjectId, room: &RoomId, relay: &str, links: &Value, now: u64) -> Result<Vec<ProjectId>, Error> {
        self.make_dir()?;
        let _writing = self.write();
        let name = hex(&name(room));
        let before = self.about(project).filter(|about| about.room == name);
        if before.is_none() {
            remove(&self.room_file(project))?;
        }
        let saved = before.and_then(|about| about.saved);
        self.write_about(project, &About { version: VERSION, relay: relay.to_owned(), room: name, shared: now, links: links.clone(), saved })?;
        Ok(self.make_room(project))
    }

    /// Keeps what the session and `room` agreed on when `project` was saved as `file`
    /// ([`crate::Session::saved_file`]). The room itself is kept first ([`Self::keep`]).
    pub fn agree(&self, project: ProjectId, room: &RoomId, agreed: &Agreed, file: Blake3) -> Result<(), Error> {
        self.make_dir()?;
        let _writing = self.write();
        let about = self.about(project).filter(|about| about.room == hex(&name(room))).ok_or_else(unwritable)?;
        let len = u64::try_from(agreed.document.len()).unwrap_or(u64::MAX);
        let whole = len.saturating_add(u64::try_from(agreed.project.len()).unwrap_or(u64::MAX));
        if whole > MAX_ROOM_BYTES {
            return Err(Error::new(ErrorKind::Overflow, "the shared project is too large to keep for the next time"));
        }
        let (name, len) = (name(room), len.to_le_bytes());
        let mut hash = blake3::Hasher::new();
        for part in [&name[..], &len, &agreed.document, &agreed.project] {
            hash.update(part);
        }
        let hash = hash.finalize();
        private()
            .atomic_write_with(&self.room_file(project), |file| {
                for part in [&MAGIC[..], hash.as_bytes(), &name, &len, &agreed.document, &agreed.project] {
                    file.write_all(part)?;
                }
                Ok(())
            })
            .map_err(|_| unwritable())?;
        // Cut off before this, the file isn't the one named here, and nothing goes on from it.
        self.write_about(project, &About { saved: Some(Saved { agreed: Blake3::from_bytes(*hash.as_bytes()), file }), ..about })
    }

    /// `project`, last saved with its room as `before`, was saved again as `file` with only
    /// changes made here since: that file goes on from what was agreed now. Nothing changes if
    /// `before` isn't the file that did.
    pub fn saved_again(&self, project: ProjectId, before: Blake3, file: Blake3) -> Result<(), Error> {
        let _writing = self.write();
        let Some(about) = self.about(project) else { return Ok(()) };
        let Some(saved) = about.saved.filter(|saved| saved.file == before) else { return Ok(()) };
        self.write_about(project, &About { saved: Some(Saved { file, ..saved }), ..about })
    }

    /// The room `project` was last shared in, if what was agreed there is kept, and whether
    /// `file`, as it was opened or last saved ([`crate::Session::saved_file`]), goes on from it.
    pub fn find(&self, project: ProjectId, file: Option<Blake3>) -> Option<KeptRoom> {
        let about = self.about(project)?;
        let head = self.head(project).filter(|head| Some(head.room) == unhex(&about.room))?;
        let goes_on = file.is_some_and(|file| about.saved == Some(Saved { agreed: head.agreed, file }));
        Some(KeptRoom { relay: about.relay, shared: about.shared, goes_on })
    }

    /// What is kept of `project` in `room`: its links, and what was agreed. Refused unless `file`
    /// goes on from that ([`Self::find`]).
    pub fn load(&self, project: ProjectId, room: &RoomId, file: Option<Blake3>) -> Result<(Links, Agreed), Error> {
        let gone = || Error::new(ErrorKind::NotFound, "nothing is kept of the room this project was shared in; share it in a new room");
        let broken = || Error::new(ErrorKind::InvalidInput, "what was kept of the shared project is damaged; share it in a new room");
        let about = self.about(project).ok_or_else(gone)?;
        let name = name(room);
        if unhex(&about.room) != Some(name) {
            return Err(gone());
        }
        let bytes = read(&self.room_file(project), MAX_ROOM_BYTES.saturating_add(HEAD as u64)).ok_or_else(gone)?;
        let (head, rest) = bytes.split_at_checked(HEAD).ok_or_else(broken)?;
        let (magic, head) = head.split_at_checked(8).ok_or_else(broken)?;
        let (hash, signed) = head.split_at_checked(32).ok_or_else(broken)?;
        let (kept_in, len) = signed.split_at_checked(32).ok_or_else(broken)?;
        let mut whole = blake3::Hasher::new();
        whole.update(signed).update(rest);
        if magic != MAGIC || whole.finalize().as_bytes() != hash {
            return Err(broken());
        }
        if kept_in != name {
            return Err(gone());
        }
        let hash = <[u8; 32]>::try_from(hash).map(Blake3::from_bytes).map_err(|_| broken())?;
        if file.is_none_or(|file| about.saved != Some(Saved { agreed: hash, file })) {
            return Err(Error::new(ErrorKind::Conflict, NOT_FROM_HERE));
        }
        let len = <[u8; 8]>::try_from(len).ok().and_then(|len| usize::try_from(u64::from_le_bytes(len)).ok()).ok_or_else(broken)?;
        let (document, project) = rest.split_at_checked(len).ok_or_else(broken)?;
        Ok((Links::restore(&about.links)?, Agreed { document: document.to_vec(), project: project.to_vec() }))
    }

    /// The share links kept of `project` in `room`, and when, in seconds since 1970: another window
    /// on this computer may have changed or revoked some since this one stopped sharing.
    pub fn links(&self, project: ProjectId, room: &RoomId) -> Option<(Links, u64)> {
        let about = self.about(project).filter(|about| unhex(&about.room) == Some(name(room)))?;
        Some((Links::restore(&about.links).ok()?, about.shared))
    }

    /// Forgets the room of `project`.
    pub fn forget(&self, project: ProjectId) -> Result<(), Error> {
        let _writing = self.write();
        self.remove_files(project)
    }

    fn remove_files(&self, project: ProjectId) -> Result<(), Error> {
        remove(&self.about_file(project))?;
        remove(&self.room_file(project))
    }

    fn about(&self, project: ProjectId) -> Option<About> {
        let about: About = serde_json::from_slice(&read(&self.about_file(project), MAX_ABOUT_BYTES)?).ok()?;
        (about.version == VERSION && relay_address(&about.relay).is_ok()).then_some(about)
    }

    fn write_about(&self, project: ProjectId, about: &About) -> Result<(), Error> {
        let about = serde_json::to_vec(about).map_err(|_| unwritable())?;
        private().atomic_write(&self.about_file(project), &about).map_err(|_| unwritable())
    }

    /// How the file with what was agreed for `project` starts.
    fn head(&self, project: ProjectId) -> Option<Head> {
        let mut head = [0u8; HEAD];
        File::open(self.room_file(project)).ok()?.read_exact(&mut head).ok()?;
        let (agreed, rest) = head.strip_prefix(MAGIC)?.split_first_chunk::<32>()?;
        Some(Head { agreed: Blake3::from_bytes(*agreed), room: *rest.first_chunk::<32>()? })
    }

    /// Lets the projects shared longest ago go until at most [`MAX_KEPT`] are kept, never `keep`.
    fn make_room(&self, keep: ProjectId) -> Vec<ProjectId> {
        let Ok(files) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut kept: Vec<_> = files
            .flatten()
            .take(MAX_LISTED)
            .filter_map(|file| {
                let path = file.path();
                let id: ProjectId = path.file_stem()?.to_str()?.parse().ok()?;
                (path.extension()? == "json").then_some((file.metadata().ok()?.modified().ok()?, id))
            })
            .filter(|(_, id)| *id != keep)
            .collect();
        kept.sort_unstable();
        let over = kept.len().saturating_add(1).saturating_sub(MAX_KEPT);
        kept.into_iter().take(over).map(|(_, id)| id).filter(|id| self.remove_files(*id).is_ok()).collect()
    }

    fn make_dir(&self) -> Result<(), Error> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&self.dir).map_err(|_| unwritable())
    }

    fn about_file(&self, project: ProjectId) -> PathBuf {
        self.dir.join(format!("{project}.json"))
    }

    fn room_file(&self, project: ProjectId) -> PathBuf {
        self.dir.join(format!("{project}.room"))
    }
}

/// What a room is known by here: a hash of its id, as the id itself lets anyone in.
fn name(room: &RoomId) -> [u8; 32] {
    blake3::derive_key("nodecraft kept shared room 2026-12-22", room.as_str().as_bytes())
}

/// How the files here are written: for this account alone.
fn private() -> craft_atomic::WriteOptions {
    craft_atomic::WriteOptions::default().with_new_file_permissions(craft_atomic::NewFilePermissions::Private)
}

/// The file at `path` whole, if it is there and at most `max` bytes.
fn read(path: &Path, max: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(max.saturating_add(1)).read_to_end(&mut bytes).ok()?;
    (u64::try_from(bytes.len()).ok()? <= max).then_some(bytes)
}

fn remove(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != Io::NotFound => Err(Error::new(ErrorKind::Internal, "an older shared room can't be forgotten")),
        _ => Ok(()),
    }
}

fn unwritable() -> Error {
    Error::new(ErrorKind::Internal, "the room this project is shared in can't be kept for the next time (is the disk full?)")
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_graph::Project;
    use nodecraft_sync::Mirror;
    use serde_json::json;

    fn agreed(id: ProjectId) -> Agreed {
        Mirror::share(&Project::new(id, "Kept").unwrap()).unwrap().0.agreed().unwrap().unwrap()
    }

    fn id(n: u8) -> ProjectId {
        ProjectId::from_bytes([n; 16])
    }

    fn room(n: u8) -> RoomId {
        RoomId::from_bytes([n; 32])
    }

    fn links() -> Value {
        json!({"links": [{"id": "ab".repeat(32), "role": "view", "name": "Bo", "expires": null}], "revoked": ["cd".repeat(32)]})
    }

    /// The file a project was saved as.
    fn file(n: u8) -> Blake3 {
        Blake3::from_bytes([n; 32])
    }

    #[test]
    fn a_kept_room_comes_back_with_its_links_and_never_names_the_room_id() {
        let dir = tempfile::tempdir().unwrap();
        let rooms = Rooms::new(dir.path().join("rooms"));
        assert_eq!(rooms.find(id(1), Some(file(1))), None);
        rooms.keep(id(1), &room(7), "wss://relay.example", &links(), 100).unwrap();
        assert_eq!(rooms.find(id(1), Some(file(1))), None, "nothing to go on from before the project was saved");
        rooms.agree(id(1), &room(7), &agreed(id(1)), file(1)).unwrap();
        assert_eq!(rooms.find(id(1), Some(file(1))), Some(KeptRoom { relay: "wss://relay.example".into(), shared: 100, goes_on: true }));
        assert!(rooms.links(id(1), &room(7)).is_some_and(|(kept, at)| kept.kept() == links() && at == 100));
        assert!(rooms.links(id(1), &room(8)).is_none() && rooms.links(id(2), &room(7)).is_none(), "of another room, or project");
        let (kept, back) = rooms.load(id(1), &room(7), Some(file(1))).unwrap();
        assert_eq!(kept.kept(), links());
        assert_eq!(back, agreed_as(&back, id(1)));
        for file in fs::read_dir(dir.path().join("rooms")).unwrap().flatten() {
            let bytes = fs::read(file.path()).unwrap();
            assert!(!bytes.windows(64).any(|part| part == room(7).as_str().as_bytes()), "the room id is written to {:?}", file.path());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0, "others can read {:?}", file.path());
            }
        }
        // Links that change later are kept without what was agreed being written again.
        rooms.keep(id(1), &room(7), "wss://relay.example", &json!({"links": [], "revoked": []}), 200).unwrap();
        let found = rooms.find(id(1), Some(file(1))).unwrap();
        assert!(found.shared == 200 && found.goes_on);
        rooms.forget(id(1)).unwrap();
        assert_eq!(rooms.find(id(1), Some(file(1))), None);
    }

    /// Only the file last saved goes on from what was agreed: not a recovered project, nor an
    /// older copy, nor a newer file whose agreement was never written.
    #[test]
    fn only_the_file_last_saved_goes_on_from_what_was_agreed() {
        let dir = tempfile::tempdir().unwrap();
        let rooms = Rooms::new(dir.path().to_owned());
        let goes_on = |file| rooms.find(id(1), file).unwrap().goes_on;
        let refused = |file| rooms.load(id(1), &room(7), file).err().map(|e| (e.kind, e.message));
        let not_from_here = Some((ErrorKind::Conflict, NOT_FROM_HERE.to_owned()));
        assert_eq!(rooms.agree(id(1), &room(7), &agreed(id(1)), file(1)).unwrap_err().kind, ErrorKind::Internal, "no room is kept");
        rooms.keep(id(1), &room(7), "wss://relay.example", &links(), 100).unwrap();
        rooms.agree(id(1), &room(7), &agreed(id(1)), file(1)).unwrap();
        for other in [None, Some(file(2))] {
            assert!(!goes_on(other));
            assert_eq!(refused(other), not_from_here);
        }
        // Saved again without sharing: the new file goes on, the one before it no longer.
        rooms.saved_again(id(1), file(1), file(2)).unwrap();
        assert!(goes_on(Some(file(2))) && !goes_on(Some(file(1))));
        assert_eq!((refused(Some(file(2))), refused(Some(file(1)))), (None, not_from_here.clone()));
        // Another copy, saved, takes nothing over.
        rooms.saved_again(id(1), file(1), file(3)).unwrap();
        assert!(goes_on(Some(file(2))) && !goes_on(Some(file(3))));
        // Stopped after the agreement was written and before which file goes on from it was.
        let about = fs::read(rooms.about_file(id(1))).unwrap();
        let newer = Mirror::share(&Project::new(id(1), "Newer").unwrap()).unwrap().0.agreed().unwrap().unwrap();
        rooms.agree(id(1), &room(7), &newer, file(4)).unwrap();
        fs::write(rooms.about_file(id(1)), about).unwrap();
        assert!(!goes_on(Some(file(2))) && !goes_on(Some(file(4))));
        assert_eq!(refused(Some(file(2))), not_from_here);
    }

    /// `agreed` if it resumes as project `id`: two copies of one document needn't be the same
    /// bytes.
    fn agreed_as(agreed: &Agreed, id: ProjectId) -> Agreed {
        assert_eq!(Mirror::resume(agreed).unwrap().project_id().unwrap(), Some(id));
        agreed.clone()
    }

    #[test]
    fn a_new_room_takes_the_old_ones_place_and_a_damaged_one_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let rooms = Rooms::new(dir.path().to_owned());
        rooms.keep(id(1), &room(7), "wss://relay.example", &links(), 100).unwrap();
        rooms.agree(id(1), &room(7), &agreed(id(1)), file(1)).unwrap();
        rooms.keep(id(1), &room(8), "wss://relay.example", &links(), 200).unwrap();
        assert_eq!(rooms.find(id(1), Some(file(1))), None, "what was agreed in the old room isn't the new one's");
        assert_eq!(rooms.load(id(1), &room(7), Some(file(1))).err().unwrap().kind, ErrorKind::NotFound);
        rooms.agree(id(1), &room(8), &agreed(id(1)), file(1)).unwrap();
        let path = rooms.room_file(id(1));
        let whole = fs::read(&path).unwrap();
        for cut in [0, 5, HEAD - 1, HEAD, whole.len() - 1] {
            fs::write(&path, &whole[..cut]).unwrap();
            assert!(rooms.load(id(1), &room(8), Some(file(1))).is_err(), "cut at {cut}");
        }
        let mut flipped = whole.clone();
        *flipped.last_mut().unwrap() ^= 1;
        fs::write(&path, flipped).unwrap();
        assert_eq!(rooms.load(id(1), &room(8), Some(file(1))).err().unwrap().kind, ErrorKind::InvalidInput);
        fs::write(rooms.about_file(id(1)), b"{}").unwrap();
        assert_eq!(rooms.find(id(1), Some(file(1))), None);
    }

    #[test]
    fn the_projects_shared_longest_ago_go_first() {
        let dir = tempfile::tempdir().unwrap();
        let rooms = Rooms::new(dir.path().to_owned());
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000);
        for n in 0..MAX_KEPT as u8 {
            assert!(rooms.keep(id(n), &room(n), "wss://relay.example", &links(), 1).unwrap().is_empty());
            let file = File::options().write(true).open(rooms.about_file(id(n))).unwrap();
            file.set_modified(old + std::time::Duration::from_secs(u64::from(n))).unwrap();
        }
        assert_eq!(rooms.keep(id(200), &room(1), "wss://relay.example", &links(), 1).unwrap(), vec![id(0)]);
        assert!(rooms.about(id(0)).is_none() && rooms.about(id(1)).is_some() && rooms.about(id(200)).is_some());
    }
}
