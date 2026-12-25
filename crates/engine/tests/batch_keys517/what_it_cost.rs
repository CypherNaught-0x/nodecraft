//! What is said about the cost of a job that ended without a result, once somebody knows it: one verdict
//! (`JobView::billed`) that the job list, the bulk retry and the card's own words follow.
use super::*;
use nodecraft_engine::sheet_cmds::batch::RetryHolds;

/// Whether `run.jobs` counts the last job as possibly billed, and why it says it failed.
fn listed(f: &mut Fixture) -> (bool, bool, String) {
    let jobs = f.session.dispatch("run.jobs", &json!({})).unwrap();
    let last = jobs["jobs"].as_array().unwrap().last().unwrap().clone();
    let says = |name: &str| last[name].as_bool().unwrap();
    (says("may_be_billed"), says("may_have_been_charged"), last["reason"].as_str().unwrap_or_default().to_owned())
}

fn waits_for_a_person(f: &Fixture) -> bool {
    let holds = RetryHolds::of(C, &f.host.jobs(), &f.host.held_results(), f.host.possibly_charged());
    let card = (C, PAINTER);
    assert_eq!(holds.maybe_charged.contains(&PAINTER), f.host.possibly_charged().contains(&card));
    holds.maybe_charged.contains(&PAINTER)
}

/// The provider charged nothing, a person found: from then on nobody says that it may have.
#[test]
fn a_charge_a_person_found_was_never_made_is_announced_nowhere_any_more() {
    for cleared in [false, true] {
        let mut f = fixture_on(&Keeper::default(), "a fox");
        f.keeper.set("a fox", Mode::LoseReply);
        failure(&run(&mut f));
        assert!(waits_for_a_person(&f) && f.host.open_charges().contains(&(C, PAINTER)));
        assert_eq!((listed(&mut f).0, listed(&mut f).1), (true, true));
        assert!(f.host.found_uncharged().is_empty());
        if cleared {
            f.host.clear_finished();
            f.host.pump(&mut f.session);
            assert!(waits_for_a_person(&f), "clearing the list settles nothing");
        }
        decide(&mut f, "released").unwrap();
        f.host.pump(&mut f.session);
        assert!(!waits_for_a_person(&f) && f.host.open_charges().is_empty(), "cleared {cleared}");
        assert!(f.host.found_uncharged().contains(&(C, PAINTER)), "so the card can take back what it said");
        if !cleared {
            let (may_be, may_have, reason) = listed(&mut f);
            assert_eq!((may_be, may_have), (false, false));
            assert!(!nodecraft_engine::run_jobs::says_may_be_billed(&reason), "{reason}");
        }
        // The next run is another matter.
        f.keeper.set("a fox", Mode::Withhold);
        failure(&run(&mut f));
        assert!(waits_for_a_person(&f) && f.host.found_uncharged().is_empty());
    }
}

/// One that was billed is no open question any more, but it is still paid for with nothing to show for it:
/// a bulk retry goes on leaving it to the person.
#[test]
fn a_charge_a_person_confirmed_is_known_and_still_not_bought_again_in_bulk() {
    for cleared in [false, true] {
        let mut f = fixture_on(&Keeper::default(), "a fox");
        f.keeper.set("a fox", Mode::LoseReply);
        failure(&run(&mut f));
        if cleared {
            f.host.clear_finished();
        }
        decide(&mut f, "settled").unwrap();
        f.host.pump(&mut f.session);
        assert!(waits_for_a_person(&f) && f.host.open_charges().is_empty() && f.host.found_uncharged().is_empty(), "cleared {cleared}");
        if !cleared {
            let job = f.host.jobs().last().unwrap().clone();
            assert!(job.may_have_been_charged() && !job.is_open_charge(), "{job:?}");
        }
    }
}

/// Another item of the batch that finished after it says nothing about the one that may have been billed.
#[test]
fn a_finished_item_does_not_settle_what_another_may_have_cost() {
    let mut f = fixture();
    f.keeper.set("a fox", Mode::LoseReply);
    run(&mut f);
    assert_eq!(f.host.jobs().iter().filter(|job| job.state == JobState::Done).count(), 1);
    assert!(f.host.possibly_charged().contains(&(C, PAINTER)));
}
