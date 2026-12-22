//! The process's own logger and panic hook (rec-6), in a process of their own: both can be set
//! only once.
use nodecraft_engine::diagnostics::{self, files::FOLDER};

#[test]
fn log_macros_and_panics_reach_the_file_without_what_is_private() {
    let settings = tempfile::tempdir().unwrap();
    let log = diagnostics::install(Some(settings.path()));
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

    let written: String = std::fs::read_dir(settings.path().join(FOLDER))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "log"))
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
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
