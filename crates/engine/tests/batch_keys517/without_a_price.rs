//! A request whose price nobody knows has no charge to reserve. It is noted as possibly billed before it goes
//! out (#1264), so that a crash meanwhile leaves something to warn by, and only for as long as that is open.
use super::*;
use nodecraft_engine::run_journal::{Journal, JournalStore, MemoryJournal};
use nodecraft_engine::spending::record::SpendingRecord;
use nodecraft_exec::cost::UnpricedOutcome::{self, Finished, Unknown};

const BY_USAGE: &str = r#"type = "by_usage", currency = "USD""#;
const FREE: &str = r#"type = "per_call", price = "0.00 USD""#;

fn noted(log: &UsageLog) -> Vec<UnpricedOutcome> {
    log.unpriced().map(|job| job.outcome).collect()
}

fn log(f: &Fixture) -> UsageLog {
    f.budget.log.lock().unwrap().clone()
}

fn again(f: &mut Fixture) -> serde_json::Value {
    f.host.install(&mut f.session);
    f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]})).unwrap()["may_pay_again"].clone()
}

/// The fox's request is out, and its provider hasn't answered.
fn out(keeper: &Keeper, journal: &MemoryJournal, pricing: &str) -> Fixture {
    let mut f = fixture_priced(keeper, "a fox", pricing);
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    keeper.set("a fox", Mode::Mute);
    f.host.pump(&mut f.session);
    start(&mut f);
    f.host.pump(&mut f.session);
    wait_for_request(keeper);
    f
}

/// Nothing is pumped meanwhile: what is saved then was saved before the request went out.
fn wait_for_request(keeper: &Keeper) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while keeper.sent().is_empty() {
        assert!(Instant::now() < deadline, "it was never sent");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_request_that_was_out_when_nodecraft_crashed_is_warned_of_before_it_is_bought_again() {
    for ignores_keys in [true, false] {
        let (keeper, journal) = (Keeper::default(), MemoryJournal::default());
        keeper.ignores_keys.store(ignores_keys, std::sync::atomic::Ordering::SeqCst);
        let mut crashed = out(&keeper, &journal, BY_USAGE);
        let saved = journal.saved().unwrap();
        assert_eq!((noted(&saved.usage), saved.submitted.len()), (vec![Unknown], 0), "ignores keys {ignores_keys}");
        assert_eq!(again(&mut crashed), json!([]), "it is still going");

        let next = MemoryJournal::default();
        next.save(&saved).unwrap();
        let mut f = relaunched(&keeper, &next, BY_USAGE);
        drive(&mut f);
        assert_eq!((again(&mut f), keeper.sent().len()), (json!([{"node": PAINTER, "requests": 1}]), 1), "ignores keys {ignores_keys}");
        keeper.set("a fox", Mode::Answer);
        run(&mut f);
        let sent = keeper.sent();
        assert!(made(&f) == 1 && sent.len() == 2 && sent[0] != sent[1], "ignores keys {ignores_keys}: {sent:?}");
        assert_eq!((noted(&log(&f)), again(&mut f)), (vec![Unknown, Finished], json!([])), "each once");
        let spending = f.session.dispatch("usage.summary", &json!({"by": "provider"})).unwrap();
        assert_eq!((&spending["total"]["unpriced_jobs"], &spending["total"]["unpriced_unresolved_jobs"]), (&json!(1), &json!(1)), "{spending}");
        // The next launch finds the same.
        let last = relaunched(&keeper, &next, BY_USAGE);
        assert_eq!(noted(&log(&last)), [Unknown, Finished]);
    }
}

#[test]
fn a_job_that_ends_in_a_known_way_leaves_no_doubt_behind() {
    for (mode, cost, expected, charged) in [
        (Mode::Answer, None, vec![Finished], 0),
        (Mode::Answer, Some(700), vec![], 1),
        (Mode::Refuse, None, vec![], 0),
        (Mode::LoseReply, None, vec![Unknown], 0),
    ] {
        let (keeper, journal) = (Keeper::default(), MemoryJournal::default());
        *keeper.says_cost.lock().unwrap() = cost;
        keeper.set("a fox", mode);
        let project = fixture_on(&keeper, "a fox").session.document().clone();
        // Each try is noted, and taken back, anew.
        let mut f = fixture_with(&keeper, project, UsageLog::default(), catalog(BY_USAGE), 3);
        keeper.ignores_keys.store(true, std::sync::atomic::Ordering::SeqCst);
        f.host.open_journal(Box::new(journal.clone())).unwrap();
        run(&mut f);
        f.host.shut_down();
        for log in [log(&f), journal.saved().unwrap().usage] {
            assert_eq!((noted(&log), log.entries().count()), (expected.clone(), charged), "{mode:?} {cost:?}");
        }
        let owed = if expected == [Unknown] { json!([{"node": PAINTER, "requests": 1}]) } else { json!([]) };
        assert_eq!(again(&mut f), owed, "{mode:?}");
    }
}

/// A refusal of the second try says nothing about the first, whose reply was lost.
#[test]
fn a_try_that_is_refused_takes_nothing_back_from_the_one_before_it() {
    let keeper = Keeper::default();
    keeper.set("a fox", Mode::LoseThenRefuse);
    let project = fixture_on(&keeper, "a fox").session.document().clone();
    let mut f = fixture_with(&keeper, project, UsageLog::default(), catalog(BY_USAGE), 3);
    run(&mut f);
    assert_eq!((keeper.sent().len(), noted(&log(&f))), (3, vec![Unknown]));
}

#[test]
fn a_job_that_was_never_sent_and_a_free_one_are_not_noted() {
    /// Has no room for anything.
    struct Full;
    impl JournalStore for Full {
        fn load(&self) -> Result<Option<Journal>, nodecraft_types::Error> {
            Ok(None)
        }
        fn save(&self, _: &Journal) -> Result<(), nodecraft_types::Error> {
            Err(nodecraft_types::Error::new(nodecraft_types::ErrorKind::Internal, "the disk is full"))
        }
    }
    let keeper = Keeper::default();
    let mut f = fixture_priced(&keeper, "a fox", BY_USAGE);
    f.host.open_journal(Box::new(Full)).unwrap();
    let reason = failure(&run(&mut f));
    assert!(reason.contains("it wasn't sent") && keeper.sent().is_empty(), "{reason}");
    assert_eq!((noted(&log(&f)), again(&mut f)), (vec![], json!([])));

    let journal = MemoryJournal::default();
    let mut f = out(&keeper, &journal, FREE);
    assert!(noted(&log(&f)).is_empty() && journal.saved().unwrap().usage.unpriced().len() == 0);
    f.host.shut_down();
}

/// A program without a journal writes it down for the others, also before it sends anything.
#[test]
fn another_program_reads_of_it_as_soon_as_it_is_out() {
    let settings = tempfile::tempdir().unwrap();
    let keeper = Keeper::default();
    keeper.set("a fox", Mode::Mute);
    let program = || {
        let mut f = fixture_priced(&keeper, "a fox", BY_USAGE);
        f.host.share_spending(Arc::new(SpendingRecord::window(settings.path()).unwrap()));
        f.host.pump(&mut f.session);
        f
    };
    let mut sends = program();
    start(&mut sends);
    sends.host.pump(&mut sends.session);
    wait_for_request(&keeper);
    assert_eq!(again(&mut program()), json!([{"node": PAINTER, "requests": 1}]));
}

/// One that is refused leaves nothing for the others either, although it was written down for them before it went
/// out. Nothing is pumped before the refusal is there, so the program hasn't told anything else yet.
#[test]
fn a_refused_request_leaves_nothing_in_what_the_programs_share() {
    for pricing in [BY_USAGE, PER_CALL] {
        let settings = tempfile::tempdir().unwrap();
        let keeper = Keeper::default();
        keeper.set("a fox", Mode::Refuse);
        let mut f = fixture_priced(&keeper, "a fox", pricing);
        f.host.share_spending(Arc::new(SpendingRecord::guest(settings.path(), true).unwrap()));
        start(&mut f);
        f.host.pump(&mut f.session);
        let settled = Instant::now() + Duration::from_secs(20);
        while keeper.sent().is_empty() || pricing == BY_USAGE && !log(&f).is_empty() {
            assert!(Instant::now() < settled, "{pricing}: it was never refused");
            std::thread::sleep(Duration::from_millis(1));
        }
        drive(&mut f);
        assert!(log(&f).is_empty(), "{pricing}");
        // As others read it while this program still runs, and after it ended.
        let read = || (SpendingRecord::look(settings.path()).unwrap().is_nothing(), SpendingRecord::look_back(settings.path()).unwrap());
        assert_eq!(read(), (true, Default::default()), "{pricing}");
        f.host.shut_down();
        drop(f);
        assert_eq!(read(), (true, Default::default()), "{pricing}");
    }
}
