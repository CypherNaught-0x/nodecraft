use super::refusing::{DENIED, Refusing, Step};
use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

fn locks(dir: &Path) -> ProjectLocks {
    ProjectLocks::new(dir.join(FOLDER))
}
/// What the sweep does to an idle lock file.
fn retire(locks: &ProjectLocks, name: &str) {
    private_folder(&locks.retired).unwrap();
    let file = locks.open(name, &mut Passing::default()).unwrap();
    file.try_lock().unwrap();
    std::fs::rename(locks.root.join(name), locks.retired.join(name)).unwrap();
}

#[test]
fn every_channel_shares_the_releases_lock_folder() {
    // A dev build with locks of its own could write a project the release has open.
    let ends = Path::new("io.github.cyphernaught0x.nodecraft").join(FOLDER);
    assert!(shared_folder().is_none_or(|folder| folder.ends_with(&ends)));
    assert_eq!(APP_ID, "io.github.cyphernaught0x.nodecraft");
}

#[test]
fn a_file_moved_between_opening_and_locking_is_not_taken_for_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let locks = locks(dir.path());
    let name = ProjectLocks::name(Path::new("/a.ncraft"), "");
    let mut opened = 0;
    let guard = locks
        .lock_with(&name, Duration::from_secs(5), &mut Passing::default(), || {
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
    assert!(locks.lock(&name, Duration::ZERO, &mut Passing::default()).unwrap().is_none(), "the file at the name is the lock");
}

/// An older NodeCraft opens a lock file, the sweep retires it, then that copy locks it, unaware.
#[test]
fn an_older_copy_holding_a_retired_file_still_holds_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let locks = locks(dir.path());
    let name = ProjectLocks::name(Path::new("/a.ncraft"), "");
    let older = locks.open(&name, &mut Passing::default()).unwrap();
    retire(&locks, &name);
    older.try_lock().unwrap();
    assert!(locks.lock(&name, Duration::ZERO, &mut Passing::default()).unwrap().is_none());
    drop(older);
    let guard = locks.lock(&name, Duration::ZERO, &mut Passing::default()).unwrap().unwrap();
    // And the other way around: an older copy arriving late finds the retired file taken.
    let late = open_lock(&Native, &locks.retired.join(&name), false, &mut Passing::none()).unwrap().unwrap();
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
    drop(locks.lock(&name, Duration::ZERO, &mut Passing::default()).unwrap().unwrap());
    let alone = OpenOptions::new().read(true).share_mode(0).open(locks.root.join(&name)).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            drop(alone);
        });
        assert!(locks.lock(&name, Duration::ZERO, &mut Passing::default()).unwrap().is_some());
    });
}

/// What a step's refusal is called, with the system's number, and that it is never taken for another
/// holder; the time spent on it is the same one second for the lock file and its retired one.
#[test]
fn a_refused_step_says_which_and_the_systems_number() {
    for (step, message, waits) in [
        (Step::Open, "cannot access private project lock file", true),
        (Step::Lock, "project locking is unavailable", false),
        (Step::Identify, "cannot inspect private project lock file", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let system = Refusing::new(step, u32::MAX);
        let locks = ProjectLocks::on(dir.path().join(FOLDER), system.clone());
        let name = ProjectLocks::name(Path::new("/a.ncraft"), "");
        let refused = locks.lock(&name, SWEEP_WAIT, &mut Passing::default()).unwrap_err();
        assert_eq!(refused.why.refusal, Refusal { cause: Cause::Denied, os_error: Some(DENIED) }, "{step:?}");
        assert_eq!(Error::from(refused).message, format!("{message} (os error {DENIED})"));
        assert_eq!(system.waited() >= Duration::from_millis(900), waits, "{step:?} {:?}", system.waited());
        assert!(system.waited() <= Duration::from_millis(1100), "{step:?} {:?}", system.waited());
        // Refused a few times only, it is taken, and is then the lock.
        if waits {
            system.left.store(20, Ordering::SeqCst);
            let _held = locks.lock(&name, SWEEP_WAIT, &mut Passing::default()).unwrap().unwrap();
            system.left.store(0, Ordering::SeqCst);
            assert!(locks.lock(&name, Duration::ZERO, &mut Passing::default()).unwrap().is_none());
        }
    }
}

/// A file that is refused at first and whose place is refused after, on the first one's clock.
#[derive(Debug)]
struct InTurn(Arc<Refusing>, Arc<Refusing>);
impl System for InTurn {
    fn open(&self, options: &OpenOptions, path: &Path) -> io::Result<File> {
        self.0.open(options, path)
    }
    fn identify(&self, path: &Path) -> io::Result<same_file::Handle> {
        self.1.identify(path)
    }
    fn in_passing(&self, error: &io::Error) -> bool {
        self.0.in_passing(error)
    }
    fn now(&self) -> Instant {
        self.0.now()
    }
    fn sleep(&self, time: Duration) {
        self.0.sleep(time);
    }
}
/// Half a second for the one and a third for the other fit in the second: neither counts twice.
#[test]
fn refusals_of_two_steps_are_counted_once_each() {
    let dir = tempfile::tempdir().unwrap();
    let opening = Refusing::new(Step::Open, 100);
    let system = Arc::new(InTurn(opening.clone(), Refusing::new(Step::Identify, 60)));
    let locks = ProjectLocks::on(dir.path().join(FOLDER), system);
    let name = ProjectLocks::name(Path::new("/a.ncraft"), "");
    assert!(locks.lock(&name, SWEEP_WAIT, &mut Passing::default()).unwrap().is_some());
    assert_eq!(opening.waited(), POLL * 160);
}

/// Another holder is waited for as before, whatever is left for refusals.
#[test]
fn waiting_for_a_holder_leaves_the_time_for_refusals_alone() {
    let dir = tempfile::tempdir().unwrap();
    let system = Refusing::new(Step::Open, 0);
    let locks = ProjectLocks::on(dir.path().join(FOLDER), system.clone());
    let name = ProjectLocks::name(Path::new("/a.ncraft"), "");
    let mut passing = Passing::default();
    let held = locks.lock(&name, Duration::ZERO, &mut passing).unwrap().unwrap();
    assert!(locks.lock(&name, Duration::from_secs(3), &mut passing).unwrap().is_none());
    assert!(system.waited() >= Duration::from_secs(3));
    drop(held);
    system.left.store(100, Ordering::SeqCst);
    assert!(locks.lock(&name, Duration::ZERO, &mut passing).unwrap().is_some(), "half a second of refusals is still waited out");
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
                    let Some(guard) = locks.lock(&names[at], Duration::from_millis(20), &mut Passing::default()).unwrap() else { continue };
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
