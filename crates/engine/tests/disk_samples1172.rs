//! Disk-usage samples of a test's folder, for the space calibrations of #367 (#1172).
//!
//! A sample walks the folder with `read_dir` while the product works in it, so the walk is not
//! atomic. A file renamed during the walk can be met under its old name and again under its new
//! one, and the same goes for a file with two hard links. A naive sum counts it twice, which made
//! the calibrations report peaks no disk ever held. In the saves and opens they measure, the only
//! renames are craft-atomic's: a finished `.<name>.<pid>-<n>.craft_tmp` renamed over `<name>` in
//! the same folder (staged assets are copied into such a temporary and then removed, never moved).
//!
//! - **Unix:** each file's bytes count once, by its `common::disk_identity` (device and inode).
//! - **Elsewhere** (Windows: std has no stable file id, and opening a handle per file could make
//!   the product's own renames fail): a second walk straight after the first tells a double count
//!   apart from a real peak. A rename caught halfway through the first walk leaves both names
//!   there at the new size, and the second walk meets only the surviving name, still at that size.
//!   Only a vanished temporary whose own target survives that way is dropped; anything else in the
//!   first walk stands, so the real peak (a finished temporary next to the old, smaller target, or
//!   a staged file removed between the walks) is never thrown away. Two walks per sample halve the
//!   sampling rate there. This path is covered on every platform by the unit test of `reconciled`,
//!   but its real sampling has only run where CI runs Windows.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Every file under a folder with its size, and the bytes they hold on disk between them.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct DiskSnapshot {
    /// Each name the walk met, with its size, for the calibrations' report.
    pub files: BTreeMap<PathBuf, u64>,
    /// Each file counted once, however many names the walk met it under.
    pub bytes: u64,
}

/// Every file under `root` with its size, each file's bytes counted once.
pub fn sample(root: &Path) -> DiskSnapshot {
    if cfg!(unix) { walk(root) } else { reconciled(walk(root), &walk(root)) }
}

/// `first` without the names a rename during it made it count twice, judged by the walk `next`
/// taken straight after it.
///
/// A name in `first` that `next` no longer meets is a double count only when it is a craft-atomic
/// temporary and its own target, beside it, has its size in `first` and the same size again in
/// `next`: the renamed file, read under its new name after the rename. A temporary met before its
/// rename next to the old target (which still had its old size) is a real peak and stays, and so
/// does any other file removed between the walks, whatever else shares its size.
pub fn reconciled(mut first: DiskSnapshot, next: &DiskSnapshot) -> DiskSnapshot {
    let vanished: Vec<(PathBuf, u64)> =
        first.files.iter().filter(|(name, _)| !next.files.contains_key(*name)).map(|(name, bytes)| (name.clone(), *bytes)).collect();
    for (name, bytes) in vanished {
        let survivor = first
            .files
            .iter()
            .find(|(other, size)| renamed_over(&name, other) && **size == bytes && next.files.get(*other) == Some(&bytes))
            .map(|(other, _)| other.clone());
        if let Some(survivor) = survivor {
            eprintln!("disk sample: {} ({bytes} bytes) dropped as a double count of {}", name.display(), survivor.display());
            first.files.remove(&name);
            first.bytes = first.bytes.saturating_sub(bytes);
        }
    }
    first
}

/// Whether `temp` is the temporary craft-atomic writes beside `target` and renames over it:
/// `.<stem>.<pid>-<n>.craft_tmp` in the same folder, where `stem` is the first 64 characters of
/// the target's file name.
fn renamed_over(temp: &Path, target: &Path) -> bool {
    let (Some(temp_name), Some(target_name)) = (temp.file_name().and_then(|n| n.to_str()), target.file_name().and_then(|n| n.to_str())) else {
        return false;
    };
    let Some((stem, id)) = temp_name.strip_suffix(".craft_tmp").and_then(|t| t.strip_prefix('.')).and_then(|t| t.rsplit_once('.')) else {
        return false;
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    temp.parent() == target.parent() && id.split_once('-').is_some_and(|(pid, n)| digits(pid) && digits(n)) && target_name.chars().take(64).eq(stem.chars())
}

/// One walk under `root`, each file's bytes counted once where the platform tells files apart.
fn walk(root: &Path) -> DiskSnapshot {
    let mut snapshot = DiskSnapshot::default();
    visit(root, &mut snapshot, &mut BTreeSet::new());
    snapshot
}
fn visit(root: &Path, into: &mut DiskSnapshot, seen: &mut BTreeSet<(u64, u64)>) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.filter_map(Result::ok) {
        // A file removed or renamed since the listing has no metadata left under this name.
        match crate::common::live_metadata(&entry) {
            Ok(metadata) if metadata.is_dir() => visit(&entry.path(), into, seen),
            Ok(metadata) => {
                into.files.insert(entry.path(), metadata.len());
                if crate::common::disk_identity(&metadata).is_none_or(|id| seen.insert(id)) {
                    into.bytes = into.bytes.saturating_add(metadata.len());
                }
            }
            Err(_) => {}
        }
    }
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
        let peak = (0..2000).map(|_| sample(dir.path()).bytes).max().unwrap();
        done.store(true, Ordering::Release);
        mover.join().unwrap();
        assert!(peak <= 4096, "a sample counted the one 4096-byte file as {peak} bytes");
    });
}

/// Elsewhere a second walk drops only the names a rename made the first walk count twice.
#[test]
fn a_second_walk_drops_only_a_name_a_rename_counted_twice() {
    let reading = |files: &[(&str, u64)]| DiskSnapshot {
        files: files.iter().map(|(name, bytes)| (PathBuf::from(name), *bytes)).collect(),
        bytes: files.iter().map(|(_, bytes)| bytes).sum(),
    };
    // The temporary read before its rename, the journal after it: both at the new size, and the
    // next walk meets only the journal at that size. The temporary is the double count.
    let first = reading(&[(".journal.1-4.craft_tmp", 600), ("journal", 600), ("project", 50)]);
    let next = reading(&[("journal", 600), ("project", 50)]);
    assert_eq!(reconciled(first, &next), reading(&[("journal", 600), ("project", 50)]));
    // The real peak: the finished temporary next to the old, smaller journal. The rename lands
    // before the next walk, which must not throw the peak away.
    let first = reading(&[(".journal.1-4.craft_tmp", 600), ("journal", 471)]);
    let next = reading(&[("journal", 600)]);
    assert_eq!(reconciled(first.clone(), &next), first);
    // A staged file removed before the next walk, with no same-sized survivor, still counts.
    let first = reading(&[("stage-3", 900), ("store/a", 10)]);
    let next = reading(&[("store/a", 10)]);
    assert_eq!(reconciled(first.clone(), &next), first);
    // A staged file removed before the next walk counts even next to a same-sized file.
    let first = reading(&[("stage-3", 900), ("store/a", 900)]);
    let next = reading(&[("store/a", 900)]);
    assert_eq!(reconciled(first.clone(), &next), first);
    // A finished temporary whose target did not exist yet is a real peak, even when an unrelated
    // file has its size in both walks; so is one whose same-named file sits in another folder.
    let first = reading(&[("store/.x.1-2.craft_tmp", 900), ("store/y", 900)]);
    let next = reading(&[("store/x", 900), ("store/y", 900)]);
    assert_eq!(reconciled(first.clone(), &next), first);
    let first = reading(&[("a/.x.1-2.craft_tmp", 900), ("b/x", 900)]);
    let next = reading(&[("b/x", 900)]);
    assert_eq!(reconciled(first.clone(), &next), first);
    // A target whose name is longer than the 64 characters craft-atomic keeps of it still matches.
    let long = "n".repeat(70);
    let temp = format!(".{}.7-1.craft_tmp", &long[..64]);
    let first = reading(&[(temp.as_str(), 600), (long.as_str(), 600)]);
    let next = reading(&[(long.as_str(), 600)]);
    assert_eq!(reconciled(first, &next), reading(&[(long.as_str(), 600)]));
    // A survivor whose size changed between the walks is not the renamed file.
    let first = reading(&[("stage-3", 900), ("store/a", 900)]);
    let next = reading(&[("store/a", 950)]);
    assert_eq!(reconciled(first.clone(), &next), first);
    // Walks that agree stand as the first one read them, even with a file still growing.
    let first = reading(&[("a", 10), ("b", 9)]);
    assert_eq!(reconciled(first.clone(), &reading(&[("a", 20), ("b", 9)])), first);
}
