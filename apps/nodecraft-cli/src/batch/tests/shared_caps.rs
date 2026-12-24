//! The caps saved in the app hold for `nodecraft-cli` too, also when several of them run at once
//! (#1239). The others are real processes: this test binary, started again for [`child`] alone.
use super::*;
use nodecraft_engine::spending::Outside;
use nodecraft_engine::spending::record::SpendingRecord;
use nodecraft_provider_testkit::mock::{MockModel, MockOutput, MockProvider};
use nodecraft_types::ErrorKind;
use std::process::{Child, Command, Stdio};

const CHILD: &str = "NODECRAFT_TEST_SPENDING_CHILD";
/// What one of [`prompted`]'s pictures costs, in micros.
const PICTURE: u64 = 60_000;

fn save_caps(settings: &Path, caps: &str) {
    std::fs::create_dir_all(settings).unwrap();
    std::fs::write(settings.join("config.toml"), format!("schema_version = 2\n[budgets]\n{caps}\n")).unwrap();
}

fn spent(settings: &Path) -> u64 {
    let spent: Outside = SpendingRecord::look(settings).unwrap();
    spent.total.get(&Currency::USD).map_or(0, |money| money.micros)
}

/// Runs `rows` in `dir`, held to the caps saved in `settings`, and returns the report.
fn run(dir: &Path, settings: &Path, rows: &[Vec<&str>], ignore: bool, provider: Arc<dyn nodecraft_providers::Provider>) -> Result<Value, Error> {
    let mut config = paid_config(dir);
    config.options.yes = true;
    config.keep_going = true;
    let (target, rows) = prompted(dir, &config, rows);
    let spend = Spend::in_folder(settings, ignore).unwrap();
    execute(&config, &target, &rows, &mut |_| Ok(Arc::clone(&provider)), &spend)
}

fn paints() -> MockProvider {
    MockProvider::new("fal", [("fal-ai/ideogram/v3".into(), MockModel::new(MockOutput::Image))])
}

/// What a child process does; nothing in an ordinary test run.
#[test]
fn child() {
    let Some(settings) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
    let dir = tempfile::tempdir().unwrap();
    if std::env::var_os("NODECRAFT_TEST_NEVER_DONE").is_some() {
        run(dir.path(), &settings, &[vec!["slow owl"]], false, Arc::new(ByPrompt::default())).unwrap();
        return;
    }
    let mock = paints();
    let report = run(dir.path(), &settings, &[vec!["a"], vec!["b"], vec!["c"], vec!["d"], vec!["e"]], false, Arc::new(mock.clone())).unwrap();
    let done = report["rows"].as_array().unwrap().iter().filter(|row| row["status"] == "done").count();
    assert_eq!(mock.requests().len(), done, "a refused row sends nothing: {report}");
    println!("made={done};");
}

fn start(settings: &Path, never_done: bool) -> Child {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "batch::tests::shared_caps::child", "--nocapture"]).env(CHILD, settings).stdout(Stdio::piped()).stderr(Stdio::piped());
    if never_done {
        command.env("NODECRAFT_TEST_NEVER_DONE", "1");
    }
    command.spawn().unwrap()
}

#[test]
fn several_programs_at_once_never_pass_a_saved_cap_together() {
    let dir = tempfile::tempdir().unwrap();
    // Room for eleven pictures and a half, and twenty asked for.
    save_caps(dir.path(), "total_usd_cents = 69");
    let children: Vec<Child> = (0..4).map(|_| start(dir.path(), false)).collect();
    let mut made = 0;
    for child in children {
        let output = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
        made += text.split("made=").nth(1).unwrap().split(';').next().unwrap().parse::<u64>().unwrap();
    }
    assert_eq!(made, 11, "as many as the cap has room for, and not one more");
    assert_eq!(spent(dir.path()), 11 * PICTURE);
}

#[test]
fn a_killed_program_keeps_counting_what_it_had_sent() {
    let dir = tempfile::tempdir().unwrap();
    save_caps(dir.path(), "total_usd_cents = 11");
    let mut child = start(dir.path(), true);
    let until = Instant::now() + Duration::from_secs(120);
    while spent(dir.path()) == 0 {
        assert!(Instant::now() < until && child.try_wait().unwrap().is_none(), "it never sent its job");
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(spent(dir.path()), PICTURE, "it may have been charged");
    let out = tempfile::tempdir().unwrap();
    let mock = paints();
    let refused = run(out.path(), dir.path(), &[vec!["fox"]], false, Arc::new(mock.clone())).unwrap_err();
    assert!(refused.kind == ErrorKind::Budget && refused.message.contains("total budget"), "{refused:?}");
    assert!(mock.requests().is_empty());
}

#[test]
fn a_saved_cap_is_passed_only_with_the_flag_and_counts_all_the_same() {
    let dir = tempfile::tempdir().unwrap();
    save_caps(dir.path(), "total_usd_cents = 5");
    let mock = paints();
    let out = tempfile::tempdir().unwrap();
    let refused = run(out.path(), dir.path(), &[vec!["fox"]], false, Arc::new(mock.clone())).unwrap_err();
    assert!(refused.kind == ErrorKind::Budget && refused.message.contains("total budget"), "{refused:?}");
    assert!(mock.requests().is_empty());
    assert_eq!(spent(dir.path()), 0);
    let ran = run(out.path(), dir.path(), &[vec!["fox"]], true, Arc::new(mock.clone())).unwrap();
    assert_eq!(ran["rows"][0]["status"], "done", "{ran}");
    assert_eq!(spent(dir.path()), PICTURE, "it is recorded for the other programs");
}

#[test]
fn caps_that_cant_be_read_refuse_paid_rows_before_any_runs() {
    let dir = tempfile::tempdir().unwrap();
    for text in ["", "[budgets\n", "schema_version = 999\n[budgets]\ntotal_usd_cents = 500\n"] {
        std::fs::write(dir.path().join("config.toml"), text).unwrap();
        let mock = paints();
        let out = tempfile::tempdir().unwrap();
        let error = run(out.path(), dir.path(), &[vec!["fox"]], false, Arc::new(mock.clone())).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Budget);
        assert!(error.message.contains("config.toml") && error.message.contains("--ignore-budgets"), "{}", error.message);
        assert!(!error.message.contains(dir.path().to_str().unwrap()), "{}", error.message);
        assert!(mock.requests().is_empty());
        run(out.path(), dir.path(), &[vec!["fox"]], true, Arc::new(mock.clone())).unwrap();
        assert_eq!(mock.requests().len(), 1);
    }
}

/// The record can't be written: with a saved cap nothing may be sent, since no other program would
/// count it.
#[test]
fn a_record_that_cant_be_written_refuses_under_a_cap_and_only_then() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("spending"), b"in the way").unwrap();
    let out = tempfile::tempdir().unwrap();
    let mock = paints();
    let free = run(out.path(), dir.path(), &[vec!["fox"]], false, Arc::new(mock.clone())).unwrap();
    assert_eq!(free["rows"][0]["status"], "done", "{free}");
    save_caps(dir.path(), "total_usd_cents = 500");
    let refused = run(out.path(), dir.path(), &[vec!["owl"]], false, Arc::new(mock.clone())).unwrap();
    assert_eq!(refused["rows"][0]["status"], "failed", "{refused}");
    assert_eq!(mock.requests().len(), 1);
}

#[test]
fn max_total_only_tightens_what_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    save_caps(dir.path(), "total_usd_cents = 6");
    let mut config = paid_config(dir.path());
    config.options.yes = true;
    config.keep_going = true;
    config.max_total = Some(("USD".into(), 1_000_000));
    let (target, rows) = prompted(dir.path(), &config, &[vec!["fox"], vec!["owl"]]);
    let mock = paints();
    let spend = Spend::in_folder(dir.path(), false).unwrap();
    let report = execute(&config, &target, &rows, &mut |_| Ok(Arc::new(mock.clone()) as Arc<dyn nodecraft_providers::Provider>), &spend).unwrap();
    assert_eq!((&report["rows"][0]["status"], &report["rows"][1]["status"]), (&json!("done"), &json!("failed")), "{report}");
    assert_eq!(mock.requests().len(), 1);
}

#[test]
fn a_quote_is_checked_against_the_saved_caps_and_writes_nothing() {
    let settings = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let config = paid_config(dir.path());
    let (target, rows) = prompted(dir.path(), &config, &[vec!["fox"]]);
    let mock = paints();
    let mut quoted = |caps: &str| {
        save_caps(settings.path(), caps);
        let mut session = session(&target, &rows[0], Services::default()).unwrap();
        let wanted = targets(&session, &target).unwrap();
        crate::quote::prepare(&mut session, target.canvas, &wanted, &mut |_| Ok(Arc::new(mock.clone()) as Arc<dyn nodecraft_providers::Provider>)).unwrap();
        crate::run::show_caps_in(&mut session, Ok(settings.path().to_path_buf()));
        crate::quote::quote(&mut session, target.canvas, &wanted).unwrap()
    };
    let refused = quoted("total_usd_cents = 5");
    assert_eq!(refused["allowed"], false, "{refused}");
    assert!(refused["blocks"].to_string().contains("total budget"), "{refused}");
    assert_eq!(quoted("total_usd_cents = 6")["allowed"], true);
    assert_eq!(std::fs::read_dir(settings.path()).unwrap().count(), 1, "only the settings themselves");
}
