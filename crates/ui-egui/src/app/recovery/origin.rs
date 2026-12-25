//! What is recorded beside a recovery journal, live or kept, besides the project file it belongs
//! to (`storage::location_file`):
//!
//! - `<journal>.origin`: what that file held when the session last read or saved it, so a later
//!   session can tell that something has changed it since, and which kept copies the session's
//!   work was recovered from, so saving that work releases them too.
//! - `<copy>.unreadable`: that this copy can't be replayed by this version of NodeCraft, or not to
//!   its end and what could be is saved, so launches don't try it again.
//!
//! Records are hints from an untrusted folder: read with a cap, believed about a journal only when
//! they name its checkpoint, and about a file only while its size and time still match.
use crate::app::storage;
use nodecraft_format::FileBaseline;
use nodecraft_types::Blake3;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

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
    /// It held a change that couldn't be read, so it isn't removed with the work saved from it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    partial: bool,
}
impl KeptCopy {
    pub(super) fn of(kept: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(kept).ok().filter(std::fs::Metadata::is_file)?;
        Some(Self {
            name: kept.file_name()?.to_str()?.to_owned(),
            bytes: metadata.len(),
            modified: metadata.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map(|at| (at.as_secs(), at.subsec_nanos())),
            partial: false,
        })
    }
    pub(super) fn partial(self, partial: bool) -> Self {
        Self { partial, ..self }
    }
    pub(super) fn is_partial(&self) -> bool {
        self.partial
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
        (Self::of(&path)? == Self { partial: false, ..self.clone() }).then_some(path)
    }
}

/// What the work in a journal descends from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app) struct Origin {
    /// The checkpoint of the journal this is about ([`Recovered::checkpoint`]). A write that failed
    /// or was interrupted leaves the record of an earlier project beside the journal of this one;
    /// nothing in it is believed then.
    ///
    /// [`Recovered::checkpoint`]: nodecraft_format::journal::Recovered::checkpoint
    #[serde(default)]
    pub checkpoint: Option<Blake3>,
    /// The project file the session had open; none for an untitled project.
    pub file: Option<PathBuf>,
    /// What that file held.
    pub baseline: Option<FileBaseline>,
    /// Kept copies this work was recovered from, all of which it holds.
    #[serde(default)]
    pub from: Vec<KeptCopy>,
}
impl Origin {
    /// Whether this was recorded for the journal that replayed from `checkpoint`.
    pub(super) fn is_of(&self, checkpoint: Option<Blake3>) -> bool {
        checkpoint.is_some() && self.checkpoint == checkpoint
    }
}

/// Keeps the records beside the live journal up to date. One that couldn't be written is tried
/// again while it is still wanted: until it is written, a crash leaves the work untitled.
#[derive(Default)]
pub(in crate::app) struct Recording(Option<Attempt>);
struct Attempt {
    origin: Origin,
    /// When to try again and how long that waited; none once written.
    retry: Option<(Instant, Duration)>,
}
impl Recording {
    const FIRST_RETRY: Duration = Duration::from_secs(1);
    const LAST_RETRY: Duration = Duration::from_secs(60);

    /// Records what the work in `journal` descends from, unless it already is; when it couldn't
    /// be, how long until the next try.
    pub(super) fn keep(
        &mut self,
        journal: &Path,
        checkpoint: Option<Blake3>,
        file: Option<&Path>,
        baseline: Option<&FileBaseline>,
        from: &[KeptCopy],
        now: Instant,
    ) -> Option<Duration> {
        let same = self.0.as_ref().filter(|Attempt { origin, .. }| {
            origin.checkpoint == checkpoint && origin.file.as_deref() == file && origin.baseline.as_ref() == baseline && origin.from == from
        });
        let wait = match same.map(|attempt| attempt.retry) {
            Some(None) => return None,
            Some(Some((at, waited))) => {
                let left = at.saturating_duration_since(now);
                if !left.is_zero() {
                    return Some(left);
                }
                waited.saturating_mul(2).min(Self::LAST_RETRY)
            }
            None => Self::FIRST_RETRY,
        };
        let origin = Origin { checkpoint, file: file.map(Path::to_path_buf), baseline: baseline.cloned(), from: from.to_vec() };
        let failed = record(journal, &origin).err();
        if let Some(error) = &failed {
            log::warn!("recovery: the open project file wasn't recorded; trying again: {error}");
        }
        self.0 = Some(Attempt { origin, retry: failed.as_ref().map(|_| (now.checked_add(wait).unwrap_or(now), wait)) });
        failed.map(|_| wait)
    }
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
/// Every record there may be beside `kept`.
#[cfg(test)]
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

/// The record beside `journal`: none in a folder from before there were any, or for an untitled
/// project, and an empty one, which is no journal's, when it can't be read.
pub(super) fn recorded(journal: &Path) -> Option<Origin> {
    let file = origin_file(journal);
    if matches!(std::fs::symlink_metadata(&file), Err(error) if error.kind() == std::io::ErrorKind::NotFound) {
        return None;
    }
    let mut origin: Origin = read(&file).unwrap_or_default();
    origin.from.truncate(storage::MAX_KEPT as usize);
    Some(origin)
}
/// What the work in `kept`, which replayed from `checkpoint`, descends from, and whether that isn't
/// known because the record there is another journal's: neither its file nor the copies it names are
/// this work's then.
pub(super) fn belonging(kept: &Path, checkpoint: Option<Blake3>) -> (Origin, bool) {
    match recorded(kept) {
        Some(origin) if origin.is_of(checkpoint) => (origin, false),
        Some(_) => (Origin::default(), true),
        // From before there were any: the location is all there is.
        None => (Origin { file: storage::recorded_location(kept), ..Default::default() }, false),
    }
}
pub(super) fn record(journal: &Path, origin: &Origin) -> std::io::Result<()> {
    let nothing = origin.file.is_none() && origin.from.is_empty();
    write_records(journal, (!nothing).then_some(origin), origin.file.as_deref())
}
/// Writes both records so that whichever step fails, what is left can't vouch for the wrong file:
/// `.location` can't name its journal and is believed only without an `.origin`, so it goes when a
/// step fails. An `.origin` from before goes too: it names a journal by its content, which another
/// project file with the same bytes shares.
fn write_records(journal: &Path, origin: Option<&Origin>, location: Option<&Path>) -> std::io::Result<()> {
    let file = origin_file(journal);
    let mut current = false;
    let written = match origin {
        Some(_) => write(&file, origin).inspect(|()| current = true).and_then(|()| storage::record_location(journal, location)),
        None => storage::record_location(journal, location).and_then(|()| write::<Origin>(&file, None)),
    };
    if written.is_err() {
        let _ = storage::record_location(journal, None);
        if !current {
            // Left empty, or emptied if it can't be removed: no journal's, so the question says that
            // the file isn't known rather than that there never was one.
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::File::create(&file);
        }
    }
    written
}
/// Gives the copy `kept` the records of the journal it was made from, and none left there by an
/// earlier use of the slot.
pub(in crate::app) fn carry(journal: &Path, kept: &Path) {
    let carried = write_records(kept, recorded(journal).as_ref(), storage::recorded_location(journal).as_deref())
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
/// Records that `kept` can't be replayed (further than what is already saved). Only for a replay that proved it, never for one that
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
        let checkpoint = Some(Blake3::from_bytes([1; 32]));
        let origin = Origin { checkpoint, file: Some(dir.0.join("a.ncraft")), baseline: None, from: vec![KeptCopy::of(&kept).unwrap()] };
        record(&journal, &origin).unwrap();
        assert_eq!(recorded(&journal).as_ref(), Some(&origin));
        assert!(origin.is_of(checkpoint) && !origin.is_of(Some(Blake3::from_bytes([2; 32]))) && !origin.is_of(None));
        mark_unreadable(&kept);
        assert!(offerable(&journal).is_empty());
        carry(&journal, &kept);
        assert_eq!(recorded(&kept).as_ref(), Some(&origin));
        assert_eq!(offerable(&journal), std::slice::from_ref(&kept), "a slot used again isn't marked");
        record(&journal, &Origin::default()).unwrap();
        assert!(!origin_file(&journal).exists());
        carry(&journal, &kept);
        assert_eq!(recorded(&kept), None, "nothing stale stays");
        for bad in [b"not json".to_vec(), vec![b' '; MAX_RECORD_BYTES as usize + 1]] {
            std::fs::write(origin_file(&journal), bad).unwrap();
            assert_eq!(recorded(&journal), Some(Origin::default()));
            assert!(!Origin::default().is_of(None), "no journal's");
        }
    }

    /// A step that fails leaves nothing that vouches for the earlier project's file, and is tried
    /// again, less and less often, until it works.
    #[test]
    fn a_failed_write_is_tried_again_and_leaves_no_file_behind() {
        for blocked in [".origin.new", ".location.new"] {
            let dir = Scratch::new(&format!("retry{blocked}"));
            let journal = dir.0.join("session.journal");
            let (a, b) = (dir.0.join("a.ncraft"), dir.0.join("b.ncraft"));
            let (first, second) = (Some(Blake3::from_bytes([1; 32])), Some(Blake3::from_bytes([2; 32])));
            let mut recording = Recording::default();
            let start = Instant::now();
            let at = |seconds| start + Duration::from_secs(seconds);
            assert_eq!(recording.keep(&journal, first, Some(&a), None, &[], start), None);
            std::fs::create_dir(beside(&journal, blocked)).unwrap();
            let mut keep = |now| recording.keep(&journal, second, Some(&b), None, &[], now);
            assert_eq!(keep(start), Some(Duration::from_secs(1)));
            assert_eq!(storage::recorded_location(&journal), None, "not a's any more");
            assert!(recorded(&journal).is_none_or(|origin| !origin.is_of(second) || origin.file.as_ref() == Some(&b)));
            assert_eq!(keep(start), Some(Duration::from_secs(1)), "not on every frame");
            assert_eq!(keep(at(1)), Some(Duration::from_secs(2)));
            std::fs::remove_dir(beside(&journal, blocked)).unwrap();
            assert_eq!(keep(at(2)), Some(Duration::from_secs(1)));
            assert_eq!(keep(at(3)), None);
            let origin = recorded(&journal).unwrap();
            assert!(origin.is_of(second) && origin.file.as_ref() == Some(&b));
            assert_eq!(storage::recorded_location(&journal), Some(b));
        }
    }

    /// Two project files with the same bytes have the same checkpoint, so only removing the earlier
    /// one's record keeps it from being believed.
    #[test]
    fn a_failed_write_leaves_no_record_that_vouches_for_an_identical_file() {
        let dir = Scratch::new("identical");
        let journal = dir.0.join("session.journal");
        let (a, b) = (dir.0.join("a.ncraft"), dir.0.join("b.ncraft"));
        let checkpoint = Some(Blake3::from_bytes([1; 32]));
        let mut recording = Recording::default();
        let now = Instant::now();
        assert_eq!(recording.keep(&journal, checkpoint, Some(&a), None, &[], now), None);
        std::fs::create_dir(beside(&journal, ".origin.new")).unwrap();
        assert!(recording.keep(&journal, checkpoint, Some(&b), None, &[], now).is_some());
        assert_eq!(recorded(&journal), Some(Origin::default()), "unknown, neither a's nor never saved");
        assert_eq!(storage::recorded_location(&journal), None);
        std::fs::remove_dir(beside(&journal, ".origin.new")).unwrap();
        assert_eq!(recording.keep(&journal, checkpoint, Some(&b), None, &[], now + Duration::from_secs(1)), None);
        assert_eq!(recorded(&journal).unwrap().file, Some(b));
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
