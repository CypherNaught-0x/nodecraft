//! Jobs that were running when NodeCraft stopped, and end after the next launch without a result: each says
//! that it may have been charged, on its card, in the job list and to a bulk retry, unless it is free.
use super::*;
use nodecraft_engine::run_journal::JournalStore;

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
