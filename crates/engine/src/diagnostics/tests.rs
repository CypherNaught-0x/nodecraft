use super::*;
use std::path::Path;

const NOW: u64 = 1_766_412_191; // 2025-12-22T14:03:11Z

/// A log in `settings`, on a computer where the person's home is `/Users/maria.k`.
fn log_in(settings: &Path, now: u64, pid: u32) -> Diagnostics {
    let log = Diagnostics::default();
    log.keep_files_at(Some(settings), Redactor::new(Some(settings), Some(Path::new("/Users/maria.k"))), now, pid);
    log
}

fn text(log: &Diagnostics) -> String {
    log.report(None)["text"].as_str().unwrap().to_owned()
}

fn file(log: &Diagnostics) -> String {
    std::fs::read_to_string(log.log_file().unwrap()).unwrap()
}

#[test]
fn a_line_says_when_how_bad_and_where_and_nothing_private() {
    let settings = tempfile::tempdir().unwrap();
    let log = log_in(settings.path(), NOW, 1);
    log.record_at(NOW + 5, Severity::Info, "nodecraft_ui_egui::app", "settings: in memory");
    let key = ["sk-", "ant-", "api03-Rt5yUi8oPa2sDf4gHj6kLz_xCv-bNm0QwE"].concat();
    log.record_at(NOW + 6, Severity::Error, "nodecraft_ui_egui::app::runs", &format!("refused {key} for \"a red fox\" in /Users/maria.k/Client/fox.ncraft"));
    let written = file(&log);
    assert!(written.contains("2025-12-22T14:03:16Z info nodecraft_ui_egui::app: settings: in memory\n"), "{written}");
    let line = "2025-12-22T14:03:17Z error nodecraft_ui_egui::app::runs: refused <hidden> for \"…\" in <path>";
    assert!(written.ends_with(&format!("{line}\n")), "{written}");
    let report = text(&log);
    assert!(report.contains(line), "{report}");
    assert!(!report.contains("in memory\n"), "only what went wrong is in the report: {report}");
    for private in ["maria", "fox", "Rt5y", "Client", &settings.path().to_string_lossy()] {
        assert!(!written.contains(private) && !report.contains(private), "{private}");
    }
}

#[test]
fn a_line_that_repeats_is_counted_and_a_flood_is_cut() {
    let settings = tempfile::tempdir().unwrap();
    let log = log_in(settings.path(), NOW, 1);
    for n in 0..50 {
        log.record_at(NOW + n / 25, Severity::Warning, "a", "the device is lost");
    }
    log.record_at(NOW + 2, Severity::Info, "a", "it is back");
    assert_eq!(file(&log).matches("device is lost").count(), 1);
    assert!(file(&log).contains("the line above came 50 times"));
    assert!(text(&log).contains("a: the device is lost (50 times)"));
    for n in 0..1000 {
        log.record_at(NOW + 20, Severity::Warning, "a", &format!("noise {n}"));
    }
    log.record_at(NOW + 40, Severity::Warning, "a", "quiet again");
    let written = file(&log);
    assert!(written.contains("noise 199\n") && !written.contains("noise 200\n"));
    assert!(written.contains("800 more lines came too fast and were left out"), "{written}");
    let report = log.report(None);
    assert_eq!(report["warnings"].as_array().unwrap().len(), MAX_LISTED);
    assert_eq!(report["warnings"][MAX_LISTED - 1]["message"], "quiet again");
    assert!(log.state().recent.len() <= MAX_RECENT);
}

#[test]
fn a_panic_is_noted_with_its_place_even_while_the_log_is_in_use() {
    let settings = tempfile::tempdir().unwrap();
    let log = log_in(settings.path(), NOW, 1);
    log.record_panic(
        NOW + 1,
        "byte index 3 is not a char boundary; it is inside 'ï' (bytes 2..4) of `naïve fox in the snow`",
        Some(("/Users/ci/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/epaint-0.36.0/src/text.rs", 12)),
        Some("main"),
    );
    let written = file(&log);
    assert!(written.contains("error nodecraft: panicked at epaint-0.36.0/src/text.rs:12 (thread main): byte index 3"), "{written}");
    assert!(!written.contains("fox") && !written.contains("/Users"), "{written}");
    // The same thread holds the log: it gives up rather than wait for itself.
    let held = log.state();
    log.record_panic(NOW + 3, "again", None, None);
    drop(held);
    assert!(!file(&log).contains("again"));
    log.record_panic(NOW + 3, "again", None, None);
    assert!(file(&log).contains("panicked at an unknown place (thread unnamed): again"));
}

#[test]
fn a_panic_that_comes_again_is_in_the_file_each_time() {
    let settings = tempfile::tempdir().unwrap();
    let log = log_in(settings.path(), NOW, 1);
    let panic = |at| log.record_panic(at, "index out of bounds", Some(("crates/engine/src/session.rs", 7)), Some("main"));
    panic(NOW + 1);
    panic(NOW + 18_000);
    let line = "error nodecraft: panicked at crates/engine/src/session.rs:7 (thread main): index out of bounds\n";
    assert!(file(&log).ends_with(&format!("2025-12-22T14:03:12Z {line}2025-12-22T19:03:11Z {line}")), "{}", file(&log));
    // With every frame: once a second is enough to tell when it ended.
    for _ in 0..100 {
        panic(NOW + 18_001);
    }
    assert_eq!(file(&log).matches(line).count(), 3);
    let report = log.report(None);
    assert_eq!(report["warnings"].as_array().unwrap().len(), 1, "one line in the report");
    assert_eq!((report["warnings"][0]["times"].clone(), report["warnings"][0]["time"].clone()), (json!(102), json!("2025-12-22T19:03:12Z")));
}

#[test]
fn a_crash_is_reported_though_another_window_closed_since_it_started() {
    let settings = tempfile::tempdir().unwrap();
    let first = log_in(settings.path(), NOW, 1);
    let second = log_in(settings.path(), NOW + 300, 2);
    second.close();
    drop(second);
    first.record_panic(NOW + 3_600, "index out of bounds", None, Some("main"));
    drop(first);
    let next = log_in(settings.path(), NOW + 3_700, 3);
    let report = text(&next);
    assert!(report.contains("\nThe session before (last line 2025-12-22T15:03:11Z) didn't close normally. Its last warnings:\n"), "{report}");
    assert!(report.contains("panicked at an unknown place (thread main): index out of bounds"), "{report}");
}

#[test]
fn a_log_nothing_writes_to_doesn_t_claim_there_were_no_warnings() {
    let log = Diagnostics::default();
    let report = log.report(None);
    let text = report["text"].as_str().unwrap();
    assert!(text.ends_with("\nLog: only the desktop app keeps one\n\nWarnings aren't collected here.\n"), "{text}");
    assert_eq!((report["warnings"].clone(), report["log"].clone()), (Value::Null, json!({"written": false, "problem": null})));
    // Once something does, an empty list means that nothing went wrong.
    log.keep_files(None);
    let report = log.report(None);
    assert!(report["text"].as_str().unwrap().contains("No warnings since NodeCraft started."));
    assert_eq!(report["warnings"], json!([]));
    log.set_unused();
    assert_eq!(log.report(None)["warnings"], Value::Null);
}

#[test]
fn a_panic_s_file_is_named_without_the_builder_s_folders() {
    for (file, want) in [
        ("crates/engine/src/session.rs", "crates/engine/src/session.rs"),
        ("/Users/maria.k/NodeCraft/crates/engine/src/session.rs", "crates/engine/src/session.rs"),
        (r"D:\a\nodecraft\apps\nodecraft\src\main.rs", "apps/nodecraft/src/main.rs"),
        ("/home/ci/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wgpu-29.0.1/src/lib.rs", "wgpu-29.0.1/src/lib.rs"),
        ("/home/ci/.cargo/git/checkouts/craft-libs-d830b991a08c6c3d/8f5a283/crates/ui/src/lib.rs", "crates/ui/src/lib.rs"),
        ("/rustc/ab12cd34/library/core/src/str/mod.rs", "library/core/src/str/mod.rs"),
        ("/home/maria/x.rs", "x.rs"),
        ("", ""),
    ] {
        assert_eq!(source_file(file), want, "{file}");
    }
}

#[test]
fn the_next_session_tells_how_the_last_one_ended() {
    let settings = tempfile::tempdir().unwrap();
    let first = log_in(settings.path(), NOW, 1);
    assert!(!text(&first).contains("session before"));
    first.record_at(NOW, Severity::Info, "nodecraft_ui_egui", "all is well");
    first.record_at(NOW, Severity::Warning, "nodecraft_ui_egui", "the disk is slow");
    first.record_panic(NOW, "index out of bounds: the len is 3 but the index is 7", Some(("crates/ui-egui/src/app.rs", 120)), Some("main"));
    // Someone edited the file since.
    let path = first.log_file().unwrap();
    let mut edited = file(&first);
    edited.push_str("2025-12-22T14:09:00Z warning x: password=hunter2\nnot a line\n/Users/maria.k/x error y\n");
    drop(first);
    std::fs::write(path, edited).unwrap();

    let second = log_in(settings.path(), NOW + 60, 2);
    let report = text(&second);
    let (_, earlier) = report.split_once("The session before (last line 2025-12-22T14:09:00Z) didn't close normally. Its last warnings:\n").unwrap();
    assert!(earlier.contains("warning nodecraft_ui_egui: the disk is slow\n"), "{report}");
    assert!(
        earlier.contains("error nodecraft: panicked at crates/ui-egui/src/app.rs:120 (thread main): index out of bounds: the len is 3 but the index is 7\n"),
        "{report}"
    );
    for gone in ["hunter2", "maria", "not a line", "all is well"] {
        assert!(!report.contains(gone), "{gone}: {report}");
    }
    assert_eq!(second.report(None)["earlier"]["closed_normally"], false);
    assert_eq!(second.report(None)["earlier"]["last_line"], "2025-12-22T14:09:00Z");
    second.close();
    second.close();
    assert_eq!(file(&second).matches(CLOSED).count(), 1);
    // A thread that is still finishing doesn't make it a crash.
    second.record_at(NOW + 61, Severity::Info, "nodecraft_ui_egui", "a late line");
    drop(second);

    let third = log_in(settings.path(), NOW + 120, 3);
    assert!(text(&third).ends_with("The session before (last line 2025-12-22T14:04:12Z) closed normally, without warnings at its end.\n"), "{}", text(&third));
}

#[test]
fn without_a_folder_the_report_works_and_says_why() {
    let log = Diagnostics::default();
    log.keep_files(None);
    log.record(Severity::Warning, "a", "kept in memory");
    let report = log.report(Some("Apple M4 Pro (Metal)"));
    let text = report["text"].as_str().unwrap();
    assert!(text.contains("Graphics: Apple M4 Pro (Metal)\nFFmpeg: not checked\nLog: not written: NodeCraft has no settings folder here\n"), "{text}");
    assert!(text.contains("kept in memory"));
    assert_eq!(report["log"]["written"], false);
    assert!(log.log_file().unwrap_err().message.contains("no settings folder"));

    let blocked = tempfile::tempdir().unwrap();
    std::fs::write(blocked.path().join(files::FOLDER), "a file").unwrap();
    let log = log_in(blocked.path(), NOW, 1);
    let report = log.report(None);
    assert_eq!(report["log"], json!({"written": false, "problem": "something else is where the logs folder belongs"}));
    log.record(Severity::Error, "a", "still counted");
    assert!(self::text(&log).contains("still counted"));
}

#[test]
fn ffmpeg_is_named_by_a_well_known_folder_only() {
    let log = Diagnostics::default();
    for (path, want) in [(Some("/opt/homebrew/bin/ffmpeg"), "found in /opt/homebrew/bin"), (Some("/Users/maria.k/bin/ffmpeg"), "found"), (None, "not found")] {
        log.set_ffmpeg(path.map(Path::new));
        assert_eq!(log.report(None)["ffmpeg"], want);
    }
}

#[test]
fn times_are_calendar_times() {
    for (seconds, want) in [
        (0, "1970-01-01T00:00:00Z"),
        (951_782_400, "2000-02-29T00:00:00Z"),
        (951_868_799, "2000-02-29T23:59:59Z"),
        (NOW, "2025-12-22T14:03:11Z"),
        (1_798_761_599, "2026-12-31T23:59:59Z"),
        (4_107_542_400, "2100-03-01T00:00:00Z"),
        (u64::MAX, "9999-12-31T07:00:15Z"),
    ] {
        assert_eq!(stamp(seconds), want);
        assert!(is_stamp(want));
    }
    assert!(!is_stamp("2025-12-22 14:03:11Z") && !is_stamp("é"));
}

#[test]
fn the_system_s_version_is_read_from_its_file() {
    let plist = "<dict><key>ProductName</key><string>macOS</string><key>ProductVersion</key>\n\t<string>26.1</string></dict>";
    assert_eq!(logger::macos_version(plist).as_deref(), Some("macOS 26.1"));
    assert_eq!(logger::macos_version("<key>ProductVersion</key><string>26"), None);
    assert_eq!(
        logger::linux_name("ID=fedora\nPRETTY_NAME=\"Fedora Linux 43 (Workstation Edition)\"\n").as_deref(),
        Some("Fedora Linux 43 (Workstation Edition)")
    );
    assert_eq!(logger::linux_name("ID=x"), None);
    for (major, build, server, want) in [
        (10, 19_045, false, "Windows 10 (build 19045)"),
        (10, 22_000, false, "Windows 11 (build 22000)"),
        (10, 26_100, false, "Windows 11 (build 26100)"),
        (10, 20_348, true, "Windows Server (build 20348)"),
        (12, 30_000, false, "Windows 12 (build 30000)"),
    ] {
        let name = logger::windows_name(major, build, server);
        assert_eq!(name, want);
        assert_eq!(Redacted::system_name(&name).unwrap().as_str(), want, "the report shows it as it is");
    }
}
