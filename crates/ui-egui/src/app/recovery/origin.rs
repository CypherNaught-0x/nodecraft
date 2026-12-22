//! What is recorded beside a recovery journal, live or kept, besides the project file it belongs
//! to (`storage::location_file`):
//!
//! - `<journal>.origin`: what that file held when the session last read or saved it, so a later
//!   session can tell that something has changed it since, and which kept copies the session's
//!   work was recovered from, so saving that work releases them too.
//! - `<copy>.unreadable`: that this copy can't be replayed by this version of NodeCraft, so
//!   launches don't try it again.
//!
//! Records are hints from an untrusted folder: read with a cap, and believed about a file only
//! while its size and time still match.
use crate::app::storage;
use nodecraft_format::FileBaseline;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Generous for a path, a baseline and [`storage::MAX_KEPT`] copies.
const MAX_RECORD_BYTES: u64 = 64 * 1024;

/// One kept copy, as it was. Copies are never changed once made, so a slot used again for other
/// work no longer matches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app) struct KeptCopy {
    name: String,
    bytes: u64,
    /// Since the Unix epoch.
    modified: Option<(u64, u32)>,
}
impl KeptCopy {
    pub(super) fn of(kept: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(kept).ok().filter(std::fs::Metadata::is_file)?;
        Some(Self {
            name: kept.file_name()?.to_str()?.to_owned(),
            bytes: metadata.len(),
            modified: metadata.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map(|at| (at.as_secs(), at.subsec_nanos())),
        })
    }
    /// Where this copy is among the kept ones beside `beside`, if it is still that copy.
    pub(super) fn find(&self, beside: &Path) -> Option<PathBuf> {
        // Only a canonical slot's name reaches the disk, whatever the record says.
        let (journal, slot) = self.name.rsplit_once(".unrecovered-")?;
        let slot = slot.parse::<u32>().ok().filter(|slot| (1..=storage::MAX_KEPT).contains(slot))?;
        let ours = beside.file_name()?.to_str()?;
        if ours.split_once(".unrecovered-").map_or(ours, |(journal, _)| journal) != journal {
            return None;
        }
        let path = beside.with_file_name(format!("{journal}.unrecovered-{slot}"));
        (Self::of(&path).as_ref() == Some(self)).then_some(path)
    }
}

/// What the work in a journal descends from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app) struct Origin {
    /// The project file `baseline` describes: a record left by an interrupted write is never
    /// taken for another file's.
    pub file: Option<PathBuf>,
    pub baseline: Option<FileBaseline>,
    /// Kept copies this work was recovered from, all of which it holds.
    #[serde(default)]
    pub from: Vec<KeptCopy>,
}

fn beside(journal: &Path, extension: &str) -> PathBuf {
    let mut name = journal.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(extension);
    journal.with_file_name(name)
}
fn origin_file(journal: &Path) -> PathBuf {
    beside(journal, ".origin")
}
fn unreadable_file(kept: &Path) -> PathBuf {
    beside(kept, ".unreadable")
}
/// Every record that goes with the copy `kept` when it is removed.
pub(super) fn records(kept: &Path) -> [PathBuf; 3] {
    [storage::location_file(kept), origin_file(kept), unreadable_file(kept)]
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}
/// Written aside, then renamed over, so a record is never half written; `None` removes it.
fn write<T: Serialize>(path: &Path, record: Option<&T>) -> std::io::Result<()> {
    let Some(record) = record else {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    };
    let aside = beside(path, ".new");
    std::fs::write(&aside, serde_json::to_vec(record)?)?;
    std::fs::rename(&aside, path)
}

/// The record beside `journal`; an empty one when there is none or it can't be read.
pub(super) fn recorded(journal: &Path) -> Origin {
    let mut origin: Origin = read(&origin_file(journal)).unwrap_or_default();
    origin.from.truncate(storage::MAX_KEPT as usize);
    origin
}
pub(super) fn record(journal: &Path, origin: &Origin) -> std::io::Result<()> {
    write(&origin_file(journal), (*origin != Origin::default()).then_some(origin))
}
/// Gives the copy `kept` the records of the journal it was made from, and none left there by an
/// earlier use of the slot.
pub(in crate::app) fn carry(journal: &Path, kept: &Path) {
    let carried = storage::record_location(kept, storage::recorded_location(journal).as_deref())
        .and_then(|()| record(kept, &recorded(journal)))
        .and_then(|()| write::<Unreadable>(&unreadable_file(kept), None));
    if let Err(error) = carried {
        // Without them the work is recovered untitled, which replaces nothing.
        log::warn!("the kept journal's records weren't written: {error}");
    }
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Unreadable {
    /// A newer version may read what this one can't.
    version: String,
    copy: KeptCopy,
}
impl Unreadable {
    fn of(kept: &Path) -> Option<Self> {
        Some(Self { version: env!("CARGO_PKG_VERSION").to_owned(), copy: KeptCopy::of(kept)? })
    }
}
/// Records that `kept` can't be replayed. Only for a replay that proved it, never for one that
/// was cancelled or couldn't read the disk.
pub(super) fn mark_unreadable(kept: &Path) {
    let Some(mark) = Unreadable::of(kept) else { return };
    if let Err(error) = write(&unreadable_file(kept), Some(&mark)) {
        log::warn!("recovery: an unreadable copy wasn't marked, so it is looked at again next time: {error}");
    }
}
/// The kept copies worth replaying: all but those this version already found unreadable, which
/// keep their slots.
pub(in crate::app) fn offerable(recovery: &Path) -> Vec<PathBuf> {
    let mut copies = storage::kept_journals(recovery);
    copies.retain(|kept| {
        let mark: Option<Unreadable> = read(&unreadable_file(kept));
        mark.is_none() || mark != Unreadable::of(kept)
    });
    copies
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nodecraft-origin-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_copy_is_found_only_while_it_is_the_same_one() {
        let dir = Scratch::new("copy");
        let journal = dir.0.join("session.journal");
        let first = dir.0.join("session.journal.unrecovered-1");
        std::fs::write(&first, b"work").unwrap();
        let copy = KeptCopy::of(&first).unwrap();
        assert_eq!(copy.find(&journal), Some(first.clone()));
        assert_eq!(copy.find(&dir.0.join("session.journal.unrecovered-2")), Some(first.clone()), "from another copy's record too");
        assert_eq!(copy.find(&dir.0.join("other.journal")), None);
        std::fs::remove_file(&first).unwrap();
        assert_eq!(copy.find(&journal), None);
        std::fs::write(&first, b"other work").unwrap();
        assert_eq!(copy.find(&journal), None, "the slot holds other work now");
        for name in ["session.journal", "../session.journal.unrecovered-1", "session.journal.unrecovered-0", "session.journal.unrecovered-100", ""] {
            assert_eq!(KeptCopy { name: name.into(), ..copy.clone() }.find(&journal), None, "{name}");
        }
    }

    #[test]
    fn records_are_capped_carried_and_cleared() {
        let dir = Scratch::new("records");
        let (journal, kept) = (dir.0.join("session.journal"), dir.0.join("session.journal.unrecovered-1"));
        std::fs::write(&kept, b"work").unwrap();
        let origin = Origin { file: Some(dir.0.join("a.ncraft")), baseline: None, from: vec![KeptCopy::of(&kept).unwrap()] };
        record(&journal, &origin).unwrap();
        assert_eq!(recorded(&journal), origin);
        mark_unreadable(&kept);
        assert!(offerable(&journal).is_empty());
        carry(&journal, &kept);
        assert_eq!(recorded(&kept), origin);
        assert_eq!(offerable(&journal), std::slice::from_ref(&kept), "a slot used again isn't marked");
        record(&journal, &Origin::default()).unwrap();
        assert!(!origin_file(&journal).exists());
        carry(&journal, &kept);
        assert_eq!(recorded(&kept), Origin::default(), "nothing stale stays");
        for bad in [b"not json".to_vec(), vec![b' '; MAX_RECORD_BYTES as usize + 1]] {
            std::fs::write(origin_file(&journal), bad).unwrap();
            assert_eq!(recorded(&journal), Origin::default());
        }
    }

    #[test]
    fn a_mark_from_another_version_or_of_other_bytes_is_not_believed() {
        let dir = Scratch::new("mark");
        let (journal, kept) = (dir.0.join("session.journal"), dir.0.join("session.journal.unrecovered-1"));
        std::fs::write(&kept, b"garbage").unwrap();
        mark_unreadable(&kept);
        assert!(offerable(&journal).is_empty());
        let older = Unreadable { version: "0.0.0".into(), copy: KeptCopy::of(&kept).unwrap() };
        write(&unreadable_file(&kept), Some(&older)).unwrap();
        assert_eq!(offerable(&journal), std::slice::from_ref(&kept), "an update tries it again");
        mark_unreadable(&kept);
        std::fs::write(&kept, b"other garbage").unwrap();
        assert_eq!(offerable(&journal), [kept]);
    }
}
