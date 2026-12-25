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

/// Every price, status and progress line of the queue ends at one edge, whether its row has a button
/// that stops the job or not, and the button stands beside that edge in the row's first line.
#[test]
fn every_row_of_the_queue_ends_at_the_same_edge() {
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    generated(&mut h);
    h.state_mut().queue_open = true;
    h.state_mut().runs.as_mut().unwrap().test_edit_jobs(every_state);
    h.set_size(Vec2::new(900.0, 1300.0));
    // The card says its price too: out from under the panel.
    h.state_mut().view.pan.x -= 5000.0;
    h.run_steps(8);
    let panel = egui::AreaState::load(&h.ctx, egui::Id::new("nodecraft.queue")).unwrap().rect();
    let texts: Vec<_> = super::super::overview_tests::texts(&h).into_iter().filter(|(_, rect)| panel.contains_rect(*rect)).collect();
    let is_price = |text: &str| text.ends_with(" est.") || text == "Not charged";
    let prices: Vec<Rect> = texts.iter().filter(|(text, _)| is_price(text)).map(|(_, rect)| *rect).collect();
    assert_eq!(prices.len(), 6, "{texts:?}");
    let edge = prices[0].right();
    assert!(prices.iter().all(|rect| (rect.right() - edge).abs() < 1.5), "{prices:?}");
    for status in ["Queued", "Done"] {
        let rect = texts.iter().find(|(text, _)| text == status).unwrap_or_else(|| panic!("{status}: {texts:?}")).1;
        assert!((rect.right() - edge).abs() < 1.5, "{status} {rect:?} ends at {edge}");
    }
    let stops: Vec<Rect> = h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Cancel").map(|button| button.rect()).collect();
    assert_eq!(stops.len(), 3);
    for stop in &stops {
        assert!(stop.left() > edge && stop.right() <= panel.right() - 15.0, "{stop:?} is beside the column that ends at {edge}");
        assert!(prices.iter().any(|price| (price.center().y - stop.center().y).abs() < 2.0), "{stop:?} stands in the line of its price");
    }
    let progress = h
        .output()
        .shapes
        .iter()
        .any(|clipped| matches!(&clipped.shape, egui::Shape::Rect(line) if line.rect.height() < 4.0 && (line.rect.right() - edge).abs() < 1.5));
    assert!(progress, "the progress line ends there too");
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
    let provider = Stubborn { agrees: true, ..stubborn() };
    let made = provider.clone();
    let mut h = chain_running(Box::new(move |_, _| Ok(Arc::new(made.clone()))));
    open_queue(&mut h);
    click(&mut h, "Cancel all");
    frames_until(&mut h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|view| view.stopping)));
    let mut h = sharp(h, WINDOW);
    save(&mut h, "queue-stopping");
    let mut h = scene(making(image(MockModel::new(MockOutput::Image))));
    h.state_mut().queue_open = true;
    let mut h = sharp(h, WINDOW);
    save(&mut h, "queue-empty");
    let short = MockModel { cut_short: Some("the mock stopped before the end"), ..MockModel::new(MockOutput::Image) };
    let mut h = chain_running(making(image(short)));
    frames_until(&mut h, |app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.held().len() == 1));
    open_queue(&mut h);
    let mut h = sharp(h, WINDOW);
    save(&mut h, "queue-held");
    let mut h = sharp(h, SMALL);
    save(&mut h, "queue-held-small");
    let mut h = sharp(chain_asked(making(image(MockModel::new(MockOutput::Image)))), WINDOW);
    save(&mut h, "run-question-partly");
}
