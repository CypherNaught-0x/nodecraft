//! Earlier saves of a project file (documents-i1): before a save replaces the file, what it held
//! goes into a folder of its own beside the app's recovery journal, so a save over the wrong
//! work can be taken back. A hard link costs nothing until the file is replaced, and then the
//! room the old file took; a file on another drive is copied, up to [`Limits::copy`].
//!
//! Each entry's name says what it is, `<saved ms>-<cards>-<canvases>.ncraft`, so the list needs
//! no index that could disagree with the folder. Keeping one is a convenience: nothing here
//! ever fails a save.
use super::*;
use crate::EarlierSave;
use serde::{Deserialize, de::IgnoredAny};
use std::collections::BTreeMap;
use std::time::UNIX_EPOCH;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const SUFFIX: &str = ".ncraft";

/// How much is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The newest saves of each project, whatever their age.
    pub newest: usize,
    /// Of the older ones, the last of each day, for this many days.
    pub days: usize,
    /// The bytes one project's earlier saves may take.
    pub project: u64,
    /// The bytes all of them may take.
    pub all: u64,
    /// The largest file worth copying where it can't be linked.
    pub copy: u64,
    /// Nothing is kept when the drive has less room than this left.
    pub free: u64,
}

impl Default for Limits {
    fn default() -> Self {
        const GIB: u64 = 1 << 30;
        Self { newest: 10, days: 30, project: 5 * GIB, all: 20 * GIB, copy: GIB / 2, free: 2 * GIB }
    }
}

/// Where earlier saves are kept.
#[derive(Clone, Debug)]
pub(super) struct Earlier {
    root: PathBuf,
    limits: Limits,
    held: Option<Held>,
}

/// An entry somebody is about to open, which the save on the way there must not let go.
#[derive(Clone, Debug)]
struct Held {
    path: PathBuf,
    id: String,
    /// That save has been made: the next one counts the entry like any other.
    saved: bool,
}

/// An entry linked before its save; [`Earlier::settle`] keeps or removes it.
pub(super) struct Linked(PathBuf);

struct Entry {
    path: PathBuf,
    save: EarlierSave,
}

impl Earlier {
    pub(super) fn new(root: PathBuf, limits: Limits) -> Self {
        Self { root, limits, held: None }
    }

    /// The folder of the project file at the resolved `path`.
    fn folder(&self, path: &Path) -> PathBuf {
        let mut hash = blake3::Hasher::new_derive_key("nodecraft 2026-12-22 earlier saves of a project file");
        hash.update(path.as_os_str().as_encoded_bytes());
        self.root.join(hash.finalize().to_hex().get(..32).unwrap_or("project"))
    }

    /// Links (or copies) the file at the resolved `path`, which a save is about to replace. `None`
    /// when there is nothing there worth keeping, or no way to.
    pub(super) fn link(&self, path: &Path) -> Option<Linked> {
        let metadata = std::fs::symlink_metadata(path).ok().filter(std::fs::Metadata::is_file)?;
        if metadata.len() > self.limits.project {
            return None;
        }
        // Not a project this build reads: someone saved over some other file.
        let (canvases, cards) = count(File::open(path).ok()?)?;
        let saved_ms = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok().and_then(|at| u64::try_from(at.as_millis()).ok())?;
        let folder = self.folder(path);
        std::fs::create_dir_all(&folder).ok()?;
        if fs4::available_space(&folder).ok()? < self.limits.free {
            return None;
        }
        let kept = folder.join(format!("{saved_ms}-{cards}-{canvases}{SUFFIX}"));
        match std::fs::hard_link(path, &kept) {
            Ok(()) => Some(Linked(kept)),
            // Kept already, by a save that then failed.
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
            Err(_) if metadata.len() <= self.limits.copy => {
                let aside = folder.join("copying");
                let copied = std::fs::copy(path, &aside).and_then(|_| std::fs::rename(&aside, &kept));
                if copied.is_err() {
                    let _ = std::fs::remove_file(&aside);
                }
                copied.ok().map(|()| Linked(kept))
            }
            Err(_) => None,
        }
    }

    /// Keeps the entry `id` of the file at the resolved `path` through the next save, whatever the
    /// limits say, and lets [`Self::open`] find it after that save even under another file.
    pub(super) fn hold(&mut self, path: &Path, id: &str) -> Result<(), Error> {
        let Entry { path, save } = self.find(path, id)?;
        self.held = Some(Held { path, id: save.id, saved: false });
        Ok(())
    }

    /// After the save: keeps the entry and makes room, or removes it when the file wasn't `replaced`.
    pub(super) fn settle(&mut self, linked: Option<Linked>, replaced: bool) {
        let Some(Linked(path)) = linked else { return };
        if !replaced {
            let _ = std::fs::remove_file(path);
            return;
        }
        self.held = self.held.take().filter(|held| !held.saved).map(|held| Held { saved: true, ..held });
        if let Some(folder) = path.parent() {
            for entry in surplus(entries(folder), self.limits).into_iter().filter(|entry| !self.holds(entry)) {
                let _ = std::fs::remove_file(entry.path);
            }
        }
        self.prune_all();
    }

    fn holds(&self, entry: &Entry) -> bool {
        self.held.as_ref().is_some_and(|held| held.path == entry.path)
    }

    /// Lets the oldest entries of any project go until all of them fit.
    fn prune_all(&self) {
        let Ok(folders) = std::fs::read_dir(&self.root) else { return };
        let mut all: Vec<Entry> = folders.flatten().flat_map(|folder| entries(&folder.path())).collect();
        all.sort_by_key(|entry| std::cmp::Reverse(entry.save.saved_ms));
        let mut bytes = 0u64;
        for entry in all {
            bytes = bytes.saturating_add(entry.save.bytes);
            if bytes > self.limits.all && !self.holds(&entry) {
                let _ = std::fs::remove_file(&entry.path);
                // Goes only once it is empty.
                let _ = entry.path.parent().map(std::fs::remove_dir);
            }
        }
    }

    /// The earlier saves of the file at the resolved `path`, newest first.
    pub(super) fn list(&self, path: &Path) -> Vec<EarlierSave> {
        entries(&self.folder(path)).into_iter().map(|entry| entry.save).collect()
    }

    /// Found in the list, so an id is never a path.
    fn find(&self, path: &Path, id: &str) -> Result<Entry, Error> {
        let entry = entries(&self.folder(path)).into_iter().find(|entry| entry.save.id == id);
        entry.ok_or_else(|| Error::new(ErrorKind::NotFound, "this earlier save isn't kept any more"))
    }

    pub(super) fn open(&self, path: &Path, id: &str) -> Result<File, Error> {
        let entry = match (self.find(path, id), &self.held) {
            (Ok(entry), _) => entry.path,
            // The save on the way here went to another file.
            (Err(_), Some(held)) if held.id == id => held.path.clone(),
            (Err(error), _) => return Err(error),
        };
        File::open(entry).map_err(|_| io_error("this earlier save can't be read; check the disk and permissions"))
    }

    /// Deletes them all; how many there were.
    pub(super) fn forget(&self, path: &Path) -> Result<usize, Error> {
        let folder = self.folder(path);
        let entries = entries(&folder);
        for entry in &entries {
            match std::fs::remove_file(&entry.path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(io_error("an earlier save couldn't be deleted; check the permissions of the recovery folder"));
                }
                _ => {}
            }
        }
        let _ = std::fs::remove_dir(folder);
        Ok(entries.len())
    }
}

/// The entries of one project's folder, newest first; anything else in it is left alone.
fn entries(folder: &Path) -> Vec<Entry> {
    let Ok(files) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut entries: Vec<Entry> = files
        .flatten()
        .filter_map(|file| {
            let name = file.file_name();
            let id = name.to_str()?.strip_suffix(SUFFIX)?;
            let mut parts = id.split('-').map(str::parse::<u64>);
            let (saved_ms, cards, canvases) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
            let metadata = file.metadata().ok().filter(std::fs::Metadata::is_file)?;
            if parts.next().is_some() {
                return None;
            }
            let narrow = |count: u64| u32::try_from(count).unwrap_or(u32::MAX);
            let save = EarlierSave { id: id.to_owned(), saved_ms, cards: narrow(cards), canvases: narrow(canvases), bytes: metadata.len() };
            Some(Entry { path: file.path(), save })
        })
        .collect();
    entries.sort_by(|a, b| (b.save.saved_ms, &b.save.id).cmp(&(a.save.saved_ms, &a.save.id)));
    entries
}

/// Those of `entries`, newest first, that are past the limits.
fn surplus(entries: Vec<Entry>, limits: Limits) -> Vec<Entry> {
    let (mut bytes, mut days, mut last_day) = (0u64, 0usize, None);
    entries
        .into_iter()
        .enumerate()
        .filter(|(at, entry)| {
            let day = entry.save.saved_ms / DAY_MS;
            let ends_a_day = last_day.replace(day) != Some(day);
            if *at >= limits.newest {
                if !ends_a_day || days >= limits.days {
                    return true;
                }
                days += 1;
            }
            let with = bytes.saturating_add(entry.save.bytes);
            if with > limits.project {
                return true;
            }
            bytes = with;
            false
        })
        .map(|(_, entry)| entry)
        .collect()
}

/// How many canvases and cards the project in `file` has, read from its manifest alone.
fn count(file: File) -> Option<(usize, usize)> {
    #[derive(Deserialize)]
    struct Manifest {
        project: Project,
    }
    #[derive(Deserialize)]
    struct Project {
        canvases: BTreeMap<String, Canvas>,
    }
    #[derive(Deserialize)]
    struct Canvas {
        #[serde(default)]
        nodes: BTreeMap<String, IgnoredAny>,
    }
    let index = crate::native_assets::index_file(file).ok()?;
    let manifest: Manifest = serde_json::from_slice(index.manifest()).ok()?;
    let canvases = manifest.project.canvases;
    let cards = canvases.values().map(|canvas| canvas.nodes.len()).sum();
    Some((canvases.len(), cards))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits { newest: 2, days: 3, project: 100, all: 1000, copy: 100, free: 0 };

    fn saved(at: &[(u64, u64)]) -> Vec<Entry> {
        let entry = |(saved_ms, bytes): &(u64, u64)| {
            let save = EarlierSave { id: saved_ms.to_string(), saved_ms: *saved_ms, cards: 0, canvases: 0, bytes: *bytes };
            Entry { path: PathBuf::new(), save }
        };
        at.iter().map(entry).collect()
    }
    fn dropped(at: &[(u64, u64)]) -> Vec<u64> {
        surplus(saved(at), LIMITS).into_iter().map(|entry| entry.save.saved_ms).collect()
    }

    #[test]
    fn the_newest_stay_and_then_the_last_of_each_day() {
        let day = DAY_MS;
        let hour = day / 24;
        // Two newest today; an hour before them, and three on each earlier day.
        let mut at = vec![9 * day + 3 * hour, 9 * day + 2 * hour, 9 * day + hour];
        for back in 1..=5 {
            at.extend([3, 2, 1].map(|h| (9 - back) * day + h * hour));
        }
        let at: Vec<(u64, u64)> = at.into_iter().map(|at| (at, 1)).collect();
        let gone = dropped(&at);
        let left: Vec<u64> = at.iter().map(|(at, _)| *at).filter(|at| !gone.contains(at)).collect();
        assert_eq!(left, [9 * day + 3 * hour, 9 * day + 2 * hour, 8 * day + 3 * hour, 7 * day + 3 * hour, 6 * day + 3 * hour]);
    }

    #[test]
    fn the_oldest_go_when_they_take_too_much_room() {
        assert_eq!(dropped(&[(3, 60), (2, 41)]), [2]);
        assert!(dropped(&[(3, 60), (2, 40)]).is_empty());
        assert!(dropped(&[(u64::MAX, u64::MAX), (0, u64::MAX)]).contains(&0));
    }
}
