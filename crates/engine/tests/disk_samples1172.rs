//! Disk-usage samples of a test's folder, for the space calibrations of #367 (#1172).
//!
//! A sample walks the folder with `read_dir` while the product works in it, so the walk is not
//! atomic. A file renamed during the walk (an atomic replace renames its temporary over the
//! target; a staged asset moves into the store) can be met under its old name and again under its
//! new one, and the same goes for a file with two hard links. A naive sum counts it twice, which
//! made the calibrations report peaks no disk ever held.
//!
//! - **Unix:** each file is counted once, by its `(dev, ino)` identity.
//! - **Elsewhere** (Windows: std has no stable file id, and opening a handle per file could make
//!   the product's own renames fail): a second walk straight after the first tells a double count
//!   apart from a real peak. A rename caught halfway through the first walk leaves both names
//!   there at the new size, and the second walk meets only the surviving name, still at that size.
//!   Only such a vanished name is dropped; anything else in the first walk stands, so the real peak
//!   (a finished temporary next to the old, smaller target) is never thrown away. This path is
//!   covered on every platform by the unit test of `reconciled`, but its real sampling has only run
//!   where CI runs Windows.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One reading of every file under a folder, each file counted once.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TreeSample {
    /// Each file's size, under the last name the walk met it by.
    pub files: BTreeMap<PathBuf, u64>,
}
impl TreeSample {
    pub fn total(&self) -> u64 {
        self.files.values().fold(0, |sum, bytes| sum.saturating_add(*bytes))
    }
}

/// Every file under `root` with its size, each file counted once.
pub fn sample(root: &Path) -> TreeSample {
    if cfg!(unix) { walk(root) } else { reconciled(walk(root), &walk(root)) }
}

/// `first` without the names a rename during it made it count twice, judged by the walk `next`
/// taken straight after it.
///
/// A name in `first` that `next` no longer meets is a double count only when another name has its
/// size in `first` and the same size again in `next`: the renamed file, read under its new name
/// after the rename. A temporary met before its rename next to the old target (which still had its
/// old size) is a real peak and stays.
pub fn reconciled(mut first: TreeSample, next: &TreeSample) -> TreeSample {
    let vanished: Vec<(PathBuf, u64)> =
        first.files.iter().filter(|(name, _)| !next.files.contains_key(*name)).map(|(name, bytes)| (name.clone(), *bytes)).collect();
    for (name, bytes) in vanished {
        let survivor = first
            .files
            .iter()
            .find(|(other, size)| **other != name && **size == bytes && next.files.get(*other) == Some(&bytes))
            .map(|(other, _)| other.clone());
        if let Some(survivor) = survivor {
            eprintln!("disk sample: {} ({bytes} bytes) dropped as a double count of {}", name.display(), survivor.display());
            first.files.remove(&name);
        }
    }
    first
}

/// One walk under `root`, de-duplicated by file identity where the platform has one.
fn walk(root: &Path) -> TreeSample {
    let mut seen = Vec::new();
    visit(root, &mut seen);
    let mut files = BTreeMap::new();
    let mut by_identity = std::collections::HashMap::new();
    for (path, bytes, identity) in seen {
        // The walk met this file before under another name: keep only its latest name and size.
        if let Some(earlier) = identity.and_then(|identity| by_identity.insert(identity, path.clone())) {
            files.remove(&earlier);
        }
        files.insert(path, bytes);
    }
    TreeSample { files }
}

/// A file as the walk met it: its path, size and identity (where the platform has one).
type Met = (PathBuf, u64, Option<(u64, u64)>);

/// Every file under `root`, in the order the walk met them.
fn visit(root: &Path, into: &mut Vec<Met>) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.filter_map(Result::ok) {
        // A file removed or renamed since the listing has no metadata left under this name.
        match entry.metadata() {
            Ok(metadata) if metadata.is_dir() => visit(&entry.path(), into),
            Ok(metadata) => into.push((entry.path(), metadata.len(), identity(&metadata))),
            Err(_) => {}
        }
    }
}
#[cfg(unix)]
fn identity(metadata: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.dev(), metadata.ino()))
}
#[cfg(not(unix))]
fn identity(_: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// The same file under two names counts once: a hard link stands in for a rename caught halfway
/// through a walk, which the naive sum counted twice.
#[cfg(unix)]
#[test]
fn a_file_met_under_two_names_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("a")).unwrap();
    std::fs::create_dir(dir.path().join("b")).unwrap();
    std::fs::write(dir.path().join("a/journal"), vec![0; 5000]).unwrap();
    std::fs::hard_link(dir.path().join("a/journal"), dir.path().join("b/journal")).unwrap();
    std::fs::write(dir.path().join("other"), vec![0; 300]).unwrap();
    let sample = sample(dir.path());
    assert_eq!(sample.total(), 5300);
    assert_eq!(sample.files.len(), 2);
}

/// A file renamed between folders over and over while sampling never counts twice. The naive
/// sum met it twice whenever it moved from a folder already walked into one not walked yet.
#[cfg(unix)]
#[test]
fn a_file_renamed_during_the_walks_never_counts_twice() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let folders: Vec<_> = (0..4).map(|n| dir.path().join(format!("d{n}"))).collect();
    for folder in &folders {
        std::fs::create_dir(folder).unwrap();
    }
    std::fs::write(folders[0].join("f-0"), vec![0; 4096]).unwrap();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let mover = scope.spawn(|| {
            let mut from = folders[0].join("f-0");
            for n in 1..20_000usize {
                if done.load(Ordering::Acquire) {
                    break;
                }
                let to = folders[n % folders.len()].join(format!("f-{n}"));
                std::fs::rename(&from, &to).unwrap();
                from = to;
            }
        });
        let peak = (0..2000).map(|_| sample(dir.path()).total()).max().unwrap();
        done.store(true, Ordering::Release);
        mover.join().unwrap();
        assert!(peak <= 4096, "a sample counted the one 4096-byte file as {peak} bytes");
    });
}

/// Elsewhere a second walk drops only the names a rename made the first walk count twice.
#[test]
fn a_second_walk_drops_only_a_name_a_rename_counted_twice() {
    let reading = |files: &[(&str, u64)]| TreeSample { files: files.iter().map(|(name, bytes)| (PathBuf::from(name), *bytes)).collect() };
    // The temporary read before its rename, the journal after it: both at the new size, and the
    // next walk meets only the journal at that size. The temporary is the double count.
    let first = reading(&[(".journal.1.craft_tmp", 600), ("journal", 600), ("project", 50)]);
    let next = reading(&[("journal", 600), ("project", 50)]);
    assert_eq!(reconciled(first, &next), reading(&[("journal", 600), ("project", 50)]));
    // The real peak: the finished temporary next to the old, smaller journal. The rename lands
    // before the next walk, which must not throw the peak away.
    let first = reading(&[(".journal.1.craft_tmp", 600), ("journal", 471)]);
    let next = reading(&[("journal", 600)]);
    assert_eq!(reconciled(first.clone(), &next), first);
    // A staged file removed before the next walk, with no same-sized survivor, still counts.
    let first = reading(&[("stage-3", 900), ("store/a", 10)]);
    let next = reading(&[("store/a", 10)]);
    assert_eq!(reconciled(first.clone(), &next), first);
    // A survivor whose size changed between the walks is not the renamed file.
    let first = reading(&[("stage-3", 900), ("store/a", 900)]);
    let next = reading(&[("store/a", 950)]);
    assert_eq!(reconciled(first.clone(), &next), first);
    // Walks that agree stand as the first one read them, even with a file still growing.
    let first = reading(&[("a", 10), ("b", 9)]);
    assert_eq!(reconciled(first.clone(), &reading(&[("a", 20), ("b", 9)])), first);
}
