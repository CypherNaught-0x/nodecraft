//! The process's own logger and panic hook (rec-6), in a process of their own: both can be set
//! only once.
use nodecraft_engine::diagnostics::{self, Diagnostics, files::FOLDER};
use serde_json::json;
use std::path::Path;
use std::sync::OnceLock;

/// The process's log, and the settings folder it is in.
fn log() -> &'static (tempfile::TempDir, Diagnostics) {
    static LOG: OnceLock<(tempfile::TempDir, Diagnostics)> = OnceLock::new();
    LOG.get_or_init(|| {
        let settings = tempfile::tempdir().unwrap();
        let log = diagnostics::install(Some(settings.path()));
        (settings, log)
    })
}
fn written(settings: &Path) -> String {
    std::fs::read_dir(settings.join(FOLDER))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "log"))
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect()
}

/// #1241: a project whose lock file the system refuses opens read-only. What opened it, whoever asks
/// for the file's status later, and the log are told why, and the log not which project.
#[test]
fn a_refused_lock_file_is_the_reason_in_the_result_the_status_and_the_log() {
    use nodecraft_engine::Session;
    use nodecraft_format::{AssetStore, NativeStorage, Snapshot, encode};
    let (settings, _) = log();
    let dir = tempfile::tempdir().unwrap();
    let id = nodecraft_types::ProjectId::from_bytes([12; 16]);
    let snapshot = || Snapshot { project: nodecraft_graph::Project::new(id, "Harbour").unwrap(), assets: AssetStore::default(), epoch: 0 };
    let project = dir.path().join("secret-harbour.ncraft");
    std::fs::write(&project, encode(&snapshot()).unwrap()).unwrap();
    let before = std::fs::read(&project).unwrap();
    // A file is where the folder of lock files should be, which every system refuses, for every account.
    let locks = dir.path().join("locks");
    std::fs::write(&locks, b"").unwrap();
    let storage = NativeStorage::with_locks(dir.path().join("recovery"), locks.clone()).unwrap();
    let mut session = Session::with_storage(snapshot(), Box::new(storage)).unwrap();
    let open = json!({"location": project.to_str().unwrap(), "discard_dirty": true});
    let opened = session.dispatch("file.open", &open).unwrap();
    let reason = &opened["read_only_reason"];
    assert_eq!((&opened["opened"], &opened["read_only"]), (&json!(true), &json!(true)));
    assert_eq!((&reason["code"], &reason["cause"], &reason["every_project"]), (&json!("lock_refused"), &json!("misplaced"), &json!(true)));
    let number = reason["os_error"].as_i64().expect("the system's own number");
    let message = reason["message"].as_str().unwrap();
    assert!(message.contains("lock files") && message.contains("use Save a copy"), "{message}");
    assert_eq!(&session.dispatch("file.status", &json!({})).unwrap()["read_only_reason"], reason);
    // Saving says it too, and that Save as is no way out without locks; nothing is written.
    let refused = session.dispatch("file.save", &json!({})).unwrap_err().message;
    assert_eq!(refused, format!("this project is read-only. {message}"));
    let elsewhere = dir.path().join("elsewhere.ncraft");
    let refused = session.dispatch("file.save_as", &json!({"location": elsewhere.to_str().unwrap()})).unwrap_err().message;
    assert!(refused.contains(&format!("(os error {number})")) && refused.contains("Nothing was saved") && refused.contains("use Save a copy"), "{refused}");
    assert!(!elsewhere.exists() && std::fs::read(&project).unwrap() == before);

    let log = written(settings.path());
    let line = format!("project opened read-only: lock refused: misplaced, os error {number}, for every project");
    assert!(log.lines().any(|told| told.contains("warning") && told.ends_with(&line)), "{log}");
    assert!(!log.contains("arbour") && !log.contains(".ncraft") && !log.contains(dir.path().to_str().unwrap()), "{log}");

    // With the folder back, opening it again takes the lock, and nothing gives a reason any more.
    std::fs::remove_file(&locks).unwrap();
    assert_eq!(session.dispatch("file.open", &open).unwrap()["read_only"], false);
    let status = session.dispatch("file.status", &json!({})).unwrap();
    assert_eq!((&status["read_only"], &status["read_only_reason"]), (&json!(false), &json!(null)));
}

#[test]
fn log_macros_and_panics_reach_the_file_without_what_is_private() {
    let (settings, log) = log();
    let key = ["sk-", "proj-", "Qm7xT2vLr9KpZ4bWn8YcA1sD3fG5hJ7kL9"].concat();
    let prompt = "a red fox in the snow";
    let signed = format!("https://bucket.s3.example.com/fox.png?X-Amz-Signature={key}");
    log::info!(target: "nodecraft_ui_egui::app", "recovery: recovered {} changes", 3);
    log::warn!("run failed: the prompt {prompt:?} was refused by {key}");
    log::error!("can't fetch {signed}");
    log::debug!("not kept");
    log::info!(target: "wgpu_core::device", "another crate's chatter");
    log::warn!(target: "wgpu_core::device", "another crate's warning");
    let line = line!() + 2;
    let panicked = std::thread::Builder::new().name("nodecraft-test".into()).spawn(move || {
        assert!(std::hint::black_box(false), "refused {prompt:?} with {key} in {}", "/Users/maria/fox.ncraft");
    });
    assert!(panicked.unwrap().join().is_err());

    let written = written(settings.path());
    let report = log.report(None)["text"].as_str().unwrap().to_owned();
    assert!(written.contains("info nodecraft_ui_egui::app: recovery: recovered 3 changes"), "{written}");
    assert!(written.contains("warning desktop_log: run failed: the prompt \"…\" was refused by <hidden>"), "{written}");
    assert!(written.contains("error desktop_log: can't fetch https://bucket.s3.example.com/…"), "{written}");
    assert!(written.contains("warning wgpu_core::device: another crate's warning"), "{written}");
    assert!(
        written.contains(&format!("panicked at crates/engine/tests/desktop_log.rs:{line} (thread nodecraft-test): refused \"…\" with <hidden> in <path>")),
        "{written}"
    );
    for text in [&written, &report] {
        for private in ["fox", "snow", "Qm7x", "Signature", "maria", "not kept", "chatter"] {
            assert!(!text.contains(private), "{private} is in {text}");
        }
    }
    assert!(report.contains("panicked at crates/engine/tests/desktop_log.rs"), "{report}");
    // Once only: another caller gets the same log, wherever it asks for it.
    let elsewhere = tempfile::tempdir().unwrap();
    let again = diagnostics::install(Some(elsewhere.path()));
    assert_eq!(again.log_file().unwrap(), log.log_file().unwrap());
    assert!(!elsewhere.path().join(FOLDER).exists());
}
