use super::*;
use crate::project_locks::{Passing, ProjectLocks};
use std::fs::File;

const NOW: Pace = Pace { delay: Duration::ZERO, idle: Duration::ZERO, grace: Duration::ZERO, batch: 32, pause: Duration::ZERO };
/// A whole sweep on this thread, taking every unused file however new.
pub(in crate::project_locks) fn sweep_at_once(root: &Path) -> SweepReport {
    sweep(root, NOW, &Shared::default())
}
fn sweep(root: &Path, pace: Pace, shared: &Shared) -> SweepReport {
    Sweep { retired: retired_folder(root), root: root.to_path_buf(), settings: None, pace, shared, handled: 0 }.run();
    shared.report()
}
fn folder(dir: &Path) -> PathBuf {
    let root = dir.join("project-locks-v1");
    private_folder(&root).unwrap();
    root
}
fn name(n: u32) -> String {
    ProjectLocks::name(Path::new(&format!("/{n}")), if n.is_multiple_of(3) { "admission-" } else { "" })
}
fn aged(path: &Path, age: Duration) {
    File::options().create(true).truncate(false).write(true).open(path).unwrap().set_modified(SystemTime::now() - age).unwrap();
}
/// Dates a file that may be locked.
fn date(path: &Path, age: Duration) {
    File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - age).unwrap();
}
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}
const DAYS: Duration = Duration::from_secs(3 * 24 * 60 * 60);

#[test]
fn only_old_unused_lock_files_go() {
    let dir = tempfile::tempdir().unwrap();
    let root = folder(dir.path());
    for n in 0..200 {
        aged(&root.join(name(n)), DAYS);
    }
    let held = ProjectLocks::new(root.clone()).lock(&name(7), Duration::ZERO, &mut Passing::default()).unwrap().unwrap();
    // Open for days.
    date(&root.join(name(7)), DAYS);
    // New, in use, not empty, and names NodeCraft doesn't give.
    aged(&root.join(name(1000)), Duration::from_secs(60));
    std::fs::write(root.join(name(1001)), b"x").unwrap();
    aged(&root.join(name(1001)), DAYS);
    aged(&root.join("notes.lock"), DAYS);
    aged(&root.join(format!("{}.lock", "A".repeat(64))), DAYS);
    std::fs::create_dir(root.join(name(1002))).unwrap();
    let mut left = vec![name(7), name(1000), name(1001), name(1002), "notes.lock".into(), format!("{}.lock", "A".repeat(64))];
    left.sort();
    let report = sweep(&root, Pace { delay: Duration::ZERO, grace: Duration::ZERO, pause: Duration::ZERO, ..PACE }, &Shared::default());
    assert_eq!(report, SweepReport { retired: 199, removed: 199, held: 1, finished: true, ..SweepReport::default() });
    assert_eq!(names(&root), left);
    assert_eq!(names(&retired_folder(&root)), Vec::<String>::new());
    drop(held);
}

/// A project in daily use keeps its lock file, however long ago that was made.
#[test]
fn a_lock_file_is_unused_from_when_it_was_last_taken_or_released() {
    let dir = tempfile::tempdir().unwrap();
    let root = folder(dir.path());
    let (path, locks) = (root.join(name(1)), ProjectLocks::new(root.clone()));
    let age = || SystemTime::now().duration_since(std::fs::metadata(&path).unwrap().modified().unwrap()).unwrap_or_default();
    aged(&path, DAYS);
    let held = locks.lock(&name(1), Duration::ZERO, &mut Passing::default()).unwrap().unwrap();
    assert!(age() < Duration::from_secs(60), "taken just now");
    date(&path, DAYS);
    drop(held);
    assert!(age() < Duration::from_secs(60), "released just now");
    let pace = Pace { delay: Duration::ZERO, grace: Duration::ZERO, ..PACE };
    assert_eq!(sweep(&root, pace, &Shared::default()).retired, 0);
    date(&path, DAYS);
    assert_eq!(sweep(&root, pace, &Shared::default()).retired, 1);
}

#[test]
fn a_retired_file_stays_for_the_grace_and_while_an_older_copy_holds_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = folder(dir.path());
    aged(&root.join(name(1)), DAYS);
    aged(&root.join(name(2)), DAYS);
    let older = File::options().write(true).open(root.join(name(1))).unwrap();
    // The app quits during the grace: the files stay, dated by their retirement.
    let shared = Shared::default();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| sweep(&root, Pace { delay: Duration::ZERO, ..PACE }, &shared));
        while shared.report().retired < 2 {
            std::thread::yield_now();
        }
        shared.stop.store(true, Ordering::Release);
        worker.thread().unpark();
        assert_eq!(worker.join().unwrap(), SweepReport { retired: 2, ..SweepReport::default() });
    });
    let retired = retired_folder(&root);
    assert_eq!(names(&retired).len(), 2);
    let next = |grace| sweep(&root, Pace { delay: Duration::ZERO, grace, ..PACE }, &Shared::default());
    assert_eq!(next(GRACE), SweepReport { finished: true, ..SweepReport::default() });
    older.try_lock().unwrap();
    assert_eq!(next(Duration::ZERO), SweepReport { removed: 1, finished: true, ..SweepReport::default() });
    assert_eq!(names(&retired), [name(1)]);
    drop(older);
    assert_eq!(next(Duration::ZERO).removed, 1);
}

#[test]
fn files_dated_ahead_are_redated_and_not_removed_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = folder(dir.path());
    let path = root.join(name(1));
    File::create(&path).unwrap().set_modified(SystemTime::now() + DAYS).unwrap();
    assert_eq!(sweep_at_once(&root).retired, 0);
    assert!(std::fs::metadata(&path).unwrap().modified().unwrap() <= SystemTime::now());
    assert_eq!(sweep_at_once(&root).removed, 1);
}

#[cfg(unix)]
#[test]
fn links_and_folders_open_to_others_are_left_alone() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let root = folder(dir.path());
    let outside = dir.path().join("outside");
    aged(&outside, DAYS);
    symlink(&outside, root.join(name(1))).unwrap();
    assert_eq!(sweep_at_once(&root).retired, 0);
    assert!(outside.exists());
    aged(&root.join(name(2)), DAYS);
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(sweep_at_once(&root).retired, 0);
    assert!(root.join(name(2)).exists());
}

#[test]
fn a_missing_folder_is_not_made() {
    let dir = tempfile::tempdir().unwrap();
    let mut sweep = AppDataSweep::start_with(dir.path().join("project-locks-v1"), Some(dir.path().join("settings")), NOW).unwrap();
    while !sweep.report().finished {
        std::thread::yield_now();
    }
    sweep.stop();
    assert_eq!(names(dir.path()), Vec::<String>::new());
}

/// `NODECRAFT_LOCK_SWEEP_FILES=400000`, with TMPDIR on the volume to measure, sweeps that many
/// files at the app's own pace and prints the timing; a stop halfway is timed too.
#[test]
fn a_large_folder_is_swept_in_the_background_and_stops_at_once() {
    let count: u32 = std::env::var("NODECRAFT_LOCK_SWEEP_FILES").ok().and_then(|n| n.parse().ok()).unwrap_or(3000);
    let dir = tempfile::tempdir().unwrap();
    let root = folder(dir.path());
    let started = std::time::Instant::now();
    for n in 0..count {
        aged(&root.join(name(n)), DAYS);
    }
    println!("created {count} in {:?}", started.elapsed());
    let pace = Pace { delay: Duration::ZERO, grace: Duration::ZERO, ..PACE };
    let started = std::time::Instant::now();
    let mut first = AppDataSweep::start_with(root.clone(), None, pace).unwrap();
    println!("started in {:?}", started.elapsed());
    while first.report().retired < u64::from(count / 2) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let half = started.elapsed();
    // A project can be locked and released while the folder is being swept.
    let locks = ProjectLocks::new(root.clone());
    let waited = std::time::Instant::now();
    drop(locks.lock(&name(count + 1), Duration::ZERO, &mut Passing::default()).unwrap().unwrap());
    println!("locked a project during the sweep in {:?}", waited.elapsed());
    let stopping = std::time::Instant::now();
    first.stop();
    println!("half in {half:?}, stopped in {:?}: {:?}", stopping.elapsed(), first.report());
    assert!(stopping.elapsed() < Duration::from_secs(2));
    assert!(!first.report().finished);
    let started = std::time::Instant::now();
    let mut second = AppDataSweep::start_with(root.clone(), None, pace).unwrap();
    while !second.report().finished {
        std::thread::sleep(Duration::from_millis(1));
    }
    println!("the rest in {:?}: {:?}", started.elapsed(), second.report());
    second.stop();
    assert_eq!(names(&root), [name(count + 1)]);
    assert_eq!(names(&retired_folder(&root)), Vec::<String>::new());
}
