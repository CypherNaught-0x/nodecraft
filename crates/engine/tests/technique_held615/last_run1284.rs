//! What `run.quote` says a card's last run cost (#1284) while a job from before a restart waits to be
//! followed, is followed, and has ended: only what belongs to that job's own step waits for it.
use super::*;
use nodecraft_engine::run_journal::MemoryJournal;

const BY_USAGE: &str = r#"type = "by_usage", currency = "USD""#;

/// What the last run of `node`'s one step cost, in millionths of a dollar, and whether that is all of it.
fn last(f: &mut Fixture, node: NodeId) -> Option<(u64, bool)> {
    let quote = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [node]})).unwrap();
    let of_node: Vec<_> = quote["usual"].as_array().unwrap().iter().filter(|step| step["node"] == json!(node)).collect();
    let [step] = of_node[..] else { panic!("{quote}") };
    Some((step["last"]["micros"].as_u64()?, step["last"]["whole"].as_bool()?))
}

/// Runs `nodes` with every answer costing `cost`.
fn start_at(f: &mut Fixture, nodes: &[NodeId], cost: u64) {
    *f.canned.says_cost.lock().unwrap() = Some(cost);
    let mut request = json!({"canvas": C, "mode": "selected", "nodes": nodes});
    let quote = f.session.dispatch("run.quote", &request).unwrap();
    request["accept"] = json!({"token": quote["token"], "partial": true, "unpriced_jobs": 3, "amounts": {}});
    f.session.dispatch("run.start", &request).unwrap();
}

/// The first launch: the writer's card alone at 0.01 USD, then `nodes` at 0.03 USD with the call for `stuck`
/// still out once `charged` jobs are charged and saved.
fn quit_with_one_out(journal: &MemoryJournal, nodes: &[NodeId], stuck: &str, charged: usize) {
    let mut f = batched_of(BY_USAGE);
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    start_at(&mut f, &[WRITER], 10_000);
    pump_until(&mut f, "the first run never finished", |f| !f.host.is_busy());
    assert_eq!(last(&mut f, WRITER), Some((10_000, true)));
    *f.canned.stuck.lock().unwrap() = Some(stuck.into());
    start_at(&mut f, nodes, 30_000);
    pump_until(&mut f, "the job that is out was never saved", |_| {
        journal.saved().is_some_and(|saved| saved.usage.entries().count() == charged && saved.submitted.iter().any(|job| job.handle.remote_id.ends_with(stuck)))
    });
    f.host.shut_down();
}

/// The next launch, whose provider can't be asked yet; `stuck` still runs there and will cost 0.04 USD.
fn relaunched(journal: &MemoryJournal, stuck: &str) -> Fixture {
    let mut f = batched_of(BY_USAGE);
    *f.canned.stuck.lock().unwrap() = Some(stuck.into());
    *f.canned.says_cost.lock().unwrap() = Some(40_000);
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    f.host.install(&mut f.session);
    f.host.pump(&mut f.session);
    f
}

fn resume(f: &mut Fixture) {
    let mut routing = ProviderRouting::new();
    let binding = routing.bind_default(Arc::new(f.canned.clone())).unwrap();
    f.host.resume(&f.session, &binding);
    f.host.pump(&mut f.session);
    assert!(f.host.is_busy());
}

fn finish(f: &mut Fixture) {
    *f.canned.stuck.lock().unwrap() = None;
    pump_until(f, "the followed job never ended", |f| !f.host.is_busy());
    assert_eq!(f.canned.requests(), 0, "followed, never sent again");
}

#[test]
fn a_run_followed_after_a_restart_isnt_the_last_one_until_it_is_done() {
    let journal = MemoryJournal::default();
    quit_with_one_out(&journal, &[WRITER], "Describe the sea", 1);
    let mut f = relaunched(&journal, "Describe the sea");
    assert_eq!(last(&mut f, WRITER), Some((10_000, true)), "it waits");
    resume(&mut f);
    assert_eq!(last(&mut f, WRITER), Some((10_000, true)), "it is followed");
    finish(&mut f);
    assert_eq!(last(&mut f, WRITER), Some((40_000, true)));
}

#[test]
fn a_techniques_followed_job_holds_back_its_own_step_alone_and_is_charged_to_it() {
    let journal = MemoryJournal::default();
    quit_with_one_out(&journal, &[WRITER, DRAFTS], "an owl", 3);
    let mut f = relaunched(&journal, "an owl");
    let at = |f: &mut Fixture| (last(f, WRITER), last(f, DRAFTS));
    assert_eq!(at(&mut f), (Some((30_000, true)), None), "the writer's card is done and the Technique isn't");
    resume(&mut f);
    assert_eq!(at(&mut f), (Some((30_000, true)), None));
    finish(&mut f);
    assert_eq!(at(&mut f), (Some((30_000, true)), Some((70_000, true))), "both jobs of the Technique's step");
    let log = f.session.usage_log().unwrap();
    assert!(log.entries().all(|entry| entry.node != DRAFTS && entry.model == MODEL), "each is charged to the step and model it was for");
}
