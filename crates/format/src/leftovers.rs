//! Temporary files of atomic writes that never finished.
//!
//! craft-atomic writes a file whole as `.<name>.<pid>-<n>.craft_tmp` beside the one it replaces,
//! and removes it on failure. A crash or a power cut leaves it, and nothing would remove it: a
//! recovery journal's can be as large as the project.
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Entries looked at beside a journal, as for the private workspaces there.
const MAX_BESIDE: usize = 4096;
/// Entries and levels looked at in the settings folder.
const MAX_ENTRIES: usize = 50_000;
const MAX_DEPTH: usize = 4;

/// The start of the target's name that `name`, a craft-atomic temporary, carries.
fn stem(name: &str) -> Option<&str> {
    let (stem, id) = name.strip_prefix('.')?.strip_suffix(".craft_tmp")?.rsplit_once('.')?;
    let (pid, n) = id.split_once('-')?;
    let number = |text: &str| !text.is_empty() && text.len() <= 20 && text.bytes().all(|b| b.is_ascii_digit());
    (!stem.is_empty() && number(pid) && number(n)).then_some(stem)
}
/// Removes what earlier writes of `target` left beside it. The caller must hold the lock that
/// every writer of `target` takes, so no such write can be running.
pub(crate) fn remove_beside(target: &Path) {
    let Some(name) = target.file_name().and_then(|name| name.to_str()) else { return };
    let ours: String = name.chars().take(64).collect();
    let folder = target.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.take(MAX_BESIDE).flatten() {
        if entry.file_name().to_str().and_then(stem) == Some(ours.as_str()) && entry.metadata().is_ok_and(|metadata| metadata.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
/// Removes temporaries last written `age` ago or longer anywhere in `folder`, following no links,
/// while `go_on` says so; how many. No write takes that long, and one that did would fail to
/// publish and say so, not lose what it replaces.
pub(crate) fn remove_old(folder: &Path, age: Duration, go_on: &mut dyn FnMut() -> bool) -> u64 {
    let (mut removed, mut looked) = (0, 0usize);
    let mut folders = vec![(folder.to_path_buf(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for entry in entries.flatten() {
            looked += 1;
            if looked > MAX_ENTRIES || !go_on() {
                return removed;
            }
            // Of the entry itself: a link is neither.
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() && depth < MAX_DEPTH {
                folders.push((entry.path(), depth + 1));
            }
            if !kind.is_file() || entry.file_name().to_str().and_then(stem).is_none() {
                continue;
            }
            let old =
                entry.metadata().and_then(|metadata| metadata.modified()).is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|since| since >= age));
            if old && std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    #[test]
    fn only_names_craft_atomic_gives_are_temporaries() {
        assert_eq!(stem(&craft_atomic::temp_name("session.journal")), Some("session.journal"));
        assert_eq!(stem(&craft_atomic::temp_name("a.b.7-1")), Some("a.b.7-1"));
        for other in
            ["session.journal", ".x.craft_tmp", "..1-2.craft_tmp", ".x.1-.craft_tmp", ".x.a-1.craft_tmp", "x.1-2.craft_tmp", ".x.1-2.craft_tmp2", "", "."]
        {
            assert_eq!(stem(other), None, "{other}");
        }
    }
    #[test]
    fn a_journal_whose_write_was_cut_off_is_cleared_when_its_owner_opens_it() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("session.journal");
        for name in [".session.journal.4-0.craft_tmp", ".session.journal.unrecovered-1.4-0.craft_tmp", ".runs.json.4-1.craft_tmp", "mine.craft_tmp"] {
            std::fs::write(dir.path().join(name), b"half").unwrap();
        }
        std::fs::write(&journal, b"").unwrap();
        let left = || {
            let mut left: Vec<_> =
                std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.ends_with("craft_tmp")).collect();
            left.sort();
            left
        };
        let owner = crate::NativeStorage::new(journal.clone()).unwrap();
        assert_eq!(left(), [".runs.json.4-1.craft_tmp", ".session.journal.unrecovered-1.4-0.craft_tmp", "mine.craft_tmp"]);
        // Someone else's running write stays.
        std::fs::write(dir.path().join(".session.journal.4-0.craft_tmp"), b"writing").unwrap();
        assert!(crate::NativeStorage::new(journal).is_err());
        assert_eq!(left().len(), 4);
        drop(owner);
    }
    #[test]
    fn old_temporaries_go_from_the_settings_folder_and_nothing_else_does() {
        let dir = tempfile::tempdir().unwrap();
        let day = Duration::from_secs(24 * 60 * 60);
        let make = |path: &str, age: Duration| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            File::create(path).unwrap().set_modified(SystemTime::now() - age).unwrap();
        };
        make(".config.toml.1-1.craft_tmp", day * 2);
        make("elements/media/.abc.1-1.craft_tmp", day * 2);
        make("a/b/c/d/e/.deep.1-1.craft_tmp", day * 2);
        make("recovery/.runs.json.1-1.craft_tmp", day / 2);
        make("recovery/session.journal", day * 2);
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let theirs = outside.path().join(".x.1-1.craft_tmp");
            File::create(&theirs).unwrap().set_modified(SystemTime::now() - day * 2).unwrap();
            std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
            assert_eq!(remove_old(dir.path(), day, &mut || true), 2);
            assert!(theirs.exists());
        }
        #[cfg(not(unix))]
        assert_eq!(remove_old(dir.path(), day, &mut || true), 2);
        for kept in ["recovery/.runs.json.1-1.craft_tmp", "recovery/session.journal", "a/b/c/d/e/.deep.1-1.craft_tmp"] {
            assert!(dir.path().join(kept).exists(), "{kept}");
        }
        make(".config.toml.1-1.craft_tmp", day * 2);
        assert_eq!(remove_old(dir.path(), day, &mut || false), 0, "stopped");
    }
}
