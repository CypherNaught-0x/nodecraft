//! A technique's result counts the model calls that were sent for it, and only those: a job stopped
//! before its turn, or refused at a limit, was never a call.
use super::*;
use nodecraft_engine::run_jobs::JobState;

/// Enough items that some wait for their turn while the others are out.
fn crowd(parallel: bool) -> Fixture {
    let items: Vec<String> = ["a fox".to_owned()].into_iter().chain((0..15).map(|n| format!("an owl {n}"))).collect();
    batch_into(fixture_with(parallel), PLACED, &items.join("\n"))
}

fn made(f: &Fixture) -> bool {
    !f.session.document().canvases()[&C].nodes()[&PLACED].history.is_empty()
}

#[test]
fn a_technique_stopped_at_its_limit_counts_only_the_calls_it_made() {
    for (parallel, limit, sent) in [(false, 130_000, 4), (true, 60_000, 2), (true, 100_000, 3)] {
        let mut f = batch_into(fixture_of(parallel, false, BY_USAGE), PLACED, "a fox\nan owl\na hen");
        *f.canned.says_cost.lock().unwrap() = Some(30_000);
        let q = quote(&mut f, PLACED);
        let accept = json!({"token": q["token"], "partial": true, "unpriced_jobs": 90, "amounts": {}, "stop_at": {"USD": limit}});
        f.session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [PLACED], "accept": accept})).unwrap();
        drive(&mut f);
        // Two models at once: while the first job of one is out, nothing is known of what it costs, so the
        // other may send one more than the limit has room for.
        let asked = f.canned.requests();
        assert!(asked == sent || parallel && asked == sent + 1, "parallel {parallel}, limit {limit}: {asked}");
        // Of the two at once, whose turn comes first isn't said, so it may be that no item has both.
        assert!(made(&f) || parallel, "limit {limit}");
        if made(&f) {
            assert_eq!(calls(&f, PLACED), asked, "parallel {parallel}, limit {limit}");
        }
    }
}

/// Every job still open is stopped, one after the other, as those before it make room for the next: some
/// have just started, and end before their request goes out.
#[test]
fn a_technique_whose_jobs_were_stopped_counts_only_the_calls_it_made() {
    for parallel in [false, true] {
        let stuck = if parallel { "canned-aside|an owl" } else { "draft: an owl" };
        let mut f = crowd(parallel);
        *f.canned.stuck.lock().unwrap() = Some(stuck.into());
        start_node(&mut f, PLACED);
        // The fox is through, and as many owls are out as may be at a time.
        let done = |f: &Fixture| f.host.jobs().iter().filter(|job| job.state == JobState::Done && job.provider.is_some()).count();
        let waiting = |f: &Fixture| f.host.jobs().iter().filter(|job| matches!(job.state, JobState::Queued)).count();
        pump_until(&mut f, "nothing had to wait", |f| done(f) > 0 && waiting(f) > 0 && f.canned.requests() >= done(f) + 4);
        let deadline = Instant::now() + Duration::from_secs(20);
        while f.host.is_busy() {
            let open: Vec<_> = f.host.jobs().iter().filter(|job| !job.state.is_final() && job.provider.is_some()).map(|job| job.key).collect();
            open.into_iter().for_each(|key| drop(f.host.cancel(key)));
            f.host.pump(&mut f.session);
            assert!(Instant::now() < deadline, "the run never ended");
            std::thread::sleep(Duration::from_millis(1));
        }
        if made(&f) {
            assert_eq!(calls(&f, PLACED), f.canned.requests(), "parallel {parallel}");
        }
        let sent = f.host.jobs().iter().filter(|job| job.sent).count();
        assert_eq!(sent, f.canned.requests(), "the queue says no more were sent either");
        let doubtful = f.host.jobs().iter().filter(|job| job.may_have_been_charged()).count();
        let unanswered = f.canned.requests() - done(&f);
        assert!(doubtful <= unanswered, "{doubtful} of {unanswered}");
    }
}
