//! Jobs that were running when NodeCraft stopped, and end after the next launch without a result: each says
//! that it may have been charged, on its card, in the job list and to a bulk retry, unless it is free.
use super::*;
use nodecraft_engine::run_journal::{JournalStore, MemoryJournal};

const FREE: &str = r#"type = "per_call", price = "0.00 USD""#;

fn doubted(f: &mut Fixture) -> (bool, bool) {
    let listed = f.session.dispatch("run.jobs", &json!({})).unwrap();
    let [job] = listed["jobs"].as_array().unwrap().as_slice() else { panic!("the job is listed: {listed}") };
    assert_eq!((&job["state"], &job["sent"]), (&json!("failed"), &json!(true)), "{listed}");
    assert_eq!(job["may_be_billed"], job["may_have_been_charged"], "{listed}");
    let card = (C, PAINTER);
    assert_eq!(f.host.open_charges().contains(&card), f.host.possibly_charged().contains(&card));
    (job["may_be_billed"].as_bool().unwrap(), f.host.possibly_charged().contains(&card))
}

fn told(f: &mut Fixture) -> String {
    let mut notices = f.host.pump(&mut f.session);
    notices.extend(drive(f));
    failure(&notices)
}

/// What it was saved with can't be used any more, or nobody may ask for it.
#[test]
fn a_job_that_cant_be_followed_any_more_says_that_it_may_have_been_charged() {
    for (pricing, costs) in [(PER_CALL, true), (r#"type = "by_usage", currency = "USD""#, true), (FREE, false)] {
        for given_up in [false, true] {
            let case = format!("{pricing}, given up {given_up}");
            let (keeper, journal) = left_behind(pricing);
            let mut f = if given_up {
                let mut f = fixture_priced(&keeper, "a fox", pricing);
                f.host.open_journal(Box::new(journal.clone())).unwrap();
                f.host.abandon(ProjectId::from_bytes([74; 16]), "mock", "its plugin is no longer enabled or granted");
                f
            } else {
                let mut damaged = journal.saved().unwrap();
                damaged.submitted[0].key = "x".repeat(500);
                journal.save(&damaged).unwrap();
                relaunched(&keeper, &journal, pricing)
            };
            let reason = told(&mut f);
            assert!(reason.starts_with("it couldn't be followed after a restart: "), "{case}: {reason}");
            assert_eq!(reason.ends_with("; it may have been charged"), costs, "{case}: {reason}");
            assert_eq!(doubted(&mut f), (costs, costs), "{case}");
            assert_eq!(keeper.sent().len(), 1, "{case}: nothing is sent again");
            // It is told once, and nothing is left to follow.
            assert!(f.host.pump(&mut f.session).is_empty() && journal.saved().unwrap().submitted.is_empty(), "{case}");
        }
    }
}

/// It came back at so many launches without its project or its provider that NodeCraft stops asking.
#[test]
fn a_job_given_up_on_after_many_launches_says_that_it_may_have_been_charged() {
    for (pricing, costs) in [(PER_CALL, true), (r#"type = "by_usage", currency = "USD""#, true), (FREE, false)] {
        let (keeper, journal) = left_behind(pricing);
        let mut saved = journal.saved().unwrap();
        saved.submitted[0].launches = nodecraft_engine::run_journal::MAX_PARKED_LAUNCHES;
        journal.save(&saved).unwrap();
        let mut f = relaunched(&keeper, &journal, pricing);
        let reason = told(&mut f);
        assert!(reason.contains("its project wasn't opened again"), "{pricing}: {reason}");
        assert_eq!(reason.ends_with("; it may have been charged"), costs, "{pricing}: {reason}");
        assert_eq!(doubted(&mut f), (costs, costs), "{pricing}");
        assert!(keeper.sent().len() == 1 && journal.saved().unwrap().submitted.is_empty(), "{pricing}");
    }
}

/// NodeCraft stopped in the middle of a run, and meanwhile the provider's job failed.
#[test]
fn a_job_that_failed_at_its_provider_meanwhile_says_that_it_may_have_been_charged() {
    for (pricing, costs) in [(PER_CALL, true), (FREE, false)] {
        let (keeper, journal) = left_behind(pricing);
        keeper.jobs.lock().unwrap().values_mut().for_each(|job| job.failed = true);
        let mut f = relaunched(&keeper, &journal, pricing);
        let reason = told(&mut f);
        assert_eq!(reason, format!("the job failed: the model refused{}", if costs { "; it may have been charged" } else { "" }));
        assert_eq!(doubted(&mut f), (costs, costs), "{pricing}");
        if costs {
            // Its provider's records say that it wasn't: then nobody says so any more.
            decide(&mut f, "released").unwrap();
            f.host.pump(&mut f.session);
            assert_eq!(doubted(&mut f), (false, false));
            let nodecraft_engine::run_jobs::JobState::Failed { reason, .. } = &f.host.jobs()[0].state else { panic!() };
            assert_eq!(reason, "the job failed: the model refused");
        }
    }
}

/// A request whose reply was lost, saved as it is while it is out, and noted to be another account's since a
/// launch found another key: nobody was told yet that it ended.
fn lost_to_a_replaced_key(ended: bool, stopped: bool) -> (Keeper, MemoryJournal, UsageLog) {
    let (keeper, journal) = (Keeper::default(), MemoryJournal::default());
    let mut f = fixture_on(&keeper, "a fox");
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    keeper.set("a fox", Mode::LoseReply);
    failure(&run(&mut f));
    let mut saved = journal.saved().unwrap();
    (saved.submitted[0].ended, saved.submitted[0].stopped, saved.submitted[0].elsewhere) = (ended, stopped, true);
    journal.save(&saved).unwrap();
    keeper.set("a fox", Mode::Answer);
    (keeper, journal, log(&f))
}

/// What the next launch reads of the charges.
fn log(f: &Fixture) -> UsageLog {
    f.budget.log.lock().unwrap().clone()
}

/// The project open in a new session whose provider isn't set up, as after its key was removed: nothing
/// resumes. `elsewhere`: another project is open instead.
fn without_its_provider(keeper: &Keeper, journal: &MemoryJournal, charges: UsageLog, elsewhere: bool) -> Fixture {
    let mut project = fixture_on(keeper, "a fox").session.document().clone();
    if elsewhere {
        project = Project::new(ProjectId::from_bytes([75; 16]), "Another").unwrap();
        Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    }
    let mut f = fixture_with(keeper, project, charges, catalog(PER_CALL), 1);
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    f
}

/// Nothing can settle such a request but the person, whatever becomes of its provider and its project: so it
/// waits for neither, its charge can be decided and an update isn't held up by it.
#[test]
fn a_lost_request_of_a_replaced_key_waits_for_no_provider_and_no_project() {
    for ended in [false, true] {
        for elsewhere in [false, true] {
            let case = format!("ended {ended}, another project {elsewhere}");
            let (keeper, journal, charges) = lost_to_a_replaced_key(ended, false);
            let mut f = without_its_provider(&keeper, &journal, charges.clone(), elsewhere);
            assert!(!f.host.has_waiting(), "{case}");
            let notices = f.host.pump(&mut f.session);
            if ended {
                assert!(notices.is_empty(), "{case}: it was told before: {notices:?}");
            } else {
                let reason = failure(&notices);
                assert!(
                    reason.contains("its provider's key or address was changed since it was sent") && reason.ends_with("; it may have been charged"),
                    "{reason}"
                );
            }
            assert!(f.host.pump(&mut f.session).is_empty(), "{case}: it is told once");
            // The next launch finds it as this one left it, however many there are.
            for _ in 0..=nodecraft_engine::run_journal::MAX_PARKED_LAUNCHES {
                let mut next = without_its_provider(&keeper, &journal, log(&f), elsewhere);
                assert!(!next.host.has_waiting() && next.host.pump(&mut next.session).is_empty(), "{case}");
            }
            assert_eq!(journal.saved().unwrap().submitted.len(), 1, "{case}: it is kept for its card's next run");
            decide(&mut f, "released").unwrap();
            f.host.pump(&mut f.session);
            assert!(journal.saved().unwrap().submitted.is_empty(), "{case}: and no longer than that");
            assert_eq!((keeper.sent().len(), statuses(&f).contains(&Charge::Unresolved)), (1, false), "{case}");
        }
    }
}

/// Before the first save of the launch too, and one that was stopped is said to be, once.
#[test]
fn a_decision_right_after_the_launch_is_taken_and_a_stopped_one_is_told_once() {
    let (keeper, journal, charges) = lost_to_a_replaced_key(true, false);
    let mut f = without_its_provider(&keeper, &journal, charges, false);
    decide(&mut f, "released").unwrap();
    assert!(journal.saved().unwrap().submitted.is_empty());
    let (keeper, journal, charges) = lost_to_a_replaced_key(false, true);
    let mut f = without_its_provider(&keeper, &journal, charges, false);
    let notices = f.host.pump(&mut f.session);
    assert!(matches!(notices.as_slice(), [RunNotice::Cancelled { node: PAINTER, .. }]), "{notices:?}");
    assert!(f.host.open_charges().contains(&(C, PAINTER)));
    assert!(f.host.pump(&mut f.session).is_empty() && !f.host.has_waiting());
}

/// Its provider's key is replaced or removed while it waits for its provider or its project.
#[test]
fn a_key_replaced_while_a_lost_request_waits_ends_the_wait() {
    for (elsewhere, removed) in [(false, false), (false, true), (true, false), (true, true)] {
        let (keeper, journal, charges) = lost_to_a_replaced_key(true, false);
        let mut saved = journal.saved().unwrap();
        saved.submitted[0].elsewhere = false;
        journal.save(&saved).unwrap();
        let mut f = without_its_provider(&keeper, &journal, charges.clone(), elsewhere);
        f.host.pump(&mut f.session);
        assert_eq!(f.host.waiting_for_replies().into_iter().collect::<Vec<_>>(), [f.binding.target().clone()]);
        f.host.without_key(&nodecraft_types::ProviderTarget::new("openai", None).unwrap());
        assert!(f.host.has_waiting() && decide(&mut f, "released").is_err(), "another provider's key changes nothing");
        let keeper = keeper.with_key_of(1);
        if removed {
            let target = f.binding.target().clone();
            f.host.without_key(&target);
        }
        use_key(&mut f, 1);
        let binding = f.binding.clone();
        f.host.resume(&f.session, &binding);
        assert!(!f.host.has_waiting() && f.host.waiting_for_replies().is_empty());
        if elsewhere {
            decide(&mut f, "released").unwrap();
            continue;
        }
        // Its card's next run says what it buys, before and after another restart.
        for restart in [false, true] {
            if restart {
                f.host.pump(&mut f.session);
                f = without_its_provider(&keeper, &journal, log(&f), false);
                f.host.install(&mut f.session);
            }
            f.host.pump(&mut f.session);
            let quote = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]})).unwrap();
            assert_eq!(quote["may_pay_again"], json!([{"node": PAINTER, "requests": 1}]), "restart {restart}, removed {removed}");
        }
        run(&mut f);
        assert_eq!((keeper.sent().len(), statuses(&f)), (2, vec![Charge::Unresolved, Charge::Actual]));
    }
}
