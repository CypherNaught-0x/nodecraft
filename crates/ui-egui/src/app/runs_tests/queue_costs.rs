//! What the queue panel says jobs cost: the settled charge, filters and a total.
use super::*;
use nodecraft_engine::run_jobs::{JobCharge, JobState, JobView};
use nodecraft_types::Money;

fn usd(micros: u64) -> Money {
    Money::new(nodecraft_types::Currency::USD, micros)
}

fn finished(cost: Option<Money>) -> Harness<'static, NodeCraftApp> {
    let mut model = MockModel::new(MockOutput::Image);
    model.cost = cost;
    let mut h = scene(making(image(model)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && !node(app).history.is_empty());
    let deadline = Instant::now() + Duration::from_secs(20);
    while h.output().viewport_output.values().any(|view| view.repaint_delay < Duration::from_secs(5)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    h
}

/// Adds jobs like the finished one, as `edits` leave them.
fn more(h: &mut Harness<'static, NodeCraftApp>, edits: &[&dyn Fn(&mut JobView)]) {
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| {
        let first = jobs.last().unwrap().clone();
        for (n, edit) in (2..).zip(edits) {
            let mut job = first.clone();
            job.key.run = n;
            job.made = None;
            edit(&mut job);
            // Older than the card's own.
            jobs.insert(0, job);
        }
    });
    h.run();
}

fn total(h: &Harness<'static, NodeCraftApp>, said: &str) {
    let parts: Vec<_> = said.split(", ").map(|part| part.replace(' ', "\u{a0}")).collect();
    h.get_by_label(&parts.join(", "));
}

fn mixed(h: &mut Harness<'static, NodeCraftApp>) {
    let open = Some(JobCharge { unresolved: Some(usd(40_000)), ..JobCharge::default() });
    more(
        h,
        &[
            &|job| {
                job.state = JobState::Failed { reason: "network: the connection was lost".into(), cause: Some(nodecraft_providers::ErrorKind::Network) };
                job.charge = open;
            },
            &|job| (job.state, job.charge) = (JobState::Cancelled, open),
            &|job| job.charge = Some(JobCharge { settled: Some(usd(40_000)), ..JobCharge::default() }),
            &|job| {
                job.state = JobState::Running { attempt: 1, waiting: false, position: None, fraction: Some(0.4), message: None, reconnecting: false };
                job.charge = None;
            },
        ],
    );
}

#[test]
fn a_finished_job_shows_what_its_provider_charged_beside_its_estimate() {
    let mut h = finished(Some(usd(30_000)));
    open_queue(&mut h);
    h.get_by_label("0.03 USD charged");
    h.get_by_label("Done (est. 0.04 USD)");
    assert!(h.query_by_label("Total").is_none() && h.query_by_label("Unresolved").is_none(), "one job needs no filter and no total");
}

#[test]
fn filters_list_some_jobs_and_what_those_cost() {
    let mut h = finished(Some(usd(30_000)));
    mixed(&mut h);
    open_queue(&mut h);
    let rows = |h: &Harness<'static, NodeCraftApp>| h.query_all_by_label("mock · mock-image").count();
    assert_eq!(rows(&h), 5);
    h.get_by_label("Total");
    total(&h, "0.03 USD charged, 0.04 USD estimated, 0.04 USD running, 0.08 USD unresolved");
    shoot(&mut h, "queue_all.png");

    let choose = |h: &mut Harness<'static, NodeCraftApp>, filter: &str| {
        press(h, Role::Button, filter);
    };
    choose(&mut h, "Unresolved");
    assert_eq!(rows(&h), 2);
    total(&h, "0.08 USD unresolved");
    shoot(&mut h, "queue_unresolved.png");
    choose(&mut h, "Failed");
    assert_eq!(rows(&h), 1);
    choose(&mut h, "Running");
    assert_eq!(rows(&h), 1);
    total(&h, "0.04 USD running");
    h.get_by_role_and_label(Role::Button, "Running").focus();
    h.run();
    // By keyboard: the next part along is Failed.
    h.key_press(egui::Key::Tab);
    h.run();
    h.key_press(egui::Key::Space);
    h.run();
    assert_eq!(h.query_all_by_label_contains("Failed: ").count(), 1);
    assert_eq!(rows(&h), 1);

    // Nothing of a kind says so, and the panel opened again lists everything.
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(|jobs| jobs.retain(|job| !matches!(job.state, JobState::Failed { .. })));
    h.run();
    h.get_by_label("No job failed");
    h.state_mut().queue_open = false;
    h.run();
    open_queue(&mut h);
    assert_eq!(rows(&h), 4);
}

#[test]
fn a_failure_opened_from_its_card_is_listed_whatever_was_filtered() {
    let mut refusing = MockModel::new(MockOutput::Image);
    refusing.fail = Some(MockFailure::Submit(nodecraft_providers::ErrorKind::Network));
    let mut h = scene(making(image(refusing)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    accept(&mut h);
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    mixed(&mut h);
    open_queue(&mut h);
    press(&mut h, Role::Button, "Running");
    assert_eq!(h.query_all_by_label("mock · mock-image").count(), 1);
    let ctx = h.ctx.clone();
    h.state_mut().show_failure(&ctx, N);
    h.run();
    assert_eq!(h.query_all_by_label("mock · mock-image").count(), 5);
}
