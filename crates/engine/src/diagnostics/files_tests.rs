use super::*;

const NOW: u64 = 1_766_412_191; // 2025-12-22T14:03:11Z

fn names(settings: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(settings.join(FOLDER)).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn read(settings: &Path, name: &str) -> String {
    std::fs::read_to_string(settings.join(FOLDER).join(name)).unwrap()
}

#[test]
fn a_session_keeps_its_first_and_last_two_files_and_no_more() {
    let settings = tempfile::tempdir().unwrap();
    let (mut log, tail) = LogFiles::start(settings.path(), NOW, 42).unwrap();
    assert!(tail.is_none());
    let line = "x".repeat(1023);
    let lines = FILE_BYTES / 1024 * 5;
    for n in 0..lines {
        log.append(&format!("{n:08}{}", &line[8..])).unwrap();
    }
    let session = "nodecraft-2025-12-22T14-03-11Z-42";
    assert_eq!(
        names(settings.path()),
        [format!("{session}.4.log"), format!("{session}.5.log"), format!("{session}.lock"), format!("{session}.log")],
        "five files' worth was written"
    );
    for name in names(settings.path()).iter().filter(|name| name.ends_with(".log")) {
        assert_eq!(std::fs::metadata(settings.path().join(FOLDER).join(name)).unwrap().len(), FILE_BYTES, "{name}");
    }
    assert!(read(settings.path(), &format!("{session}.log")).starts_with("00000000x"));
    assert!(read(settings.path(), &format!("{session}.5.log")).contains(&format!("\n{:08}x", lines - 1)));
    assert_eq!(log.path(), settings.path().join(FOLDER).join(format!("{session}.5.log")));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&settings.path().join(FOLDER)), mode(&log.path())), (0o700, 0o600), "only for its owner");
    }
    drop(log);
    let (_next, tail) = LogFiles::start(settings.path(), NOW + 1, 43).unwrap();
    assert!(
        tail.unwrap().ends_with(&format!("{}\n", &line[8..])) && !names(settings.path()).contains(&format!("{session}.lock")),
        "the next session read its end"
    );
}

#[test]
fn starting_removes_old_sessions_and_nothing_else() {
    let settings = tempfile::tempdir().unwrap();
    let dir = settings.path().join(FOLDER);
    // The oldest still runs, in another window.
    let (mut running, _) = LogFiles::start(settings.path(), NOW, 1).unwrap();
    running.append("still here").unwrap();
    for n in 1..=12u32 {
        let (mut log, _) = LogFiles::start(settings.path(), NOW + u64::from(n), 100 + n).unwrap();
        log.append(&format!("done {n}")).unwrap();
    }
    // Not the log's, however close the name: a person's files and things that aren't files.
    let kept = [
        "notes.log",
        "nodecraft-.log",
        "nodecraft-2025-12-22T14-03-12Z-101.1.log",
        "nodecraft-2025-12-22T14-03-12Z-101.log.txt",
        "nodecraft-2025-12-22-101.log",
    ];
    for name in kept {
        std::fs::write(dir.join(name), "mine").unwrap();
    }
    std::fs::create_dir(dir.join("nodecraft-2000-01-01T00-00-00Z-1.log")).unwrap();
    let outside = settings.path().join("outside.txt");
    std::fs::write(&outside, "mine").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, dir.join("nodecraft-2000-01-01T00-00-01Z-1.log")).unwrap();

    let (_log, tail) = LogFiles::start(settings.path(), NOW + 100, 500).unwrap();
    assert_eq!(tail.unwrap(), "done 12\n", "the newest that has ended");
    let sessions = sessions(&dir);
    assert_eq!(sessions.len(), KEEP + 1, "the ten newest and the one that runs: {sessions:?}");
    assert_eq!(sessions.first().unwrap(), "nodecraft-2025-12-22T14-03-11Z-1");
    assert_eq!(sessions.last().unwrap(), "nodecraft-2025-12-22T14-04-51Z-500");
    assert_eq!(read(settings.path(), "nodecraft-2025-12-22T14-03-11Z-1.log"), "still here\n");
    for name in kept {
        assert_eq!(read(settings.path(), name), "mine");
    }
    assert!(dir.join("nodecraft-2000-01-01T00-00-00Z-1.log").is_dir());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "mine");
}

#[test]
fn a_crashed_session_s_end_is_read_back_and_a_running_one_s_isn_t() {
    let settings = tempfile::tempdir().unwrap();
    let dir = settings.path().join(FOLDER);
    let (mut crashed, _) = LogFiles::start(settings.path(), NOW, 1).unwrap();
    for n in 0..4000 {
        crashed.append(&format!("line {n} é")).unwrap();
    }
    // As after a crash: the lock file stays, and nobody holds it.
    drop(crashed);
    assert!(lock_path(&dir, "nodecraft-2025-12-22T14-03-11Z-1").exists());
    let (_running, tail) = LogFiles::start(settings.path(), NOW + 1, 2).unwrap();
    let text = tail.unwrap();
    assert!(text.ends_with("line 3999 é\n") && text.starts_with("line "), "{:?}", &text[..40]);
    assert!(text.len() as u64 <= TAIL_BYTES);
    let (_third, tail) = LogFiles::start(settings.path(), NOW + 2, 3).unwrap();
    assert!(tail.unwrap().ends_with("line 3999 é\n"), "the second still runs");
    // Two sessions of one process id in the same second each get files of their own.
    let (_fourth, _) = LogFiles::start(settings.path(), NOW + 2, 3).unwrap();
    assert!(dir.join("nodecraft-2025-12-22T14-03-14Z-3.log").exists());
}

/// A session's log with `lines` in it.
fn session(settings: &Path, now: u64, pid: u32, lines: &[&str]) -> (LogFiles, Option<String>) {
    let (mut log, tail) = LogFiles::start(settings, now, pid).unwrap();
    for line in lines {
        log.append(line).unwrap();
    }
    // So that the next write is a later one, however coarse the file system's times are.
    std::thread::sleep(Duration::from_millis(20));
    (log, tail)
}

const CLOSED_LINE: &str = "2025-12-22T14:10:00Z info nodecraft: NodeCraft closed";

#[test]
fn a_crash_is_told_whichever_window_started_or_ended_last() {
    // The window that crashes started first; another opened and closed since.
    let settings = tempfile::tempdir().unwrap();
    let (mut first, _) = session(settings.path(), NOW, 1, &["first started"]);
    let (second, tail) = session(settings.path(), NOW + 300, 2, &[CLOSED_LINE]);
    assert_eq!(tail, None, "the only other session runs");
    drop(second);
    first.append("first panicked").unwrap();
    drop(first);
    let (third, tail) = session(settings.path(), NOW + 600, 3, &[CLOSED_LINE]);
    assert_eq!(tail.unwrap(), "first started\nfirst panicked\n");
    drop(third);
    let (_fourth, tail) = session(settings.path(), NOW + 900, 4, &[]);
    assert_eq!(tail.unwrap(), format!("{CLOSED_LINE}\n"), "a crash is told once");

    // The other window outlives the crash, and it left no word of it.
    let settings = tempfile::tempdir().unwrap();
    let (first, _) = session(settings.path(), NOW, 1, &["first started"]);
    let (mut second, _) = session(settings.path(), NOW + 300, 2, &["second started"]);
    drop(first);
    second.append(CLOSED_LINE).unwrap();
    drop(second);
    let (_third, tail) = session(settings.path(), NOW + 600, 3, &[]);
    assert_eq!(tail.unwrap(), "first started\n");
}

#[test]
fn of_sessions_that_all_closed_the_last_to_write_is_told() {
    let settings = tempfile::tempdir().unwrap();
    let (mut first, _) = session(settings.path(), NOW, 1, &["first started"]);
    let (second, _) = session(settings.path(), NOW + 300, 2, &["second started", CLOSED_LINE]);
    drop(second);
    first.append(CLOSED_LINE).unwrap();
    drop(first);
    let (_third, tail) = session(settings.path(), NOW + 600, 3, &[]);
    assert_eq!(tail.unwrap(), format!("first started\n{CLOSED_LINE}\n"));
}

#[test]
fn a_session_that_never_started_hides_no_crash() {
    let settings = tempfile::tempdir().unwrap();
    let dir = settings.path().join(FOLDER);
    let (crashed, _) = session(settings.path(), NOW, 1, &["crashed"]);
    drop(crashed);
    // Its log can't be made, as on a full disk. The crash is still to be told then.
    std::fs::create_dir(dir.join("nodecraft-2025-12-22T14-03-12Z-2.log")).unwrap();
    assert!(LogFiles::start(settings.path(), NOW + 1, 2).is_err());
    assert!(!lock_path(&dir, "nodecraft-2025-12-22T14-03-12Z-2").exists(), "it leaves nothing behind");
    // One that got no further than its lock.
    std::fs::write(dir.join("nodecraft-2025-12-22T14-03-13Z-3.lock"), "").unwrap();
    let (_next, tail) = session(settings.path(), NOW + 3, 4, &[]);
    assert_eq!(tail.unwrap(), "crashed\n");
    assert!(dir.join("nodecraft-2025-12-22T14-03-13Z-3.lock").exists(), "it may only be starting");
}

#[test]
fn a_folder_that_can_t_be_used_is_an_error() {
    let settings = tempfile::tempdir().unwrap();
    std::fs::write(settings.path().join(FOLDER), "a file").unwrap();
    assert!(LogFiles::start(settings.path(), NOW, 1).is_err());
    #[cfg(unix)]
    {
        let linked = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(target.path(), linked.path().join(FOLDER)).unwrap();
        assert!(LogFiles::start(linked.path(), NOW, 1).is_err(), "a link could lead the clean-up elsewhere");
        assert_eq!(std::fs::read_dir(target.path()).unwrap().count(), 0);
    }
}

#[test]
fn only_names_the_log_writes_are_its_own() {
    let session = "nodecraft-2025-12-22T14-03-11Z-42";
    assert_eq!(parse(&format!("{session}.log")), Some((session, Some(1))));
    assert_eq!(parse(&format!("{session}.12.log")), Some((session, Some(12))));
    assert_eq!(parse(&format!("{session}.lock")), Some((session, None)));
    for other in [
        "",
        ".log",
        "nodecraft-é.log",
        "x.log",
        "nodecraft-2025-12-22T14:03:11Z-42.log",
        "nodecraft-2025-12-22T14-03-11Z-.log",
        "nodecraft-2025-12-22T14-03-11Z-4a.log",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([
        format!("{session}.0.log"),
        format!("{session}.1.log"),
        format!("{session}.02.log"),
        format!("{session}.99999999999.log"),
        format!("{session}.2.lock"),
    ]) {
        assert_eq!(parse(&other), None, "{other:?}");
    }
}
