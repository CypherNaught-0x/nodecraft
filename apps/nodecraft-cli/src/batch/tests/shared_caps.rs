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

/// Bills every request, and says so on stderr. The reply about a prompt that starts with "lost" doesn't come
/// back, and it would bill a key it knows again.
#[derive(Default)]
struct Lossy {
    billed: std::sync::atomic::AtomicUsize,
    /// The idempotency keys it was sent.
    keys: std::sync::Mutex<Vec<String>>,
    /// Says that it would not bill a key it knows again.
    knows_keys: bool,
    /// Every reply comes back.
    reliable: bool,
}
const BILLED: &str = "the provider billed it";
impl nodecraft_providers::Provider for Lossy {
    fn id(&self) -> &str {
        "fal"
    }
    fn retry_ambiguous_submit(&self) -> bool {
        self.knows_keys
    }
    fn submit<'a>(
        &'a self,
        job: &'a nodecraft_providers::ProviderJob,
    ) -> nodecraft_providers::BoxFuture<'a, Result<nodecraft_providers::Submission, nodecraft_providers::ProviderError>> {
        use nodecraft_providers::{Completed, ErrorKind as Kind, JobInput, Output, ProviderError, Submission};
        self.billed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.keys.lock().unwrap().push(job.idempotency_key.clone());
        eprintln!("{BILLED}");
        let lost = !self.reliable && job.inputs.iter().any(|input| matches!(input, JobInput::Text { text, .. } if text.starts_with("lost")));
        Box::pin(async move {
            if lost {
                return Err(ProviderError::new(Kind::Network, "the connection dropped"));
            }
            let png = picture("a fox");
            Ok(Submission::Finished(Completed::new(vec![Output::Bytes { mime: "image/png".into(), bytes: png.into() }])))
        })
    }
    fn poll<'a>(
        &'a self,
        _: &'a nodecraft_providers::JobHandle,
    ) -> nodecraft_providers::BoxFuture<'a, Result<nodecraft_providers::JobProgress, nodecraft_providers::ProviderError>> {
        Box::pin(async { Err(nodecraft_providers::ProviderError::new(nodecraft_providers::ErrorKind::NotFound, "no such job")) })
    }
    fn cancel<'a>(&'a self, _: &'a nodecraft_providers::JobHandle) -> nodecraft_providers::BoxFuture<'a, Result<(), nodecraft_providers::ProviderError>> {
        Box::pin(async { Ok(()) })
    }
}

/// What `quote` says in a program of its own: the quote, and the same in words.
fn quoted(settings: &Path) -> (Value, String) {
    quoted_as(settings, false, false)
}

/// The same with `--from-here`, and with `--bypass` for the card itself.
fn quoted_as(settings: &Path, from_here: bool, bypassed: bool) -> (Value, String) {
    let dir = tempfile::tempdir().unwrap();
    let config = paid_config(dir.path());
    let (target, rows) = prompted(dir.path(), &config, &[vec!["fox"]]);
    let mut session = session(&target, &rows[0], Services::default()).unwrap();
    let wanted = targets(&session, &target).unwrap();
    if bypassed {
        session.dispatch("node.bypass_set", &json!({"canvas": target.canvas, "nodes": wanted, "bypassed": true})).unwrap();
    }
    let cards = || if from_here { crate::quote::Cards::FromHere(&wanted) } else { (&wanted).into() };
    crate::quote::prepare(&mut session, target.canvas, cards(), &mut |_| Ok(Arc::new(paints()) as Arc<dyn nodecraft_providers::Provider>)).unwrap();
    crate::run::show_caps_in(&mut session, Ok(settings.to_path_buf()));
    let quote = crate::quote::quote(&mut session, target.canvas, cards()).unwrap();
    let text = crate::quote::quote_text(&session, target.canvas, &quote);
    (quote, text)
}

const WARNED: &str = "1 request of the last run may already have been charged without bringing a result. It is sent anew, and charged again: look in your account at the provider first";

fn files(settings: &Path) -> std::collections::BTreeSet<std::ffi::OsString> {
    std::fs::read_dir(settings.join("spending")).unwrap().map(|entry| entry.unwrap().file_name()).collect()
}

/// Each `run` is a program of its own, and the next one learns from the common record what the last one may
/// have been charged for (#1264): a price says so, and a run before it sends anything.
#[test]
fn a_request_an_earlier_program_lost_is_warned_of_before_it_is_bought_again() {
    let settings = tempfile::tempdir().unwrap();
    save_caps(settings.path(), "total_usd_cents = 500");
    assert_eq!(quoted(settings.path()).0["may_pay_again"], json!([]));
    let out = tempfile::tempdir().unwrap();
    let provider = Arc::new(Lossy::default());
    // The row after the lost one doesn't make up for it: they are the parts of one run.
    let report = run(out.path(), settings.path(), &[vec!["lost fox"], vec!["an owl"]], false, provider.clone()).unwrap();
    assert_eq!((&report["rows"][0]["status"], &report["rows"][1]["status"]), (&json!("failed"), &json!("done")), "{report}");
    assert_eq!(provider.billed.load(std::sync::atomic::Ordering::SeqCst), 2);

    let before = files(settings.path());
    let (quote, text) = quoted(settings.path());
    assert_eq!(quote["may_pay_again"][0]["requests"], 1, "{quote}");
    assert!(text.contains(WARNED), "{text}");
    // From the card on it is the same card, and a bypassed one buys nothing.
    for bypassed in [false, true] {
        let (quote, text) = quoted_as(settings.path(), true, bypassed);
        let warns = (quote["may_pay_again"] != json!([]), text.contains(WARNED));
        assert_eq!(warns, (!bypassed, !bypassed), "bypassed {bypassed}: {text}");
    }
    assert_eq!(files(settings.path()), before, "a price changes nothing");

    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "batch::tests::shared_caps::child", "--nocapture"]).env(CHILD, settings.path()).env("NODECRAFT_TEST_PAYS_AGAIN", "1");
    let output = command.output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    let (warned, billed) = (said.find(WARNED), said.find(BILLED));
    assert!(warned.is_some() && warned < billed, "before anything is sent: {said}");
    assert_eq!(spent(settings.path()), 3 * PICTURE, "the lost one goes on counting");
    // It has its result now, so nothing is owed any more.
    let (quote, text) = quoted(settings.path());
    assert!(quote["may_pay_again"] == json!([]) && !text.contains("charged again"), "{text}");
}

/// The provider's key is another one by the next run, as when it was changed in the app or the keychain. A
/// program of its own never asks under a key an earlier one used: whichever account is asked, it buys anew,
/// says so first, and each request that may have been charged counts once.
#[test]
fn what_was_lost_with_another_key_is_never_asked_for_under_the_old_one() {
    for knows_keys in [false, true] {
        let settings = tempfile::tempdir().unwrap();
        save_caps(settings.path(), "total_usd_cents = 500");
        let accounts = [0, 1].map(|_| Arc::new(Lossy { knows_keys, ..Lossy::default() }));
        let out = tempfile::tempdir().unwrap();
        run(out.path(), settings.path(), &[vec!["lost fox"]], false, accounts[0].clone()).unwrap();
        assert_eq!(spent(settings.path()), PICTURE, "it may have been charged");
        let (quote, text) = quoted(settings.path());
        assert!(quote["may_pay_again"][0]["requests"] == 1 && text.contains(WARNED), "{text}");
        let out = tempfile::tempdir().unwrap();
        let report = run(out.path(), settings.path(), &[vec!["fox"]], false, accounts[1].clone()).unwrap();
        assert_eq!(report["rows"][0]["status"], "done", "{report}");
        // Within its run a provider that knows keys is asked a few times more under the same one.
        let jobs = accounts.each_ref().map(|account| account.keys.lock().unwrap().iter().cloned().collect::<std::collections::BTreeSet<_>>());
        assert!(jobs.each_ref().map(|keys| keys.len()) == [1, 1] && jobs[0] != jobs[1], "{jobs:?}");
        assert_eq!(spent(settings.path()), 2 * PICTURE, "one charge for each");
    }
}

/// Runs every card of the project at `path` as `nodecraft-cli run` does, held to the caps saved in `settings`.
/// Returns the session, what the run reported, and the quote it was agreed to.
fn run_project(path: &Path, settings: &Path, provider: &Arc<Lossy>) -> (nodecraft_engine::Session, crate::run::Ran, Value) {
    let spend = Spend::in_folder(settings, false).unwrap();
    let mut services = Services::default();
    let mut runner = Runner::with_spend(&mut services, format!("cli-{}", crate::session_id()), &spend).unwrap();
    let (mut session, canvas, wanted) = crate::inputs::open_session(path, &crate::Options::default(), services).unwrap();
    let wanted = crate::quote::targets(&session, canvas, &wanted).unwrap();
    crate::quote::prepare(&mut session, canvas, &wanted, &mut |_| Ok(Arc::clone(provider) as Arc<dyn nodecraft_providers::Provider>)).unwrap();
    runner.install(&mut session);
    let quote = crate::quote::quote(&mut session, canvas, &wanted).unwrap();
    runner.warn(&quote);
    let ran = runner.run_within(&mut session, canvas, &wanted, &quote, Consent { spend: true }, None).unwrap();
    (session, ran, quote)
}

/// Writes the document of `session` where a program can open it.
fn save(session: &nodecraft_engine::Session, path: &Path) {
    let snapshot = nodecraft_format::Snapshot { project: session.document().clone(), assets: session.assets().clone(), epoch: 0 };
    std::fs::write(path, nodecraft_format::encode(&snapshot).unwrap()).unwrap();
}

/// A saved project has a batch with a lost item, whose key it keeps, and meanwhile the provider's key became
/// another account's (#1264). `nodecraft-cli run` can't tell, so it doesn't ask under the old one: it says that
/// it buys the item again, and Spending has a charge for each of the three requests.
#[test]
fn a_batch_with_a_lost_item_is_finished_under_a_key_of_its_own_after_a_warning() {
    let (dir, settings) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    save_caps(settings.path(), "total_usd_cents = 500");
    let (target, _) = prompted(dir.path(), &paid_config(dir.path()), &[vec!["unused"]]);
    let (canvas, painter, list) = (target.canvas, NodeId::from_bytes([2; 16]), NodeId::from_bytes([9; 16]));
    let path = dir.path().join("prompted.ncraft");
    let mut session = crate::project::open_with_assets(&path).unwrap();
    session.dispatch("node.create", &json!({"canvas": canvas, "id": list, "kind": nodecraft_nodes::batch::ID, "pos": {"x": 0, "y": 0}})).unwrap();
    session.dispatch("node.param_set", &json!({"canvas": canvas, "id": list, "name": "text", "value": {"type": "text", "value": "a fox\nlost owl"}})).unwrap();
    let edge = json!({"id": nodecraft_types::EdgeId::from_bytes([10; 16]), "from": {"node": list, "port": "item"}, "to": {"node": painter, "port": "prompt"}, "order": 0});
    session.dispatch("edge.connect", &json!({"canvas": canvas, "edge": edge})).unwrap();
    save(&session, &path);

    let first = Arc::new(Lossy { knows_keys: true, ..Lossy::default() });
    let (session, _, _) = run_project(&path, settings.path(), &first);
    let kept = session.document().canvases()[&canvas].nodes()[&painter].history[0].incomplete.clone().unwrap().missing[0].keys[0].key.clone();
    let mut keys: std::collections::BTreeSet<String> = first.keys.lock().unwrap().iter().cloned().collect();
    assert!(keys.len() == 2 && keys.contains(&kept), "{keys:?}");
    assert_eq!(spent(settings.path()), 2 * PICTURE);
    save(&session, &path);

    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "batch::tests::shared_caps::child", "--nocapture"]).env(CHILD, settings.path()).env("NODECRAFT_TEST_FINISHES", &path);
    let output = command.output().unwrap();
    let (said, sent) = (String::from_utf8_lossy(&output.stderr), String::from_utf8_lossy(&output.stdout));
    assert!(output.status.success(), "{said}");
    let (warned, billed) = (said.find(WARNED), said.find(BILLED));
    assert!(warned.is_some() && warned < billed, "before anything is sent: {said}");
    let new: Vec<_> = sent.split("sent=").skip(1).map(|rest| rest.split(';').next().unwrap().to_owned()).collect();
    assert!(new.len() == 1 && !keys.contains(&new[0]), "{new:?}, and not {kept}");
    keys.extend(new);
    assert_eq!((keys.len(), spent(settings.path())), (3, 3 * PICTURE));
    // The app takes both logs over: each request that may have been billed is there once.
    let mut joined = nodecraft_exec::cost::UsageLog::default();
    let journal = nodecraft_engine::spending::record::app_journal(settings.path());
    let app = SpendingRecord::app(settings.path(), &journal, &Outside::default(), false).unwrap();
    let left = nodecraft_engine::spending::SharedSpending::hold(&app, nodecraft_engine::spending::Wait::Long).unwrap().left();
    for (_, log) in &left {
        joined.take_over(log).unwrap();
    }
    assert_eq!(joined.entries().map(|entry| entry.idempotency_key.clone()).collect::<Vec<_>>().len(), 3);
    assert_eq!(joined.entries().map(|entry| entry.idempotency_key.clone()).collect::<std::collections::BTreeSet<_>>(), keys);
}

/// What a child process does; nothing in an ordinary test run.
#[test]
fn child() {
    let Some(settings) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
    if let Some(path) = std::env::var_os("NODECRAFT_TEST_FINISHES").map(PathBuf::from) {
        let provider = Arc::new(Lossy { knows_keys: true, reliable: true, ..Lossy::default() });
        let (_, ran, quote) = run_project(&path, &settings, &provider);
        assert_eq!((ran.status(&[]), quote["may_pay_again"][0]["requests"].clone()), ("done", json!(1)), "{quote}");
        provider.keys.lock().unwrap().iter().for_each(|key| println!("sent={key};"));
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    if std::env::var_os("NODECRAFT_TEST_NEVER_DONE").is_some() {
        run(dir.path(), &settings, &[vec!["slow owl"]], false, Arc::new(ByPrompt::default())).unwrap();
        return;
    }
    if std::env::var_os("NODECRAFT_TEST_PAYS_AGAIN").is_some() {
        run(dir.path(), &settings, &[vec!["fox"]], false, Arc::new(Lossy::default())).unwrap();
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
    let (quote, text) = quoted(dir.path());
    assert!(quote["may_pay_again"][0]["requests"] == 1 && text.contains(WARNED), "{text}");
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
    let quoted = |caps: &str| {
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
