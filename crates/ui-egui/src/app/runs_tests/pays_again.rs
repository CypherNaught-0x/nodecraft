//! What a run may pay for a second time (#1264), where runs start without asking (#1261), cards are bypassed
//! or run from (#1258) and keys are saved while a run waits: it is asked about whatever it costs, the question
//! says why once, and nothing starts by itself. The provider counts what it bills.
use super::batch_back::picture;
use super::bypass1258::{GRADE, POSTER, WRITER, lay, models};
use super::*;
use crate::app::generate::RunKind;
use crate::app::runs::LATER_MS;
use crate::keys::AccountChange;
use nodecraft_engine::settings::RunSettings;
use nodecraft_providers::{
    BoxFuture, Completed, ErrorKind as Fault, JobHandle, JobInput, JobProgress, Output, Provider, ProviderError, ProviderJob, Submission,
};
use std::collections::BTreeSet;

const FREE: &str = r#"
[[model]]
id = "mock-gift"
provider = "mock"
provider_model = "mock-gift"
label = "Mock gift"
description = "Public deterministic test fixture"
quality = 1
latency_s = 0
pricing = { type = "per_call", price = "0.00 USD" }
[[model.modes]]
id = "text-to-image"
output = "image"
inputs = [{ role = "prompt", modality = "text", min = 1, max = 1, inline = true }]
"#;

const WARNS: &str = "of the last run may already have been charged, without bringing a result.";
const ASKED: &str = "You are asked because";

/// Takes every job, bills it once for each account and key, and gives no answer for the models it `loses`.
#[derive(Clone, Default)]
struct Shop {
    /// Whether it answers a key it knows with the job it has, so that a lost one is asked for again.
    keeps_keys: bool,
    loses: Arc<Mutex<BTreeSet<String>>>,
    /// What it says of those, unless that the answer was cut off.
    says: Option<&'static str>,
    /// Takes every job, and works on it until it refuses to say how it is doing.
    queues: bool,
    refuses: Arc<std::sync::atomic::AtomicBool>,
    /// Model, key and account of each request.
    sent: Arc<Mutex<Vec<(String, String, String)>>>,
    account: String,
    /// What it is called here, unless `mock`.
    id: Option<String>,
}

impl Shop {
    fn new(keeps_keys: bool, loses: &[&str]) -> Self {
        let shop = Self { keeps_keys, ..Self::default() };
        shop.lose(loses);
        shop
    }
    fn lose(&self, models: &[&str]) {
        *self.loses.lock().unwrap() = models.iter().map(|model| (*model).to_owned()).collect();
    }
    fn asked(&self) -> Vec<String> {
        self.sent.lock().unwrap().iter().map(|(model, ..)| model.clone()).collect()
    }
    fn billed(&self) -> usize {
        let sent = self.sent.lock().unwrap();
        if self.keeps_keys { sent.iter().map(|(_, key, account)| (key, account)).collect::<BTreeSet<_>>().len() } else { sent.len() }
    }
}

impl Provider for Shop {
    fn id(&self) -> &str {
        self.id.as_deref().unwrap_or("mock")
    }
    fn retry_ambiguous_submit(&self) -> bool {
        self.keeps_keys
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        self.sent.lock().unwrap().push((job.model.clone(), job.idempotency_key.clone(), self.account.clone()));
        let answer = if self.loses.lock().unwrap().contains(&job.model) {
            Err(ProviderError::new(Fault::Malformed, self.says.unwrap_or("the answer was cut off")))
        } else if self.queues {
            Ok(Submission::Queued(JobHandle { remote_id: job.idempotency_key.clone(), data: serde_json::Value::Null }))
        } else if job.model.ends_with("text") {
            Ok(Submission::Finished(Completed::new(vec![Output::Text("A dune at dusk".into())])))
        } else {
            let shade = u8::try_from(job.inputs.iter().filter(|input| matches!(input, JobInput::Media { .. })).count()).unwrap_or(0);
            Ok(Submission::Finished(picture([190, 150, 90 + 40 * shade])))
        };
        Box::pin(async move { answer })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        let answer = match (self.queues, self.refuses.load(Ordering::SeqCst)) {
            (false, _) => Err(ProviderError::new(Fault::NotFound, "no such job")),
            (true, false) => Ok(JobProgress::Running { fraction: None, message: None, partial: None }),
            (true, true) => Err(ProviderError::new(Fault::Auth, "the key was refused")),
        };
        Box::pin(async move { answer })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
}

/// Whose account a lost request was sent from, as the question tells it.
const KNOWN: &str = "another one's";
const UNKNOWN: &str = "nobody knows";

/// How a key is saved.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Desktop,
    Browser,
}

/// The window, its runs kept at `journal` and small ones starting without a question. Without `opened` it is
/// Dune alone, or the chain. `mock` and `other` are one shop with the key of their account.
fn window(shop: &Shop, way: Way, store: &Arc<MemoryStore>, journal: &std::path::Path, opened: Option<Project>, chain: bool) -> Harness<'static, NodeCraftApp> {
    let (made, keys) = (shop.clone(), Arc::clone(store));
    let make = move |adapter: &str, keys: &dyn SecretStore| match keys.get(&Account::new(adapter).unwrap()).unwrap() {
        Some(key) => {
            let shop: Arc<dyn Provider> = Arc::new(Shop { account: key.expose().to_owned(), id: Some(adapter.into()), ..made.clone() });
            Ok(shop)
        }
        None => Err(Readiness::NeedsKey { account: adapter.into() }),
    };
    let service: Arc<dyn SecretStore> = store.clone();
    let mut h = scene_on_with_keys(
        &format!("{}{FREE}", models()),
        "mock-square",
        |services| Runs::with_keys(services, way == Way::Browser, keys, make),
        |project, kinds| match opened {
            Some(opened) => *project = opened,
            None if chain => lay("mock-writer", 20.0, project, kinds),
            None => {}
        },
        |services| {
            if way == Way::Browser {
                let changes = Arc::new(key_changes::KeyChanges::default());
                register_key_service(services, Arc::new(key_changes::ObservedStore::new(service, Arc::clone(&changes)))).unwrap();
                (None, Some(changes))
            } else {
                let (worker, results) = KeyWorker::spawn(service).unwrap();
                register_key_worker(services, worker).unwrap();
                (Some(results), None)
            }
        },
    );
    let app = h.state_mut();
    app.runs.as_mut().unwrap().open_journal(journal.to_owned());
    app.runs.as_ref().unwrap().install(&mut app.session);
    app.start_at_once.settings = RunSettings { start_without_asking: true, at_most_usd_cents: 100 };
    app.key_accounts.remember(&account("mock"));
    h.run_steps(4);
    h
}

fn account(name: &str) -> Account {
    Account::new(name).unwrap()
}

fn stored(accounts: &[&str]) -> Arc<MemoryStore> {
    let store = Arc::new(MemoryStore::default());
    for name in accounts {
        store.set(&account(name), &Secret::new(OLD_KEY).unwrap()).unwrap();
    }
    store
}

struct Desk {
    h: Harness<'static, NodeCraftApp>,
    shop: Shop,
    store: Arc<MemoryStore>,
    dir: tempfile::TempDir,
    way: Way,
    chain: bool,
}

impl Desk {
    fn new(shop: Shop, chain: bool) -> Self {
        Self::on(shop, chain, Way::Desktop)
    }
    fn on(shop: Shop, chain: bool, way: Way) -> Self {
        let (dir, store) = (tempfile::tempdir().unwrap(), stored(&["mock"]));
        let h = window(&shop, way, &store, &dir.path().join("runs.json"), None, chain);
        Self { h, shop, store, dir, way, chain }
    }
    fn restart(self) -> Self {
        self.closed(|_| {})
    }
    /// Closed, and opened again after `meanwhile` had the journal.
    fn closed(self, meanwhile: impl FnOnce(&std::path::Path)) -> Self {
        let Self { h, shop, store, dir, way, chain } = self;
        let project = h.state().session.document().clone();
        drop(h);
        meanwhile(&dir.path().join("runs.json"));
        let h = window(&shop, way, &store, &dir.path().join("runs.json"), Some(project), chain);
        Self { h, shop, store, dir, way, chain }
    }
    /// The person's own press, not the second click of a double click; ends with a question or a run done.
    fn press(&mut self, nodes: &[NodeId], kind: RunKind) {
        self.close();
        LATER_MS.set(LATER_MS.get() + 5_000);
        let before = self.shop.asked().len();
        self.h.state_mut().press_run(nodes.to_vec(), kind).unwrap();
        let shop = self.shop.clone();
        self.until(move |app| app.run_confirm.is_some() || idle(app) && shop.asked().len() > before);
    }
    /// Frames until `done`, also while something turns.
    fn until(&mut self, done: impl Fn(&NodeCraftApp) -> bool) {
        super::guide::until(&mut self.h, done);
    }
    fn close(&mut self) {
        self.h.state_mut().run_confirm = None;
        self.h.run_steps(2);
    }
    /// Accepts the open question and waits for the end of the run.
    fn accept(&mut self) {
        let priced =
            |label: &Option<String>| label.as_deref().is_some_and(|label| label.contains(" for ") && label.ends_with(" USD") || label.ends_with(" now"));
        let label = self.h.query_all_by_role(Role::Button).map(|button| button.accesskit_node().label()).find(priced).flatten().unwrap();
        super::super::tests::pictures(&mut self.h);
        self.h.get_by_role_and_label(Role::Button, &label).click();
        self.h.run_steps(4);
        self.until(|app| app.run_confirm.is_none() && idle(app));
        self.h.run_steps(4);
    }
    fn count(&self, words: &str) -> usize {
        self.h.query_all_by_label_contains(words).count()
    }
    /// How often the question warns of paying again, and how often it says why it is asked.
    fn warned(&self) -> (usize, usize) {
        assert!(self.h.state().run_confirm.is_some(), "it started");
        (self.count(WARNS), self.count(ASKED))
    }
    /// Saves a new key for `name`, in the keys panel or by a command from elsewhere.
    fn save_key(&mut self, name: &str, panel: bool) {
        self.save(name, NEW_KEY, panel);
    }
    fn save(&mut self, name: &str, key: &str, panel: bool) {
        let set = json!({"account": name, "key": key});
        if panel && self.way == Way::Desktop {
            self.store.set(&account(name), &Secret::new(key).unwrap()).unwrap();
        } else {
            self.h.state_mut().session.dispatch("keys.set", &set).unwrap();
        }
        if panel {
            self.h.state_mut().save_accounts(vec![AccountChange::Remember(account(name))]);
        } else {
            // The keychain answers later on the desktop.
            self.until(|app| !app.runs.as_ref().unwrap().has_cached_adapters());
        }
        self.h.run_steps(4);
    }
    /// How many charges Spending asks a person to decide.
    fn undecided(&mut self) -> u64 {
        self.h.state_mut().session.dispatch("usage.unresolved", &json!({})).unwrap()["total"].as_u64().unwrap()
    }
    /// What Spending counts: what the shop billed for sure, and what it may have.
    fn counted(&mut self) -> usize {
        let session = &mut self.h.state_mut().session;
        let log = session.swap_resource::<nodecraft_engine::run_cmds::UsageSnapshot>(None).unwrap();
        let counted = log.0.entries().count();
        session.swap_resource(Some(log));
        counted
    }
    /// Runs the card whose request was lost: the question names `warning` and what it buys comes with a
    /// charge of its own, while the first stays open. Without `warning` it gets the job back it paid for.
    fn get_it(&mut self, warning: Option<&str>, case: &str) {
        self.press(&[N], RunKind::Generate);
        let unknown = self.count("NodeCraft can't tell whether it was sent from the account whose key you use now.");
        assert_eq!((self.warned(), unknown), warning.map_or(((0, 1), 0), |warning| ((1, 0), usize::from(warning == UNKNOWN))), "{case}");
        assert_eq!((self.shop.billed(), self.undecided(), self.counted()), (1, 1, 1), "{case}: nothing was sent yet");
        self.shop.lose(&[]);
        self.accept();
        let sent = self.shop.sent.lock().unwrap().clone();
        assert_eq!((sent.len(), sent[0].1 == sent[1].1), (2, warning.is_none()), "{case}");
        let jobs = if warning.is_some() { 2 } else { 1 };
        assert_eq!((self.shop.billed(), self.undecided(), self.counted()), (jobs, jobs as u64 - 1, jobs), "{case}");
        self.press(&[N], RunKind::Generate);
        assert!(self.h.state().run_confirm.is_none(), "{case}: small runs start again");
    }
    fn model(&mut self, card: NodeId, model: &str) {
        let session = &mut self.h.state_mut().session;
        let preview = session.dispatch("node.model_preview", &json!({"canvas": C, "nodes": [card], "model": model})).unwrap();
        let set = json!({"canvas": C, "nodes": [card], "model": model, "expected_revision": session.revision(), "preview_binding": preview["binding"]});
        session.dispatch("node.set_model", &set).unwrap();
        self.h.run_steps(2);
    }
    fn decide(&mut self, outcome: &str) {
        let page = self.h.state_mut().session.dispatch("usage.unresolved", &json!({})).unwrap();
        for charge in page["charges"].as_array().unwrap() {
            let mut decision = json!({"provider": charge["provider"], "key": charge["key"], "token": charge["token"], "outcome": outcome});
            if outcome == "settled" {
                (decision["currency"], decision["micros"]) = (json!("USD"), json!(40_000));
            }
            self.h.state_mut().session.dispatch("usage.resolve_unresolved", &decision).unwrap();
        }
        self.until(|app| !app.runs.as_ref().unwrap().card(C, N).open_charge);
    }
}

/// The kinds a press can start without a question, and those that always ask.
const STARTS: [RunKind; 4] = [RunKind::Generate, RunKind::Refresh, RunKind::Changed, RunKind::Workflow];
const ASKS: [RunKind; 3] = [RunKind::Again, RunKind::FromHere, RunKind::Continue];

#[test]
fn a_run_that_may_pay_again_never_starts_without_the_question_and_says_why_once() {
    for keeps_keys in [false, true] {
        // A provider that knows the key gives the lost job back: nothing is bought twice, but what the last
        // run cost is as open as before.
        let said = if keeps_keys { (0, 1) } else { (1, 0) };
        let mut desk = Desk::new(Shop::new(keeps_keys, &["mock-image"]), false);
        desk.press(&[N], RunKind::Generate);
        assert!(desk.h.state().run_confirm.is_none(), "it costs 0.04 USD and nothing speaks against it");
        assert_eq!(desk.shop.billed(), 1);
        for restarted in [false, true] {
            if restarted {
                desk = desk.restart();
            }
            for kind in STARTS {
                desk.press(&[N], kind);
                assert_eq!(desk.warned(), said, "keeps keys {keeps_keys}, restarted {restarted}, {kind:?}");
            }
            for kind in ASKS {
                desk.press(&[N], kind);
                assert_eq!(desk.warned().0, said.0, "keeps keys {keeps_keys}, restarted {restarted}, {kind:?}");
            }
        }
        // Nor once the queue forgot the job.
        desk.close();
        desk.h.state_mut().runs.as_mut().unwrap().clear_finished();
        desk.press(&[N], RunKind::Generate);
        assert_eq!(desk.warned(), said);
        assert_eq!(desk.shop.billed(), 1, "nothing was sent meanwhile");
        desk.shop.lose(&[]);
        desk.accept();
        assert_eq!((desk.shop.asked().len(), desk.shop.billed()), (2, if keeps_keys { 1 } else { 2 }));
        // It has its result: small runs start again.
        desk.press(&[N], RunKind::Generate);
        assert!(desk.h.state().run_confirm.is_none());
    }
}

/// What is asked for now may cost nothing, and what was lost all the same.
#[test]
fn a_free_run_of_a_card_whose_last_request_may_have_been_charged_asks_too() {
    let mut desk = Desk::new(Shop::new(false, &["mock-image"]), false);
    desk.press(&[N], RunKind::Generate);
    desk.model(N, "mock-gift");
    desk.press(&[N], RunKind::Generate);
    assert_eq!((desk.warned(), desk.shop.asked().len()), ((1, 0), 1));
}

#[test]
fn what_a_person_found_out_about_the_charge_decides_whether_it_is_a_reason_to_ask() {
    // Never charged: as if it had never been sent.
    let mut desk = Desk::new(Shop::new(false, &["mock-image"]), false);
    desk.press(&[N], RunKind::Generate);
    desk.decide("released");
    desk.shop.lose(&[]);
    desk.press(&[N], RunKind::Generate);
    assert!(desk.h.state().run_confirm.is_none(), "{:?}", desk.h.state().run_confirm.as_ref().map(|asked| asked.told()));
    // Charged, with nothing to show for it: that is known, so nothing warns of what may be.
    let mut desk = Desk::new(Shop::new(false, &["mock-image"]), false);
    desk.press(&[N], RunKind::Generate);
    desk.decide("settled");
    desk.press(&[N], RunKind::Generate);
    assert_eq!((desk.warned(), desk.shop.asked().len()), ((0, 1), 1));
}

/// Another key has no way back to what was sent with the one before, on whichever way it was saved.
#[test]
fn after_a_replaced_key_a_lost_request_is_bought_again_only_after_the_question() {
    for way in [Way::Desktop, Way::Browser] {
        for panel in [true, false] {
            for restarted in [false, true] {
                let case = format!("{way:?}, panel {panel}, restarted {restarted}");
                let mut desk = Desk::on(Shop::new(true, &["mock-image"]), false, way);
                desk.press(&[N], RunKind::Generate);
                desk.press(&[N], RunKind::Generate);
                assert_eq!(desk.warned(), (0, 1), "{case}");
                // The question is open while the key is saved: it is about a run that can't start any more.
                desk.save_key("mock", panel);
                assert_eq!((desk.count("Generate for"), desk.count("A provider's key changed after this price was quoted.")), (0, 1), "{case}");
                assert_eq!(desk.shop.asked().len(), 1, "{case}: saving a key starts nothing");
                if restarted {
                    desk = desk.restart();
                }
                desk.press(&[N], RunKind::Generate);
                assert_eq!((desk.warned(), desk.shop.billed()), ((1, 0), 1), "{case}");
                desk.shop.lose(&[]);
                desk.accept();
                let sent = desk.shop.sent.lock().unwrap().clone();
                assert_eq!((sent.len(), desk.shop.billed()), (2, 2), "{case}");
                assert!(sent[0].1 != sent[1].1 && sent[1].2 == NEW_KEY, "{case}: with the new key, as a charge of its own");
            }
        }
    }
}

/// Takes the mark of its key off the saved request, as an earlier version saved it.
fn unmarked(journal: &std::path::Path) {
    let mut saved: serde_json::Value = serde_json::from_slice(&std::fs::read(journal).unwrap()).unwrap();
    saved["submitted"][0].as_object_mut().unwrap().remove("sent_with").unwrap();
    std::fs::write(journal, serde_json::to_vec(&saved).unwrap()).unwrap();
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_a_question_about_an_account_nobody_knows() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    let mut desk = Desk::new(Shop::new(true, &["mock-image"]), false);
    desk.press(&[N], RunKind::Generate);
    desk = desk.closed(unmarked);
    desk.press(&[N], RunKind::Generate);
    desk.h.set_pixels_per_point(2.0).step();
    desk.h.set_size(Vec2::new(1200.0, 850.0)).step();
    std::thread::sleep(Duration::from_millis(300));
    desk.h.step();
    crate::app::appearance::look_tests::save_both(&mut desk.h, std::path::Path::new(&folder), "paying-again-account-unknown");
}

/// Nobody told this program that the key was changed: another one did, or it was done in the keychain itself.
/// What it finds at its next start is compared with what the request was sent with.
#[test]
fn a_lost_request_is_bought_again_only_after_the_question_when_the_next_start_finds_another_key() {
    for (key, marked, warning) in [(NEW_KEY, true, Some(KNOWN)), (OLD_KEY, true, None), (NEW_KEY, false, Some(UNKNOWN)), (OLD_KEY, false, Some(UNKNOWN))] {
        let case = format!("{key}, marked {marked}");
        let mut desk = Desk::new(Shop::new(true, &["mock-image"]), false);
        desk.press(&[N], RunKind::Generate);
        desk.store.set(&account("mock"), &Secret::new(key).unwrap()).unwrap();
        desk = desk.closed(|journal| {
            let text = std::fs::read_to_string(journal).unwrap();
            assert!(text.contains("sent_with") && !text.contains(OLD_KEY) && !text.contains(NEW_KEY), "{text}");
            if !marked {
                unmarked(journal);
            }
        });
        desk.until(idle);
        assert_eq!(desk.shop.asked().len(), 1, "{case}: a launch sends nothing by itself");
        desk.get_it(warning, &case);
    }
}

/// The secret the marks are made with is gone, as when the folder was partly restored from a backup.
#[test]
fn a_lost_request_is_never_taken_for_this_accounts_when_the_secret_of_the_marks_is_lost() {
    let mut desk = Desk::new(Shop::new(true, &["mock-image"]), false);
    desk.press(&[N], RunKind::Generate);
    desk = desk.closed(|journal| std::fs::remove_file(journal.with_file_name(nodecraft_engine::key_marks::SECRET_FILE)).unwrap());
    desk.get_it(Some(KNOWN), "a new secret");
}

/// The key that is there is saved once more, or put back after another one: it is the account the request was
/// sent to, so nothing is bought twice and nothing is said of it.
#[test]
fn a_key_saved_again_or_put_back_still_asks_for_what_was_sent_with_it() {
    for way in [Way::Desktop, Way::Browser] {
        for (keys, restarted) in [(&[OLD_KEY][..], false), (&[OLD_KEY], true), (&[NEW_KEY, OLD_KEY], false), (&[NEW_KEY, OLD_KEY], true)] {
            let case = format!("{way:?}, {} saved, restarted {restarted}", keys.len());
            let mut desk = Desk::on(Shop::new(true, &["mock-image"]), false, way);
            desk.press(&[N], RunKind::Generate);
            for key in keys {
                desk.save("mock", key, true);
                if restarted {
                    desk = desk.restart();
                }
                desk.press(&[N], RunKind::Generate);
                assert_eq!(desk.warned(), if *key == OLD_KEY { (0, 1) } else { (1, 0) }, "{case}");
            }
            desk.get_it(None, &case);
        }
    }
}

/// Two windows of one installation: the other one saves a key, and this one hears of it when it is used again.
/// Where it can't hear of it, as when the keychain itself was changed, it goes on with the key it has, whose
/// account knows the request.
#[test]
fn a_key_another_window_replaced_counts_as_soon_as_this_one_is_used_again() {
    use nodecraft_engine::settings::{Location, SettingsStore};
    let settings = |dir: &std::path::Path| -> SettingsStore { nodecraft_engine::settings::open(Location::Dir(dir.to_path_buf())).0 };
    for (key, seen, open) in [(NEW_KEY, true, false), (NEW_KEY, true, true), (NEW_KEY, false, false), (OLD_KEY, true, false)] {
        let case = format!("{key}, seen {seen}, a question open {open}");
        let shared = tempfile::tempdir().unwrap();
        let mut first = settings(shared.path());
        first.update(|kept| {
            kept.providers.install_salt = "salt".into();
            kept.keys.remember(&account("mock"));
            // What a window follows when the other one saves.
            kept.runs = RunSettings { start_without_asking: true, at_most_usd_cents: 100 };
        });
        first.flush().unwrap();
        let mut desk = Desk::new(Shop::new(true, &["mock-image"]), false);
        if seen {
            desk.h.state_mut().store = Some(settings(shared.path()));
        }
        desk.press(&[N], RunKind::Generate);
        if open {
            desk.press(&[N], RunKind::Generate);
            assert_eq!(desk.warned(), (0, 1), "{case}");
        }

        let mut other = Desk { store: Arc::clone(&desk.store), ..Desk::new(desk.shop.clone(), false) };
        other.h.state_mut().store = Some(settings(shared.path()));
        other.save("mock", key, true);
        other.h.state_mut().store.as_mut().unwrap().flush().unwrap();
        if seen {
            for on in [false, true] {
                desk.h.event(egui::Event::WindowFocused(on));
                desk.h.input_mut().focused = on;
                desk.h.run_steps(4);
            }
            assert!(desk.h.state().run_confirm.is_none(), "{case}: a price from before is taken back");
        }
        assert_eq!(desk.shop.asked().len(), 1, "{case}: nothing is sent by itself");
        desk.get_it((seen && key == NEW_KEY).then_some(KNOWN), &case);
    }
}

/// A run waits for the key of one provider while another's is replaced: once it is there the run is asked for
/// anew, with what it may pay again.
#[test]
fn a_run_that_waited_for_a_key_is_asked_for_with_the_warning_and_starts_nothing() {
    for way in [Way::Desktop, Way::Browser] {
        let mut desk = Desk::on(Shop::new(true, &["mock-image"]), true, way);
        // The writer asks another provider, which has no key yet.
        desk.press(&[WRITER], RunKind::Generate);
        desk.press(&[N], RunKind::Generate);
        assert_eq!(desk.shop.asked(), ["mock-text", "mock-image"], "{way:?}");
        desk.model(WRITER, "other-writer");
        desk.press(&[], RunKind::Workflow);
        assert_eq!((desk.count("needs an API key before this can run"), desk.count(WARNS)), (1, 0), "{way:?}: nothing can start here");
        let add = desk.h.query_all_by_label_contains("Add a key for").next().unwrap().accesskit_node().label().unwrap();
        super::guide::set_up(&mut desk.h, &add);
        // The key that is there is replaced while the run waits for the one that isn't.
        desk.save_key("mock", true);
        assert!(desk.h.state().run_confirm.is_none(), "{way:?}: it still waits");
        desk.save_key("other", true);
        desk.until(|app| app.run_confirm.is_some());
        desk.h.run_steps(4);
        assert_eq!(desk.warned(), (1, 0), "{way:?}");
        assert_eq!(desk.shop.asked().len(), 2, "{way:?}: nothing was sent");
    }
}

/// Only cards that run count: a bypassed one is asked for nothing, and is warned of again once it is back.
#[test]
fn a_bypassed_card_is_no_reason_to_warn_and_run_from_here_and_going_on_are() {
    let lost = || {
        let mut desk = Desk::new(Shop::new(false, &["mock-touch"]), true);
        desk.press(&[], RunKind::Workflow);
        assert_eq!(desk.shop.asked(), ["mock-text", "mock-image", "mock-touch"], "the poster waited for what was lost");
        desk
    };
    let mut desk = lost();
    let bypass = |desk: &mut Desk, on: bool| {
        desk.close();
        desk.h.state_mut().session.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [GRADE], "bypassed": on})).unwrap();
        desk.h.run_steps(2);
    };
    for restarted in [false, true] {
        if restarted {
            desk = desk.restart();
        }
        let from: [(&[NodeId], RunKind); 4] =
            [(&[N], RunKind::FromHere), (&[GRADE], RunKind::FromHere), (&[GRADE, POSTER], RunKind::Continue), (&[GRADE], RunKind::Again)];
        for (nodes, kind) in from {
            desk.press(nodes, kind);
            assert_eq!(desk.warned().0, 1, "{kind:?} of {nodes:?}, restarted {restarted}");
        }
        desk.press(&[], RunKind::Changed);
        assert_eq!(desk.warned(), (1, 0), "restarted {restarted}");
        bypass(&mut desk, true);
        desk.press(&[N], RunKind::FromHere);
        assert_eq!(desk.warned().0, 0, "it doesn't run, restarted {restarted}");
        bypass(&mut desk, false);
    }
    // Without the card, nothing speaks against starting what is left; with it again, it asks as before.
    let mut desk = lost();
    bypass(&mut desk, true);
    desk.press(&[], RunKind::Changed);
    assert!(desk.h.state().run_confirm.is_none(), "{:?}", desk.h.state().run_confirm.as_ref().map(|asked| asked.told()));
    assert_eq!(desk.shop.asked()[3..], ["mock-edit"]);
    bypass(&mut desk, false);
    desk.press(&[], RunKind::Changed);
    assert_eq!((desk.warned(), desk.shop.asked().len()), ((1, 0), 4));
    // Everything the question has to say stands in it once, the cards with the names of their models.
    let told = desk.h.state().run_confirm.as_ref().unwrap().told();
    assert_eq!((desk.count("1 request of the last run"), desk.count("Runs 2 cards:")), (1, 1), "{told:?}");
    assert!(desk.count("Mock touch") > 0 && desk.count("mock-touch") == 0);
}

/// Once a person found that nothing was billed, running the card again buys a new one: the card, its hover and
/// the queue say why it failed, and no longer that it gets the result without paying twice.
#[test]
fn a_released_charge_takes_the_advice_on_its_result_along() {
    let texts = [
        (
            "Higgsfield already took a request under this run's key with other inputs, most likely an earlier attempt whose reply was lost. It may have been billed; check Higgsfield before running again",
            "most likely an earlier attempt whose reply was lost",
        ),
        ("the job has finished and may have been billed, but it saved no files NodeCraft can use", "it saved no files NodeCraft can use"),
    ];
    let stale = ["paying twice", "may have been", "may still", "check Higgsfield", "unchanged"];
    for (says, cause) in texts {
        let mut desk = Desk::new(Shop { says: Some(says), ..Shop::new(true, &["mock-image"]) }, false);
        desk.press(&[N], RunKind::Generate);
        let hover = |desk: &Desk| {
            let app = desk.h.state();
            crate::app::queue_panel::card_status(app.runs.as_ref().unwrap(), C, N, app.theme.tokens()).unwrap().why.unwrap()
        };
        let before = hover(&desk);
        assert!(before.contains(cause) && before.contains("Run this card again, unchanged, to get its result without paying twice"), "{before}");
        super::what_it_cost::decide(&mut desk.h, "released");
        let after = hover(&desk);
        assert!(after.contains(cause), "{after}");
        let ctx = desk.h.ctx.clone();
        let app = desk.h.state_mut();
        // The notice of the failure is of that moment, and gone after some seconds.
        app.notices.retract_where(|_| true, &mut app.notice);
        app.show_failure(&ctx, N);
        desk.h.run_steps(4);
        for text in super::what_it_cost::written(&desk.h).into_iter().chain([after]) {
            assert!(!stale.iter().any(|words| text.contains(words)), "{text}");
        }
        // And it is so: it buys a new one, without a warning.
        desk.shop.lose(&[]);
        desk.press(&[N], RunKind::Generate);
        assert_eq!((desk.shop.billed(), desk.h.state().run_confirm.is_none()), (2, true), "{says}");
    }
}

/// A job of the last session whose result can't be fetched: the hover adds that it may be billed, as a sentence
/// of its own.
#[test]
fn the_hover_says_why_and_that_it_may_be_billed_in_two_sentences() {
    let mut desk = Desk::new(Shop { queues: true, ..Shop::new(true, &[]) }, false);
    LATER_MS.set(LATER_MS.get() + 5_000);
    desk.h.state_mut().press_run(vec![N], RunKind::Generate).unwrap();
    // It is followed after a restart once the journal has its handle.
    let (shop, journal) = (desk.shop.clone(), desk.dir.path().join("runs.json"));
    let saved = |key: &str| std::fs::read_to_string(&journal).is_ok_and(|saved| saved.replace(' ', "").contains(&format!("\"remote_id\":\"{key}\"")));
    desk.until(|_| shop.sent.lock().unwrap().first().is_some_and(|(_, key, _)| saved(key)));
    let mut desk = desk.closed(|_| shop.refuses.store(true, Ordering::SeqCst));
    desk.until(|app| idle(app) && app.runs.as_ref().unwrap().failure(C, N).is_some());
    let app = desk.h.state();
    let hover = crate::app::queue_panel::card_status(app.runs.as_ref().unwrap(), C, N, app.theme.tokens()).unwrap().why.unwrap();
    assert!(hover.starts_with("Couldn't get its result") && hover.ends_with("when NodeCraft next starts. It may still be billed."), "{hover}");
}
