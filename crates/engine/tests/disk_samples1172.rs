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
//!   the product's own renames fail): a walk is trusted only when a second walk straight after it
//!   meets the same names. A rename during the first walk takes a name away for good (temporary
//!   and staging names are never reused), so the pair doesn't match and the sampler walks again.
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

/// How many walks a sample may take to find two that agree, before settling for the smallest.
const CONFIRMATIONS: usize = 8;

/// Every file under `root` with its size, each file counted once.
pub fn sample(root: &Path) -> TreeSample {
    if cfg!(unix) { walk(root) } else { confirmed(|| walk(root)) }
}

/// The first of two back-to-back walks that met the same names; after `CONFIRMATIONS` tries
/// without one, the smallest walk taken.
pub fn confirmed(mut walk: impl FnMut() -> TreeSample) -> TreeSample {
    let mut first = walk();
    let mut smallest = first.clone();
    for _ in 0..CONFIRMATIONS {
        let second = walk();
        if first.files.keys().eq(second.files.keys()) {
            return first;
        }
        if second.total() < smallest.total() {
            smallest = second.clone();
        }
        first = second;
    }
    smallest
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

/// Elsewhere a walk counts only once a second walk met the same names; walks that disagree are
/// taken again, and the smaller of the last two stands when they never agree.
#[test]
fn a_walk_is_trusted_only_when_the_next_one_meets_the_same_names() {
    let reading = |files: &[(&str, u64)]| TreeSample { files: files.iter().map(|(name, bytes)| (PathBuf::from(name), *bytes)).collect() };
    // The rename's temporary and its target in one walk, only the target in the next two.
    let mut walks = vec![reading(&[("journal", 600)]), reading(&[("journal", 600)]), reading(&[(".journal.1.craft_tmp", 600), ("journal", 600)])];
    assert_eq!(confirmed(|| walks.pop().unwrap()), reading(&[("journal", 600)]));
    // Agreeing names stand, even with a file still growing between them.
    let mut walks = vec![reading(&[("a", 20), ("b", 9)]), reading(&[("a", 10), ("b", 9)])];
    assert_eq!(confirmed(|| walks.pop().unwrap()), reading(&[("a", 10), ("b", 9)]));
    // Names that change on every walk: the smaller reading stands.
    let mut n = 0u64;
    let churn = confirmed(|| {
        n += 1;
        reading(&[(&format!("f-{n}"), 1000 + n), ("g", 1)])
    });
    assert_eq!(churn, reading(&[("f-1", 1001), ("g", 1)]));
}
