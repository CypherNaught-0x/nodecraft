//! What a video action says while it renders: how far it is, roughly how long is left, and what
//! the video tool said when it failed.
use nodecraft_exec::run::{Report, Watch};
use std::time::{Duration, Instant};

/// How often a render's progress is looked at: often enough to feel live.
const EVERY: Duration = Duration::from_millis(250);

/// Follows one render and tells the person watching what changed.
pub(in crate::action_exec) struct Meter<'a> {
    watch: Watch<'a>,
    /// When the encoder began, which is after any wait for other video work.
    started: Option<Instant>,
    looked: Option<Instant>,
    said: Option<String>,
}

impl<'a> Meter<'a> {
    pub fn new(watch: Watch<'a>) -> Self {
        Self { watch, started: None, looked: None, said: None }
    }

    pub fn watch(&self) -> Watch<'a> {
        self.watch
    }

    pub fn cancelled(&self) -> bool {
        (self.watch.cancelled)()
    }

    /// Another render has the one render slot.
    pub fn queued(&mut self) {
        self.wait("Waiting for another video to finish rendering");
    }

    /// `progress` is the job's: `None` while it waits for a worker.
    pub fn tick(&mut self, progress: Option<f32>) {
        let now = Instant::now();
        if self.looked.is_some_and(|at| now.saturating_duration_since(at) < EVERY) {
            return;
        }
        self.looked = Some(now);
        let Some(done) = progress else {
            self.wait("Waiting for other video work to finish");
            return;
        };
        let started = *self.started.get_or_insert(now);
        let message = words(done, now.saturating_duration_since(started));
        self.say(&message, |message| Report::Progress { fraction: Some(done), message });
    }

    fn wait(&mut self, what_for: &str) {
        self.say(what_for, Report::Waiting);
    }

    /// Reports `message` unless it is what was said last.
    fn say(&mut self, message: &str, report: impl FnOnce(String) -> Report) {
        if self.said.as_deref() != Some(message) {
            self.said = Some(message.to_owned());
            (self.watch.report)(report(message.to_owned()));
        }
    }
}

/// "Rendering 40%, about 2 min left": without a time until there is something to go by.
fn words(done: f32, elapsed: Duration) -> String {
    let done = if done.is_finite() { f64::from(done).clamp(0.0, 1.0) } else { 0.0 };
    if done >= 1.0 {
        return "Finishing the video".into();
    }
    // Rounded down, so it never says 100% while there is more to do.
    let percent = ((done * 10_000.0).round() / 100.0).floor().min(99.0) as u32;
    if percent < 2 || elapsed < Duration::from_secs(3) {
        return format!("Rendering {percent}%");
    }
    format!("Rendering {percent}%, {} left", rough(elapsed.as_secs_f64() * (1.0 - done) / done))
}

/// A stretch of seconds as a person would say it.
fn rough(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round().clamp(0.0, 100_000.0) as u32;
    match minutes {
        0 => "less than a minute".into(),
        1..60 => format!("about {minutes} min"),
        _ => format!("about {} h {} min", minutes / 60, minutes % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn a_render_says_how_far_it_is_and_roughly_how_long_is_left() {
        let s = Duration::from_secs;
        assert_eq!(words(0.0, s(60)), "Rendering 0%");
        assert_eq!(words(0.4, s(1)), "Rendering 40%", "too early to say how long");
        assert_eq!(words(0.4, s(80)), "Rendering 40%, about 2 min left");
        assert_eq!(words(0.9, s(90)), "Rendering 90%, less than a minute left");
        assert_eq!(words(0.02, s(150)), "Rendering 2%, about 2 h 3 min left");
        assert_eq!(words(0.999, s(90)), "Rendering 99%, less than a minute left");
        assert_eq!(words(0.999_999, s(90)), "Rendering 99%, less than a minute left");
        assert_eq!(words(1.0, s(90)), "Finishing the video");
        // Nothing odd comes of odd numbers.
        assert_eq!(words(f32::NAN, s(90)), "Rendering 0%");
        assert_eq!(words(0.02, Duration::MAX), "Rendering 2%, about 1666 h 40 min left");
    }

    #[test]
    fn a_meter_says_each_thing_once() {
        let heard = RefCell::new(Vec::new());
        let report = |r| heard.borrow_mut().push(r);
        let mut meter = Meter::new(Watch { cancelled: &|| false, report: &report });
        meter.queued();
        meter.queued();
        meter.tick(None);
        meter.looked = None;
        meter.tick(Some(0.25));
        meter.tick(Some(0.5));
        meter.looked = None;
        meter.tick(Some(0.25));
        assert_eq!(
            heard.into_inner(),
            vec![
                Report::Waiting("Waiting for another video to finish rendering".into()),
                Report::Waiting("Waiting for other video work to finish".into()),
                Report::Progress { fraction: Some(0.25), message: "Rendering 25%".into() },
            ]
        );
    }
}
