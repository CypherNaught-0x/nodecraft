//! What a card and the queue say about a charge, before and after somebody knows what became of it.
use super::*;
use nodecraft_engine::run_jobs::{JobState, JobView, says_may_be_billed};

pub(super) fn written(h: &Harness<'static, NodeCraftApp>) -> Vec<String> {
    super::super::overview_tests::texts(h).into_iter().map(|(text, _)| text).collect()
}

/// A run whose job the provider took and then failed: it may have been billed.
fn doubtful() -> Harness<'static, NodeCraftApp> {
    let mut taken = MockModel::new(MockOutput::Image);
    (taken.polls, taken.fail) = (1, Some(MockFailure::Job(nodecraft_providers::ErrorKind::Expired)));
    let mut h = scene(making(image(taken)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    h.run();
    h
}

/// Records what became of the only open charge.
pub(super) fn decide(h: &mut Harness<'static, NodeCraftApp>, outcome: &str) {
    let page = h.state_mut().session.dispatch("usage.unresolved", &json!({})).unwrap();
    assert_eq!(page["total"], 1, "{page}");
    let charge = &page["charges"][0];
    let mut decision = json!({"provider": charge["provider"], "key": charge["key"], "token": charge["token"], "outcome": outcome});
    if outcome == "settled" {
        (decision["currency"], decision["micros"]) = (json!("USD"), json!(40_000));
    }
    h.state_mut().session.dispatch("usage.resolve_unresolved", &decision).unwrap();
    // The host reads the log on its next frame.
    frames_until(h, |app| app.runs.as_ref().is_some_and(|runs| !runs.card(C, N).open_charge));
    h.run();
}

#[test]
fn a_card_stops_announcing_a_charge_once_a_person_found_what_became_of_it() {
    for (outcome, says) in [("released", "Not charged."), ("settled", "It was billed.")] {
        for cleared in [false, true] {
            let case = format!("{outcome}, cleared {cleared}");
            let mut h = doubtful();
            h.get_by_label("The provider lost the job. Run it again; it may already have been charged.");
            assert!(h.state().runs.as_ref().unwrap().card(C, N).open_charge);
            if cleared {
                h.state_mut().runs.as_mut().unwrap().clear_finished();
                frames_until(&mut h, |_| true);
                h.get_by_label("The provider lost the job. Run it again; it may already have been charged.");
            }
            decide(&mut h, outcome);
            let texts = written(&h);
            assert!(!texts.iter().any(|text| says_may_be_billed(text)), "{case}: {texts:?}");
            h.get_by_label_contains(says);
            let card = h.state().runs.as_ref().unwrap().card(C, N);
            assert_eq!((card.maybe_charged, card.open_charge), (outcome == "settled", false), "{case}");
            open_queue(&mut h);
            let texts = written(&h);
            assert!(!texts.iter().any(|text| says_may_be_billed(text) || text.contains("cost unresolved")), "{case}: {texts:?}");
        }
    }
}

/// How often `text` says that something may be charged.
fn doubts(text: &str) -> usize {
    ["may still be billed", "may have been billed", "may already have been charged", "may have been charged"]
        .iter()
        .map(|words| text.matches(words).count())
        .sum()
}

/// Whatever a failure, its advice and the account of charges have to say of it: each place says once that it
/// may be charged.
#[test]
fn a_failure_says_once_that_it_may_be_charged() {
    use nodecraft_providers::ErrorKind;
    for fail in [
        MockFailure::Job(ErrorKind::Expired),
        MockFailure::Job(ErrorKind::JobFailed),
        MockFailure::LostReply(ErrorKind::Malformed),
        MockFailure::Poll(ErrorKind::Expired),
    ] {
        let mut h = scene(making(image(MockModel { polls: 1, fail: Some(fail), ..MockModel::new(MockOutput::Image) })));
        press(&mut h, Role::Button, "Generate");
        frames_until(&mut h, |app| app.run_confirm.is_some());
        accept(&mut h);
        super::super::runs::LATER_MS.set(3_600_000);
        frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
        super::super::runs::LATER_MS.set(0);
        h.run();
        let app = h.state();
        let runs = app.runs.as_ref().unwrap();
        assert!(runs.card(C, N).open_charge, "{fail:?}");
        let hover = super::super::queue_panel::card_status(runs, C, N, app.theme.tokens()).unwrap().why.unwrap();
        assert_eq!(doubts(&hover), 1, "{fail:?}: {hover}");
        assert!(app.notices.visible().all(|notice| doubts(&notice.text) <= 1), "{fail:?}");
        let on_the_card: Vec<String> = written(&h).into_iter().filter(|text| doubts(text) > 0).collect();
        assert!(!on_the_card.is_empty() && on_the_card.iter().all(|text| doubts(text) == 1), "{fail:?}: {on_the_card:?}");
        // In the queue, with its details unfolded.
        let ctx = h.ctx.clone();
        h.state_mut().show_failure(&ctx, N);
        h.run();
        let texts = written(&h);
        assert!(texts.iter().all(|text| doubts(text) <= 1), "{fail:?}: {texts:?}");
        let hint = texts.iter().filter(|text| text.contains("it may already have been charged")).count();
        assert!(hint <= 1 + usize::from(on_the_card.iter().any(|text| text.contains("it may already have been charged"))), "{fail:?}: {texts:?}");
    }
}

/// A run that buys what the last one may already have been charged for says so before anything is sent.
#[test]
fn a_run_that_may_pay_a_second_time_says_so_first() {
    for (outcome, warns) in [(None, true), (Some("released"), false), (Some("settled"), false)] {
        let mut h = doubtful();
        if let Some(outcome) = outcome {
            decide(&mut h, outcome);
        }
        let again = if h.query_by_role_and_label(Role::Button, "Try again").is_some() { "Try again" } else { "Generate" };
        press(&mut h, Role::Button, again);
        frames_until(&mut h, |app| app.run_confirm.is_some());
        h.run();
        let said = "1 request of the last run may already have been charged, without bringing a result. It is sent anew here, and charged again.";
        assert_eq!(h.query_by_label_contains(said).is_some(), warns, "{outcome:?}: {:?}", written(&h));
    }
}

/// Free work is stopped without a word about a bill, and what costs something is still counted.
#[test]
fn stopping_everything_speaks_of_a_bill_only_for_what_costs_something() {
    let running = || JobState::Running { attempt: 1, waiting: false, position: None, fraction: None, message: None, reconnecting: false };
    let job = |state, priced: bool, sent: bool| {
        let mut view = JobView::fixture(C, N, state);
        (view.provider, view.priced, view.sent) = (Some("mock".into()), priced, sent);
        view
    };
    let said = |jobs: &[JobView]| super::super::queue_panel::may_be_billed(jobs);
    assert_eq!(said(&[job(running(), false, true), job(running(), false, true)]), ("None of these costs anything".into(), false));
    // A server's workflow with paid partner nodes costs something.
    assert_eq!(said(&[job(running(), false, true), job(running(), true, true)]), ("1 is already running and may still be billed".into(), true));
    assert_eq!(said(&[job(running(), false, true), job(JobState::Queued, true, false)]), ("Nothing that costs money has been sent yet".into(), false));
    assert_eq!(said(&[job(JobState::Queued, true, false)]), ("None of these has been sent yet".into(), false));
    let mut stopping = job(running(), false, true);
    stopping.cancel_requested = true;
    assert_eq!(said(&[stopping]), (String::new(), false));
}
