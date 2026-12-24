//! Asking for the person when a run ends or needs a decision out of sight (#1233), read off the
//! window commands the app sends. [`Away`] drives the app as eframe drives a window that isn't
//! drawn: only its logic runs, and only when the app itself asked for another frame.
use super::*;
use egui::{UserAttentionType, ViewportCommand, ViewportId};
use nodecraft_engine::run_host::{NewsKind, RunNews};
use nodecraft_engine::settings::{Location, SettingsStore};

const CALL: UserAttentionType = UserAttentionType::Informational;
const BACK: UserAttentionType = UserAttentionType::Reset;
/// Longer than what counts as short.
const LONG_MS: u64 = 60_000;

/// Moves the runs' clock ahead for one test, whatever becomes of it.
struct Later;
impl Later {
    fn by(ms: u64) -> Self {
        crate::app::runs::LATER_MS.set(ms);
        Self
    }
}
impl Drop for Later {
    fn drop(&mut self) {
        crate::app::runs::LATER_MS.set(0);
    }
}

fn asked<'a>(commands: impl IntoIterator<Item = &'a ViewportCommand>) -> Vec<UserAttentionType> {
    commands.into_iter().filter_map(|command| if let ViewportCommand::RequestUserAttention(kind) = command { Some(*kind) } else { None }).collect()
}

/// The window, minimised or covered: what it asked for, and when it wants its next turn.
struct Away {
    asked: Vec<UserAttentionType>,
    turns: usize,
    next: Arc<Mutex<Option<Duration>>>,
}

impl Away {
    fn from(h: &Harness<'static, NodeCraftApp>) -> Self {
        let next = Arc::new(Mutex::new(Some(Duration::ZERO)));
        let wanted = Arc::clone(&next);
        h.ctx.set_request_repaint_callback(move |info| {
            let mut next = wanted.lock().unwrap();
            *next = Some(next.map_or(info.delay, |delay| delay.min(info.delay)));
        });
        Self { asked: Vec::new(), turns: 0, next }
    }

    /// One turn as eframe gives it to a window it doesn't draw, `App::logic` alone.
    fn turn(&mut self, h: &mut Harness<'static, NodeCraftApp>) {
        *self.next.lock().unwrap() = None;
        let mut input = egui::RawInput { focused: false, ..Default::default() };
        let window = input.viewports.entry(ViewportId::ROOT).or_default();
        (window.minimized, window.focused) = (Some(true), Some(false));
        let ctx = h.ctx.clone();
        let output = ctx.run_logic(&input, |ctx| eframe::App::logic(h.state_mut(), ctx, &mut eframe::Frame::_new_kittest()));
        self.asked.extend(output.viewport_commands.values().flat_map(asked));
        self.turns += 1;
    }

    /// Turns until `done`, each only once the app's own wish for it is due: without one the window
    /// would sleep until somebody looked at it again.
    fn until(&mut self, h: &mut Harness<'static, NodeCraftApp>, done: impl Fn(usize, &NodeCraftApp) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(self.turns, h.state()) {
            let wait = self.next.lock().unwrap().expect("the app asked for no other frame while its run went on");
            assert!(Instant::now() < deadline, "never got there; notice: {:?}", h.state().notice);
            std::thread::sleep(wait.min(Duration::from_millis(100)));
            self.turn(h);
        }
    }
}

/// Drawn frames of a window that is in sight but not in front, or in front, until `done`.
fn drawn_until(h: &mut Harness<'static, NodeCraftApp>, front: bool, done: impl Fn(&NodeCraftApp) -> bool) -> Vec<UserAttentionType> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    h.input_mut().focused = front;
    h.step();
    loop {
        let over = done(h.state());
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        h.step();
        seen.extend(h.output().viewport_output.values().flat_map(|output| asked(&output.commands)));
        if over {
            return seen;
        }
        assert!(Instant::now() < deadline, "never got there; notice: {:?}", h.state().notice);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The scene with its one card at the provider, which goes on until `go` is set.
fn running() -> (Harness<'static, NodeCraftApp>, Stubborn) {
    let provider = stubborn();
    let made = provider.clone();
    let mut h = scene(Box::new(move |_, _| Ok(Arc::new(made.clone()))));
    start(&mut h);
    (h, provider)
}

fn start(h: &mut Harness<'static, NodeCraftApp>) {
    press(h, Role::Button, "Generate");
    frames_until(h, |app| app.run_confirm.is_some());
    accept(h);
    frames_until(h, |app| app.runs.as_ref().is_some_and(|runs| runs.jobs().iter().any(|view| view.sent)));
}

fn store(dir: &std::path::Path, runs: bool) -> SettingsStore {
    let mut store = nodecraft_engine::settings::open(Location::Dir(dir.to_path_buf())).0;
    store.update(|kept| kept.notices.runs = runs);
    store.flush().unwrap();
    store
}

/// One frame's reading of `news`, with the window in front or away.
fn frame(h: &mut Harness<'static, NodeCraftApp>, front: bool, news: &[RunNews]) -> Vec<UserAttentionType> {
    let ctx = h.ctx.clone();
    let output = ctx.run_logic(&egui::RawInput { focused: front, ..Default::default() }, |ctx| h.state_mut().attention_frame(ctx, news, false));
    output.viewport_commands.values().flat_map(asked).collect()
}

/// What `news` makes of a window that was left `away_ms` ago.
fn left(h: &mut Harness<'static, NodeCraftApp>, away_ms: u64, news: &[RunNews]) -> Vec<UserAttentionType> {
    frame(h, true, &[]);
    frame(h, false, &[]);
    let _clock = Later::by(away_ms);
    frame(h, false, news)
}

fn news(run: u64, kind: NewsKind, took_ms: u64) -> RunNews {
    RunNews { run: Some(run), kind, took_ms: Some(took_ms) }
}

fn plain() -> Harness<'static, NodeCraftApp> {
    scene(making(image(MockModel::new(MockOutput::Image))))
}

/// Minimised, the app draws nothing and egui runs no pass. The run's end is noticed and asked about
/// all the same, by the frames the app asks for itself.
#[test]
fn a_window_that_is_not_drawn_hears_of_the_end_and_calls_once() {
    let (mut h, provider) = running();
    let passes = h.ctx.cumulative_pass_nr();
    let mut away = Away::from(&h);
    away.until(&mut h, |turns, _| turns == 5);
    assert_eq!(away.asked, [], "it is still running");
    let _clock = Later::by(LONG_MS);
    provider.go.store(true, Ordering::SeqCst);
    away.until(&mut h, |_, app| idle(app));
    assert_eq!(node(h.state()).history.len(), 1, "recorded out of sight");
    assert_eq!(away.asked, [CALL]);
    for _ in 0..5 {
        away.turn(&mut h);
    }
    assert_eq!(away.asked, [CALL], "once");
    assert_eq!(h.ctx.cumulative_pass_nr(), passes, "nothing was drawn");

    // Taken back as soon as somebody is there, and once.
    assert_eq!(drawn_until(&mut h, true, |_| true), [BACK]);
    assert_eq!(drawn_until(&mut h, true, |_| true), []);
}

/// A save's disk work, run when the test says so.
#[derive(Default)]
struct Disk(Mutex<Vec<nodecraft_engine::save_runner::SaveJob>>);
impl nodecraft_engine::save_runner::SaveRunner for Disk {
    fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
        self.0.lock().unwrap().push(job);
        Ok(())
    }
}

/// Results wait for a save that still writes. Its end, too, is seen without drawing.
#[test]
fn a_save_that_ends_out_of_sight_does_not_keep_the_runs_end_from_being_heard() {
    let (mut h, provider) = running();
    let disk = Arc::new(Disk::default());
    let session = &mut h.state_mut().session;
    session.attach_storage(Box::new(nodecraft_format::MemoryStorage::default())).unwrap();
    session.set_save_runner(disk.clone());
    assert_eq!(session.dispatch("file.save_as", &json!({"location": "/projects/away.ncraft", "background": true})).unwrap()["saving"], true);
    let mut away = Away::from(&h);
    let _clock = Later::by(LONG_MS);
    provider.go.store(true, Ordering::SeqCst);
    away.until(&mut h, |turns, _| turns == 10);
    assert!(h.state().session.file_status().saving);
    assert_eq!((away.asked.as_slice(), node(h.state()).history.len()), (&[][..], 0), "nothing is recorded while the save writes");

    std::mem::take(&mut *disk.0.lock().unwrap()).into_iter().for_each(nodecraft_engine::save_runner::SaveJob::run);
    away.until(&mut h, |_, app| idle(app));
    assert_eq!(node(h.state()).history.len(), 1, "recorded out of sight");
    assert_eq!(away.asked, [CALL]);
    assert_eq!(h.state_mut().session.poll_file().unwrap().unwrap()["saved"], true, "how the save went is still to be told");
}

#[test]
fn a_window_in_sight_calls_only_while_it_is_not_in_front() {
    for (front, expected) in [(false, &[CALL][..]), (true, &[])] {
        let (mut h, provider) = running();
        assert_eq!(drawn_until(&mut h, front, |_| true), []);
        let _clock = Later::by(LONG_MS);
        provider.go.store(true, Ordering::SeqCst);
        assert_eq!(drawn_until(&mut h, front, |app| idle(app) && !node(app).history.is_empty()), expected, "in front: {front}");
        // Nor is it made up for once the window is left.
        assert_eq!(drawn_until(&mut h, false, |_| true), []);
    }
}

#[test]
fn the_setting_turns_it_off_from_any_window() {
    // As kept when this window opened, as another window sets it after this one was left.
    for (mine, theirs, expected) in [(false, None, &[][..]), (true, Some(false), &[]), (false, Some(true), &[CALL])] {
        let dir = tempfile::tempdir().unwrap();
        let (mut h, provider) = running();
        h.state_mut().store = Some(store(dir.path(), mine));
        let mut away = Away::from(&h);
        away.until(&mut h, |turns, _| turns == 2);
        if let Some(theirs) = theirs {
            store(dir.path(), theirs);
        }
        let _clock = Later::by(LONG_MS);
        provider.go.store(true, Ordering::SeqCst);
        away.until(&mut h, |_, app| idle(app));
        assert_eq!(away.asked, expected, "{mine} {theirs:?}");
        assert_eq!(node(h.state()).history.len(), 1, "the run is the same either way");
    }
}

#[test]
fn a_failure_calls_at_once_and_a_run_that_was_stopped_does_not() {
    let mut refusing = MockModel::new(MockOutput::Image);
    refusing.fail = Some(MockFailure::Submit(nodecraft_providers::ErrorKind::UnsupportedInput));
    let mut h = scene(making(image(refusing)));
    press(&mut h, Role::Button, "Generate");
    frames_until(&mut h, |app| app.run_confirm.is_some());
    let label = h.get_by_label_contains("Generate for").accesskit_node().label().unwrap_or_default();
    crate::app::tests::pictures(&mut h);
    h.get_by_role_and_label(Role::Button, &label).click();
    h.step();
    let mut away = Away::from(&h);
    away.until(&mut h, |_, app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.failure(C, N).is_some()));
    assert_eq!(away.asked, [CALL]);

    let mut slow = MockModel::new(MockOutput::Image);
    slow.polls = u32::MAX;
    let mut h = scene(making(image(slow)));
    start(&mut h);
    let mut away = Away::from(&h);
    away.turn(&mut h);
    let _clock = Later::by(LONG_MS);
    h.state_mut().session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap();
    away.until(&mut h, |_, app| idle(app));
    assert_eq!(away.asked, []);
}

/// Its result is held and the card behind it can't run: a decision and an end, and one call.
#[test]
fn a_held_result_calls_once_with_the_end_of_its_run() {
    let short = MockModel { cut_short: Some("the mock stopped before the end"), polls: 1, ..MockModel::new(MockOutput::Image) };
    let provider = Stubborn { mock: image(short), ..stubborn() };
    let made = provider.clone();
    let mut h = chain_running(Box::new(move |_, _| Ok(Arc::new(made.clone()))));
    let mut away = Away::from(&h);
    away.turn(&mut h);
    provider.go.store(true, Ordering::SeqCst);
    away.until(&mut h, |_, app| idle(app) && app.runs.as_ref().is_some_and(|runs| runs.held().len() == 1));
    away.turn(&mut h);
    assert_eq!(away.asked, [CALL]);
}

#[test]
fn a_run_calls_once_however_much_there_is_to_say() {
    let mut h = plain();
    let end = |run| news(run, NewsKind::Ended, LONG_MS);
    let decision = |run| RunNews { run: Some(run), kind: NewsKind::Decision, took_ms: None };
    assert_eq!(left(&mut h, 0, &[end(1), end(2), news(3, NewsKind::Failed, 0)]), [CALL], "three at once");
    assert_eq!(left(&mut h, 0, &[decision(4)]), [CALL]);
    assert_eq!(frame(&mut h, false, &[decision(4)]), [], "a second one of the same run");
    assert_eq!(frame(&mut h, false, &[decision(5)]), [CALL], "another run");
    assert_eq!(frame(&mut h, false, &[end(4)]), [], "it was called for");
    assert_eq!(frame(&mut h, false, &[end(5)]), []);
    // The jobs followed after a restart keep one number for all of them, and are news again.
    assert_eq!(frame(&mut h, false, &[end(4)]), [CALL]);
    // Seen while the window was in front, it wasn't called for.
    assert_eq!(frame(&mut h, true, &[decision(6)]), [BACK]);
    frame(&mut h, false, &[]);
    assert_eq!(frame(&mut h, false, &[end(6)]), [CALL]);
}

#[test]
fn a_short_run_that_ends_just_after_the_window_was_left_is_no_news() {
    use crate::app::run_attention::SHORT_MS;
    let mut h = plain();
    for (away_ms, kind, took_ms, calls) in [
        (0, NewsKind::Ended, SHORT_MS - 1, false),
        (0, NewsKind::Ended, SHORT_MS, true),
        (SHORT_MS, NewsKind::Ended, 1, true),
        (0, NewsKind::Failed, 1, true),
        (0, NewsKind::Decision, 1, true),
        (LONG_MS, NewsKind::Stopped, LONG_MS, false),
    ] {
        let asked = left(&mut h, away_ms, &[news(1, kind, took_ms)]);
        assert_eq!(!asked.is_empty(), calls, "{kind:?} after {took_ms} ms, {away_ms} ms away");
        // The same run's end, so that the next round begins afresh.
        frame(&mut h, true, &[news(1, NewsKind::Stopped, 0)]);
    }
    // One that couldn't start has no number and is over.
    let refused = RunNews { run: None, kind: NewsKind::Failed, took_ms: None };
    assert_eq!(left(&mut h, 0, &[refused]), [CALL]);
    assert_eq!(frame(&mut h, false, &[refused]), [CALL]);
}

/// The price is ready only once the provider is set up, by when the person may have gone elsewhere.
#[test]
fn a_price_that_waits_for_an_answer_calls() {
    for leaves_first in [true, false] {
        let (open, gate) = std::sync::mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let inner = making(image(MockModel::new(MockOutput::Image)));
        let mut h = scene(Box::new(move |adapter, settings| {
            let _ = gate.lock().unwrap().recv();
            inner(adapter, settings)
        }));
        press(&mut h, Role::Button, "Generate");
        if !leaves_first {
            open.send(()).unwrap();
            frames_until(&mut h, |app| app.run_confirm.is_some());
        }
        let mut away = Away::from(&h);
        away.turn(&mut h);
        assert_eq!(away.asked, []);
        if leaves_first {
            open.send(()).unwrap();
            away.until(&mut h, |_, app| app.run_confirm.is_some());
        }
        for _ in 0..3 {
            away.turn(&mut h);
        }
        assert_eq!(away.asked.len(), usize::from(leaves_first), "a price that was seen is no news");
    }
}

/// The canvas needs a second provider by the time the first is ready: the run waits on, which is
/// nothing to look at. That the second can't be set up ends it, which is.
#[test]
fn a_run_that_waits_for_another_provider_calls_only_when_it_cannot_start() {
    let (first, mock) = std::sync::mpsc::channel::<()>();
    let (second, other) = std::sync::mpsc::channel::<()>();
    let (mock, other) = (Mutex::new(mock), Mutex::new(other));
    let inner = making(image(MockModel::new(MockOutput::Image)));
    let mut h = scene(Box::new(move |adapter, settings| {
        let _ = if adapter == "mock" { &mock } else { &other }.lock().unwrap().recv();
        inner(adapter, settings)
    }));
    h.state_mut().request_whole(crate::app::generate::RunKind::Workflow).unwrap();
    let mut away = Away::from(&h);
    away.turn(&mut h);
    let writer = NodeId::from_bytes([97; 16]);
    let session = &mut h.state_mut().session;
    let card = json!({"canvas": C, "id": writer, "kind": nodecraft_nodes::generation::TEXT_KIND, "pos": {"x": 0.0, "y": 0.0}});
    session.dispatch("node.create", &card).unwrap();
    let preview = session.dispatch("node.model_preview", &json!({"canvas": C, "nodes": [writer], "model": "other-writer"})).unwrap();
    let revision = session.revision();
    let set = json!({"canvas": C, "nodes": [writer], "model": "other-writer", "expected_revision": revision, "preview_binding": preview["binding"]});
    session.dispatch("node.set_model", &set).unwrap();
    let waits_for = |app: &NodeCraftApp, adapter: &str| app.runs.as_ref().is_some_and(|runs| runs.waits_for(adapter));
    assert!(waits_for(h.state(), "mock"));
    first.send(()).unwrap();
    away.until(&mut h, |_, app| waits_for(app, "other"));
    assert!(!waits_for(h.state(), "mock"));
    away.turn(&mut h);
    assert_eq!(away.asked, [], "it still waits");
    second.send(()).unwrap();
    away.until(&mut h, |_, app| app.runs.as_ref().is_some_and(|runs| !runs.is_waiting()));
    away.turn(&mut h);
    assert!(h.state().run_confirm.is_none());
    assert_eq!(away.asked, [CALL], "notice: {:?}", h.state().notice);
}

#[test]
fn a_run_the_agent_asks_for_calls_until_it_is_answered() {
    let mut h = plain();
    frame(&mut h, false, &[]);
    h.state_mut().set_agent_run_waits(true);
    assert_eq!(frame(&mut h, false, &[]), [CALL]);
    assert_eq!(frame(&mut h, false, &[]), []);
    h.state_mut().set_agent_run_waits(false);
    assert_eq!(frame(&mut h, false, &[]), []);
    h.state_mut().set_agent_run_waits(true);
    assert_eq!(frame(&mut h, false, &[]), [CALL], "another one");
}

#[test]
fn a_window_that_is_closing_calls_nobody() {
    let mut h = plain();
    frame(&mut h, false, &[]);
    let mut input = egui::RawInput { focused: false, ..Default::default() };
    input.viewports.entry(ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    let ctx = h.ctx.clone();
    let end = [news(1, NewsKind::Failed, LONG_MS)];
    let output = ctx.run_logic(&input, |ctx| h.state_mut().attention_frame(ctx, &end, false));
    assert_eq!(output.viewport_commands.values().flat_map(asked).collect::<Vec<_>>(), []);
}

fn replace(h: &mut Harness<'static, NodeCraftApp>) {
    let next = NodeCraftApp::headless().unwrap();
    let session = Session::new(next.session.document().clone()).unwrap();
    h.state_mut().replace_session(session, next.canvas).unwrap();
}

/// Another document in the same window: what was asked for is still taken back, and its runs, which
/// count from one again, aren't taken for the last ones.
#[test]
fn another_session_takes_the_call_back_and_has_its_own_runs() {
    let mut h = plain();
    let decision = [RunNews { run: Some(1), kind: NewsKind::Decision, took_ms: None }];
    assert_eq!(left(&mut h, 0, &decision), [CALL]);
    replace(&mut h);
    assert_eq!(frame(&mut h, false, &decision), [CALL]);
    replace(&mut h);
    assert_eq!(frame(&mut h, true, &[]), [BACK]);
}
