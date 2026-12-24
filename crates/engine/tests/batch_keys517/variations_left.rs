//! Going on with a card whose runs made some of its variations, however the last of them ended
//! (#1239): what is missing is read off the results the card holds, so finished ones are neither made
//! again nor taken for more than they are.
use super::stop_at::{at_the_limit, metered, quote, spent, start_with, varied};
use super::*;
use nodecraft_engine::run_host::VariationsLeft::{self, All, Missing as Left, Unknown};
use nodecraft_engine::run_journal::MemoryJournal;

const SIX_JOBS: usize = 6;

fn left(f: &Fixture) -> VariationsLeft {
    f.host.variations_left(&f.session, C, PAINTER)
}

/// What the window sends for going on.
fn asked(f: &Fixture) -> serde_json::Value {
    let mut request = json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]});
    if let Left(missing) = left(f)
        && missing > 0
    {
        request["variations"] = json!({(PAINTER.to_string()): missing});
    }
    request
}

/// Goes on, at most to `stop_at` micro-dollars. How many jobs were quoted, and why it failed if it did.
fn go_on(f: &mut Fixture, stop_at: u64) -> (u64, Option<String>) {
    let mut request = asked(f);
    let q = f.session.dispatch("run.quote", &request).unwrap();
    let jobs = q["usual"][0]["jobs"].as_u64().unwrap_or_else(|| panic!("{q}"));
    request["accept"] = json!({"token": q["token"], "partial": true, "unpriced_jobs": jobs, "amounts": {}, "stop_at": {"USD": stop_at}});
    f.session.dispatch("run.start", &request).unwrap();
    let notices = drive(f);
    (jobs, notices.iter().find_map(|notice| if let RunNotice::Failed { reason, .. } = notice { Some(reason.clone()) } else { None }))
}

/// `count` variations wanted, of which `finished` were made before the limit of the first run.
fn stopped(count: usize, finished: usize, cached: bool) -> Fixture {
    let mut f = metered();
    varied(&mut f, count);
    f.session.dispatch("node.cache_set", &json!({"canvas": C, "id": PAINTER, "enabled": cached})).unwrap();
    let q = quote(&mut f);
    let finished = u64::try_from(finished).unwrap();
    start_with(&mut f, &q, json!({"USD": 30_000 * finished + 10_000})).unwrap();
    drive(&mut f);
    f
}

/// (a), (b) and (d): a run that goes on and can't afford a single job leaves as many missing as before,
/// says so, and the next one makes those and no others.
#[test]
fn a_run_that_went_on_and_made_nothing_forgets_nothing() {
    for cached in [false, true] {
        for finished in [1, 2, 3] {
            let mut f = stopped(4, finished, cached);
            let missing = 4 - finished;
            let case = format!("{missing} missing, cached {cached}");
            assert_eq!((made(&f), left(&f)), (finished, Left(missing)), "{case}");
            for _ in 0..2 {
                let (jobs, reason) = go_on(&mut f, 20_000);
                assert_eq!((jobs, f.keeper.billed()), (missing as u64, finished), "{case}");
                let reason = reason.unwrap();
                assert!(reason.starts_with(&format!("{missing} of 4 variations didn't finish: budget: ")), "{case}: {reason}");
                assert!(nodecraft_engine::run_jobs::is_limit_stop(&reason), "{reason}");
                assert_eq!(left(&f), Left(missing), "{case}");
            }
            assert!(at_the_limit(&f) >= missing, "{case}");
            assert_eq!(go_on(&mut f, 200_000), (missing as u64, None), "{case}");
            assert_eq!((f.keeper.billed(), made(&f), spent(&f)), (4, 4, 120_000), "{case}: four in all");
            assert_eq!(left(&f), Left(0), "{case}");
        }
    }
}

/// Each run makes one more: the count goes down by one, and the reason speaks of the card's four.
#[test]
fn going_on_step_by_step_makes_each_variation_once() {
    let mut f = stopped(4, 1, false);
    for (finished, missing) in [(1usize, 3usize), (2, 2), (3, 1)] {
        assert_eq!((made(&f), left(&f)), (finished, Left(missing)));
        let (jobs, reason) = go_on(&mut f, 40_000);
        assert_eq!(jobs, missing as u64);
        let still = missing - 1;
        let said = reason.map(|reason| reason.starts_with(&format!("{still} of 4 variations didn't finish: ")));
        assert_eq!(said, (still > 0).then_some(true));
    }
    assert_eq!((f.keeper.billed(), made(&f)), (4, 4));
}

/// (c): it ends for another reason, which every way of trying again goes on from.
#[test]
fn a_run_that_went_on_and_failed_or_was_stopped_forgets_nothing() {
    for finished in [2, 3] {
        for mode in [Mode::Fail, Mode::Hang] {
            let mut f = stopped(4, finished, false);
            let missing = 4 - finished;
            f.keeper.set("a fox", mode);
            let jobs = if mode == Mode::Hang {
                let mut request = asked(&f);
                let q = f.session.dispatch("run.quote", &request).unwrap();
                request["accept"] = json!({"token": q["token"], "partial": true, "unpriced_jobs": missing, "amounts": {}});
                f.session.dispatch("run.start", &request).unwrap();
                pump_until(&mut f, "a job is out", |f| f.keeper.billed() > finished);
                f.host.cancel_all();
                let notices = drive(&mut f);
                assert!(notices.iter().any(|notice| matches!(notice, RunNotice::Cancelled { .. })), "{notices:?}");
                q["usual"][0]["jobs"].as_u64().unwrap()
            } else {
                let (jobs, reason) = go_on(&mut f, 1_000_000);
                assert!(reason.as_ref().is_some_and(|reason| reason.starts_with(&format!("{missing} of 4 variations didn't finish: "))), "{reason:?}");
                jobs
            };
            assert_eq!((jobs, made(&f), left(&f)), (missing as u64, finished, Left(missing)), "{mode:?}");
            f.keeper.set("a fox", Mode::Answer);
            assert_eq!(go_on(&mut f, 1_000_000), (missing as u64, None), "{mode:?}");
            assert_eq!((made(&f), left(&f)), (4, Left(0)), "{mode:?}");
        }
    }
}

/// (e): what the card holds and asks for decides, not what a run was asked for.
#[test]
fn what_the_card_holds_and_asks_for_decides_what_is_missing() {
    // One finished result undone, or all of them.
    let mut f = stopped(4, 2, false);
    f.session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!((made(&f), left(&f)), (1, Left(3)));
    f.session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!((made(&f), left(&f)), (0, All));
    f.session.dispatch("edit.redo", &json!({})).unwrap();
    f.session.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!((made(&f), left(&f)), (2, Left(2)), "and done again");

    // Undone after a run that went on: that one's results don't come back, and nothing is short.
    assert!(go_on(&mut f, 40_000).1.is_some());
    assert_eq!((made(&f), left(&f)), (3, Left(1)));
    f.session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!((made(&f), left(&f)), (2, Left(2)));

    // The card asks for more, for fewer, for as many as it has.
    for (count, expected) in [(SIX_JOBS, Left(4)), (3, Left(1)), (2, Left(0)), (1, Left(0)), (4, Left(2))] {
        f.session.dispatch("node.variations_set", &json!({"canvas": C, "id": PAINTER, "count": count})).unwrap();
        assert_eq!(left(&f), expected, "{count} asked for");
    }
    f.session.dispatch("node.variations_set", &json!({"canvas": C, "id": PAINTER, "count": SIX_JOBS})).unwrap();
    assert_eq!(go_on(&mut f, 1_000_000), (4, None));
    assert_eq!((made(&f), left(&f)), (SIX_JOBS, Left(0)));

    // Another prompt: none of what it holds was made from that.
    let mut f = stopped(4, 2, false);
    let source = json!({"canvas": C, "id": NodeId::from_bytes([4; 16]), "name": "text", "value": {"type": "text", "value": "an owl"}});
    f.session.dispatch("node.param_set", &source).unwrap();
    assert_eq!(left(&f), All);
    f.session.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(left(&f), Left(2), "the same one again");

    // Run for all four afresh: what was made before is no part of those.
    let q = quote(&mut f);
    assert_eq!(q["usual"][0]["jobs"], 4);
    start_with(&mut f, &q, json!({"USD": 40_000})).unwrap();
    drive(&mut f);
    assert_eq!((made(&f), left(&f)), (3, Left(3)));
}

/// On a canvas that lays variations out, each finished one is on a card of its own.
#[test]
fn variations_on_cards_of_their_own_are_finished_too() {
    let mut f = metered();
    varied(&mut f, 4);
    f.session.dispatch("canvas.set_variation_cards", &json!({"canvas": C, "cards": true})).unwrap();
    let q = quote(&mut f);
    start_with(&mut f, &q, json!({"USD": 100_000})).unwrap();
    drive(&mut f);
    assert_eq!((f.keeper.billed(), made(&f), left(&f)), (3, 1, Left(1)));
    assert_eq!(go_on(&mut f, 100_000), (1, None));
    assert_eq!((f.keeper.billed(), left(&f)), (4, Left(0)));
}

/// (e), a restart between the stops: without a run to go on from nothing is promised, and where a job of
/// the last session is still followed, what that run was for is known again.
#[test]
fn after_a_restart_only_what_is_known_is_said() {
    let f = stopped(4, 2, false);
    let project = f.session.document().clone();
    let log = f.budget.log.lock().unwrap().clone();
    let f = fixture_with(&f.keeper.after_a_quit(), project, log, catalog(super::stop_at::UNKNOWN), 1);
    assert_eq!((made(&f), left(&f)), (2, Unknown));
    assert_eq!(nodecraft_engine::run_host::made_as_it_is(&f.session, C, PAINTER), 2);

    // The first run, and one that went on with two, cut off with their jobs at the provider, which
    // finishes all of them but one.
    for goes_on in [false, true] {
        let journal = MemoryJournal::default();
        let mut f = if goes_on { stopped(4, 2, false) } else { metered() };
        if !goes_on {
            varied(&mut f, 4);
        }
        f.host.open_journal(Box::new(journal.clone())).unwrap();
        f.keeper.set("a fox", Mode::Hang);
        let mut request = asked(&f);
        let q = f.session.dispatch("run.quote", &request).unwrap();
        request["accept"] = json!({"token": q["token"], "partial": true, "unpriced_jobs": 4, "amounts": {}});
        f.session.dispatch("run.start", &request).unwrap();
        let out = 4 - made(&f);
        pump_until(&mut f, "the jobs are out", |_| {
            journal.saved().is_some_and(|saved| saved.submitted.iter().filter(|job| !job.handle.remote_id.is_empty()).count() == out)
        });
        f.host.shut_down();
        let keeper = f.keeper.after_a_quit();
        keeper.set("a fox", Mode::Answer);
        let failing = keeper.sent().last().cloned().unwrap();
        keeper.jobs.lock().unwrap().get_mut(&failing).unwrap().failed = true;
        let mut f = fixture_with(&keeper, f.session.document().clone(), UsageLog::default(), catalog(super::stop_at::UNKNOWN), 1);
        f.host.open_journal(Box::new(journal)).unwrap();
        let binding = f.binding.clone();
        f.host.resume(&f.session, &binding);
        let notices = drive(&mut f);
        assert_eq!(notices.iter().filter(|notice| matches!(notice, RunNotice::Failed { .. })).count(), 1, "{notices:?}");
        assert_eq!((made(&f), left(&f)), (3, Left(1)), "goes on: {goes_on}");
        assert_eq!(go_on(&mut f, 1_000_000), (1, None), "goes on: {goes_on}");
        assert_eq!((made(&f), f.keeper.billed()), (4, 5), "the one that failed was made again, and no other");
    }
}

/// A card whose results don't say what they were made from can't be gone on with.
#[test]
fn results_of_unknown_origin_leave_it_open() {
    let f = stopped(4, 2, false);
    let mut project = f.session.document().clone();
    let node = project.canvases()[&C].nodes()[&PAINTER].clone();
    for made in &node.history {
        let unknown = Generation { input_hash: None, ..made.clone() };
        nodecraft_graph::Changeset::new(vec![
            Change::SetActiveGeneration { canvas: C, id: PAINTER, generation: None },
            Change::RemoveGeneration { canvas: C, id: PAINTER, generation: made.id },
            Change::AddGeneration { canvas: C, id: PAINTER, index: 0, generation: unknown },
        ])
        .apply(&mut project)
        .unwrap();
    }
    let f = fixture_with(&f.keeper, project, UsageLog::default(), catalog(super::stop_at::UNKNOWN), 1);
    assert_eq!(left(&f), Unknown);
}

/// Result details say what each result cost, whichever runs made it (#1232).
#[test]
fn what_was_made_in_several_runs_says_what_it_cost() {
    // Each variation its own job, the ones made by going on too.
    let mut f = stopped(4, 2, false);
    go_on(&mut f, 20_000);
    go_on(&mut f, 1_000_000);
    let history = f.session.document().canvases()[&C].nodes()[&PAINTER].history.clone();
    let mut keys = std::collections::BTreeSet::new();
    for made in &history {
        let at = nodecraft_engine::result_settings::Recorded { canvas: C, id: PAINTER, generation: made.id, call: 0 };
        let cost = f.session.result_settings(at).unwrap().cost;
        assert_eq!((cost.calls, cost.sent, cost.traced, cost.says.as_str()), (1, 1, true, "0.03 USD"), "{cost:?}");
        keys.extend(made.job_keys.clone().unwrap());
    }
    assert_eq!((history.len(), keys.len()), (4, 4));

    // A batch has all of its jobs behind it, and so far those it made.
    let mut f = metered();
    for (limit, calls, says) in [(70_000, 2, "0.06 USD"), (20_000, 2, "0.06 USD"), (1_000_000, 5, "0.15 USD")] {
        let q = quote(&mut f);
        start_with(&mut f, &q, json!({"USD": limit})).unwrap();
        drive(&mut f);
        let cost = details(&mut f, 0).cost;
        assert_eq!((cost.calls, cost.sent, cost.traced, cost.says.as_str()), (calls, calls, true, says), "{cost:?}");
        assert_eq!(active(&f).job_keys.unwrap().len(), calls);
    }
}
