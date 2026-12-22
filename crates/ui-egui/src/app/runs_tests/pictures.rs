//! Pictures of the queue and of what is asked before a run, for a person to look at beside the
//! design (`NODECRAFT_SHOTS=/abs/folder … -E 'test(pictures_)'`).
use nodecraft_engine::run_jobs::{JobKey, JobState, JobView};

use super::*;
use crate::theme::ThemeKind;

fn save(h: &mut Harness<'static, NodeCraftApp>, name: &str) {
    let Some(dir) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    for (kind, theme) in [(ThemeKind::Dark, "dark"), (ThemeKind::Light, "light")] {
        h.state_mut().theme = kind;
        crate::theme::apply(&h.ctx, kind);
        h.run_steps(8);
        h.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}-{theme}.png"))).unwrap();
    }
}

const WINDOW: Vec2 = Vec2::new(1200.0, 850.0);
const SMALL: Vec2 = Vec2::new(640.0, 400.0);

/// The same app in a window of `size`, as sharp as on a good screen.
fn sharp(h: Harness<'static, NodeCraftApp>, size: Vec2) -> Harness<'static, NodeCraftApp> {
    let builder = Harness::builder().with_size(size).with_pixels_per_point(2.0).with_max_steps(120);
    let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), h.into_state());
    h.run_steps(8);
    h
}

/// One job of each kind, made from the one that ran.
fn every_state(jobs: &mut Vec<JobView>) {
    let made = jobs.first().unwrap().clone();
    let running = |fraction, message: Option<&str>| JobState::Running {
        attempt: 1,
        waiting: false,
        position: None,
        fraction,
        message: message.map(str::to_owned),
        reconnecting: false,
    };
    let failed = |reason: &str| JobState::Failed { reason: reason.to_owned(), cause: None };
    let states = [
        (JobState::Done, true),
        (JobState::Cancelled, false),
        (failed("the provider was busy (try again later): 503"), false),
        (JobState::Queued, false),
        (running(None, Some("Checking the picture for what the provider refuses")), true),
        (running(Some(0.42), None), true),
    ];
    jobs.clear();
    for (at, (state, sent)) in states.into_iter().enumerate() {
        let mut job = made.clone();
        (job.key, job.state, job.sent) = (JobKey { run: at as u64, job: made.key.job }, state, sent);
        jobs.push(job);
    }
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_queue_and_the_run_question() {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    generated(&mut h);
    let mut h = sharp(h, WINDOW);
    h.state_mut().queue_open = true;
    h.run_steps(8);
    save(&mut h, "queue-done");
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(every_state);
    h.run_steps(8);
    save(&mut h, "queue-all");
    let mut h = sharp(h, SMALL);
    save(&mut h, "queue-all-small");
    let mut h = sharp(h, WINDOW);
    h.get_all_by_label(super::super::queue_panel::SHOW_DETAILS).last().unwrap().click();
    h.run_steps(8);
    save(&mut h, "queue-details");
    h.state_mut().queue_open = false;
    h.state_mut().request_runs(vec![N], super::super::generate::RunKind::Generate).unwrap();
    frames_until(&mut h, |app| app.run_confirm.is_some());
    let mut h = sharp(h, WINDOW);
    save(&mut h, "run-question");
    let mut h = sharp(h, SMALL);
    save(&mut h, "run-question-small");

    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = sharp(chain_running(making(image(slow))), WINDOW);
    h.state_mut().queue_open = true;
    save(&mut h, "queue-behind");
    let mut h = sharp(chain_asked(making(image(MockModel::new(MockOutput::Image)))), WINDOW);
    save(&mut h, "run-question-partly");
}
