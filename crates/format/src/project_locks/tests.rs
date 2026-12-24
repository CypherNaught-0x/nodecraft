use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

fn locks(dir: &Path) -> ProjectLocks {
    ProjectLocks::new(dir.join(FOLDER))
}
/// What the sweep does to an idle lock file.
fn retire(locks: &ProjectLocks, name: &str) {
    private_folder(&locks.retired).unwrap();
    let file = locks.open(name).unwrap();
    file.try_lock().unwrap();
    std::fs::rename(locks.root.join(name), locks.retired.join(name)).unwrap();
}

#[test]
fn a_file_moved_between_opening_and_locking_is_not_taken_for_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let locks = locks(dir.path());
    let name = ProjectLocks::name(Path::new("/a.ncraft"), "");
    let mut opened = 0;
    let guard = locks
        .lock_with(&name, Duration::from_secs(5), || {
            opened += 1;
            if opened == 1 {
                // Moved, and gone for good: what a very slow locker meets.
                std::fs::remove_file(locks.root.join(&name)).unwrap();
            }
        })
        .unwrap()
        .unwrap();
    assert_eq!(opened, 2, "the first file was no longer at its name");
    assert!(is_at(&guard.file, &locks.root.join(&name)).unwrap());
    assert!(locks.lock(&name, Duration::ZERO).unwrap().is_none(), "the file at the name is the lock");
}

/// An older NodeCraft opens a lock file, the sweep retires it, then that copy locks it, unaware.
#[test]
fn an_older_copy_holding_a_retired_file_still_holds_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let locks = locks(dir.path());
    let name = ProjectLocks::name(Path::new("/a.ncraft"), "");
    let older = locks.open(&name).unwrap();
    retire(&locks, &name);
    older.try_lock().unwrap();
    assert!(locks.lock(&name, Duration::ZERO).unwrap().is_none());
    drop(older);
    let guard = locks.lock(&name, Duration::ZERO).unwrap().unwrap();
    // And the other way around: an older copy arriving late finds the retired file taken.
    let late = open_lock(&locks.retired.join(&name), false, Duration::ZERO).unwrap().unwrap();
    assert!(matches!(late.try_lock(), Err(TryLockError::WouldBlock)));
    drop(guard);
    late.try_lock().unwrap();
}

/// A virus scanner or a backup has the lock file to itself for a moment; the project still opens.
#[cfg(windows)]
#[test]
fn a_file_another_program_has_open_for_a_moment_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let locks = locks(dir.path());
    let name = ProjectLocks::name(Path::new("/a.ncraft"), "");
    drop(locks.lock(&name, Duration::ZERO).unwrap().unwrap());
    let alone = OpenOptions::new().read(true).share_mode(0).open(locks.root.join(&name)).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            drop(alone);
        });
        assert!(locks.lock(&name, Duration::ZERO).unwrap().is_some());
    });
}

/// Sessions and sweeps race over a few names with no idle time or grace, the hardest case: never
/// two holders.
#[test]
fn sessions_never_share_a_lock_while_files_are_swept_under_them() {
    let dir = tempfile::tempdir().unwrap();
    let locks = locks(dir.path());
    let names: Vec<_> = ["/a", "/b"].iter().map(|path| ProjectLocks::name(Path::new(path), "")).collect();
    let holders: Vec<_> = names.iter().map(|_| AtomicU32::new(0)).collect();
    let taken = AtomicU32::new(0);
    let deadline = Instant::now() + Duration::from_millis(1500);
    let swept = std::thread::scope(|scope| {
        for worker in 0..4usize {
            let (locks, names, holders, taken) = (&locks, &names, &holders, &taken);
            scope.spawn(move || {
                let mut turn = worker;
                while Instant::now() < deadline {
                    turn += 1;
                    let at = turn % names.len();
                    let Some(guard) = locks.lock(&names[at], Duration::from_millis(20)).unwrap() else { continue };
                    assert_eq!(holders[at].fetch_add(1, Ordering::SeqCst), 0, "two sessions hold one project");
                    std::thread::yield_now();
                    holders[at].fetch_sub(1, Ordering::SeqCst);
                    drop(guard);
                    taken.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        let mut swept = 0;
        while Instant::now() < deadline {
            swept += sweep::tests::sweep_at_once(&locks.root).retired;
        }
        swept
    });
    assert!(swept > 0 && taken.load(Ordering::Relaxed) > 0, "{swept} swept, {taken:?} taken");
}

#[test]
fn projects_are_refused_in_both_lock_folders() {
    let dir = tempfile::tempdir().unwrap();
    let locks = locks(dir.path());
    private_folder(&locks.root).unwrap();
    private_folder(&locks.retired).unwrap();
    for folder in [&locks.root, &locks.retired] {
        assert!(locks.contains(&folder.canonicalize().unwrap().join("a.ncraft")));
    }
    assert!(!locks.contains(&dir.path().canonicalize().unwrap().join("a.ncraft")));
}
