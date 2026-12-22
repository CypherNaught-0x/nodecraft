//! The desktop app's log, and what a bug report needs to know (rec-6).
//!
//! The app keeps a log on the person's own computer: warnings and errors (and what NodeCraft says
//! about starting, saving and recovering), and where it panicked. [`Diagnostics`] holds the
//! latest warnings in memory and, once [`Diagnostics::keep_files`] gave it NodeCraft's settings
//! folder, writes every line to files there ([`files`]: a few, of a bounded size). `app.diagnostics`
//! ([`crate::diagnostics_cmds`]) reports them with the version, the system, the graphics card and
//! whether FFmpeg was found. Nothing here is ever sent anywhere.
//!
//! Every line passes [`redact::Redactor`] before it is kept, whoever wrote it. [`install`] makes
//! one `Diagnostics` the process's logger and records panics in it.
use nodecraft_types::{Error, ErrorKind};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(not(target_arch = "wasm32"))]
pub mod files;
#[cfg(not(target_arch = "wasm32"))]
mod logger;
pub mod redact;

#[cfg(not(target_arch = "wasm32"))]
pub use logger::install;
use redact::{Redacted, Redactor};

/// The most warnings and errors kept in memory for a report.
const MAX_RECENT: usize = 100;
/// The most of them a report lists.
const MAX_LISTED: usize = 40;
/// The most lines a report quotes of the session before.
const MAX_EARLIER: usize = 10;
/// The most lines kept in [`WINDOW_SECONDS`]; a flood says nothing new and pushes out what does.
const MAX_IN_WINDOW: u32 = 200;
const WINDOW_SECONDS: u64 = 10;
/// The line a session ends with when the app closes normally.
const CLOSED: &str = "NodeCraft closed";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    fn name(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// One line of the log.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    /// Seconds since 1970, in UTC.
    at: u64,
    severity: Severity,
    /// The part of the program that wrote it.
    source: String,
    message: Redacted,
    /// How often it came in a row.
    times: u32,
}

impl Entry {
    /// Whether `next` says the same, at whatever time.
    fn repeats(&self, next: &Self) -> bool {
        self.severity == next.severity && self.source == next.source && self.message == next.message
    }

    fn line(&self) -> String {
        format!("{} {} {}: {}", stamp(self.at), self.severity.name(), self.source, self.message)
    }
}

/// What the report says about the session before this one.
#[derive(Clone, Debug, Default)]
struct Earlier {
    /// It wrote its closing line. Otherwise it crashed, or the computer stopped it.
    closed: bool,
    /// The time on its last line, which tells which session this was when there were several.
    last_line: Option<String>,
    lines: Vec<Redacted>,
}

#[derive(Default)]
struct State {
    redactor: Redactor,
    recent: VecDeque<Entry>,
    /// The line written last, for counting it when it comes again.
    last: Option<Entry>,
    /// When the current window started, and how many lines came in it.
    window: (u64, u32),
    system: Option<Redacted>,
    ffmpeg: Option<&'static str>,
    earlier: Option<Earlier>,
    /// Why no file is written, when there is a reason to tell.
    problem: Option<String>,
    /// Someone passes what goes wrong on to this log. Without that, an empty list says nothing.
    collecting: bool,
    #[cfg(not(target_arch = "wasm32"))]
    files: Option<files::LogFiles>,
}

/// The app's log and the facts for a bug report. Clones share one.
#[derive(Clone, Default)]
pub struct Diagnostics(Arc<Mutex<State>>);

impl std::fmt::Debug for Diagnostics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Diagnostics")
    }
}

impl Diagnostics {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes the log to files in `settings`, NodeCraft's settings folder. Without one (settings
    /// kept in memory) only the latest warnings are kept, in memory too. A folder that can't be
    /// written is no reason not to start: the report says so.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn keep_files(&self, settings: Option<&std::path::Path>) {
        self.keep_files_at(settings, Redactor::for_this_computer(settings), now(), std::process::id());
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn keep_files_at(&self, settings: Option<&std::path::Path>, redactor: Redactor, now: u64, pid: u32) {
        let mut state = self.state();
        state.redactor = redactor;
        state.problem = None;
        state.collecting = true;
        // An earlier session of this process ends first.
        state.files = None;
        let Some(settings) = settings else { return };
        match files::LogFiles::start(settings, now, pid) {
            Ok((files, tail)) => {
                state.files = Some(files);
                state.earlier = tail.map(|tail| earlier(&state.redactor, &tail));
                let started =
                    format!("NodeCraft {} started. Times are UTC. Keys, links, file paths and quoted text are left out", crate::build_info::long_version());
                // The build's own version: nothing of the person's.
                state.write(Entry { at: now, severity: Severity::Info, source: SOURCE.into(), message: Redacted::own(started), times: 1 });
            }
            Err(e) => state.problem = Some(trouble(&e)),
        }
    }

    /// Notes that nothing reaches this log after all: the process has another logger.
    #[cfg(not(target_arch = "wasm32"))]
    fn set_unused(&self) {
        self.state().collecting = false;
    }

    /// Notes where this computer's FFmpeg is; `None` when it wasn't found.
    pub fn set_ffmpeg(&self, tools: Option<&std::path::Path>) {
        let known = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"];
        self.state().ffmpeg = Some(match tools.and_then(std::path::Path::parent) {
            None => "not found",
            // Only a folder every computer may have is named.
            Some(folder) => known.into_iter().find(|known| folder == std::path::Path::new(known)).map_or("found", |known| match known {
                "/opt/homebrew/bin" => "found in /opt/homebrew/bin",
                "/usr/local/bin" => "found in /usr/local/bin",
                _ => "found in /usr/bin",
            }),
        });
    }

    /// Notes the system's name and version.
    #[cfg(not(target_arch = "wasm32"))]
    fn set_system(&self, name: &str) {
        self.state().system = Redacted::system_name(name);
    }

    /// Adds a line about `message`, which may hold anything: only what [`Redactor`] leaves of it
    /// is kept.
    pub fn record(&self, severity: Severity, source: &str, message: &str) {
        self.record_at(now(), severity, source, message);
    }

    fn record_at(&self, at: u64, severity: Severity, source: &str, message: &str) {
        self.state().record(at, severity, source, message);
    }

    /// Notes a panic at `location`, before it unwinds. It may have happened anywhere, in this
    /// module too, so it never waits for the log.
    #[cfg(not(target_arch = "wasm32"))]
    fn record_panic(&self, at: u64, message: &str, location: Option<(&str, u32)>, thread: Option<&str>) {
        let mut state = None;
        for _ in 0..20 {
            match self.0.try_lock() {
                Ok(guard) => state = Some(guard),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => state = Some(poisoned.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                }
            }
            break;
        }
        let Some(mut state) = state else { return };
        let message = state.redactor.redact(message);
        let thread = state.redactor.redact(thread.unwrap_or("unnamed"));
        let place = location.map_or_else(|| "an unknown place".to_owned(), |(file, line)| format!("{}:{line}", source_file(file)));
        // The place is the build's own.
        let message = Redacted::own(format!("panicked at {place} (thread {thread}): {message}"));
        // Past the limit on floods: a panic is never left out.
        state.write_panic(Entry { at, severity: Severity::Error, source: SOURCE.into(), message, times: 1 });
        if let Some(files) = &state.files {
            files.sync();
        }
    }

    /// Ends the log: the app is closing as it should. The next session's report says so when this
    /// line is missing.
    pub fn close(&self) {
        let mut state = self.state();
        if state.last.as_ref().is_none_or(|last| last.message.as_str() != CLOSED) {
            state.write(Entry { at: now(), severity: Severity::Info, source: SOURCE.into(), message: Redacted::fixed(CLOSED), times: 1 });
        }
    }

    /// The log file being written, to show in its folder; an error says why there is none.
    pub fn log_file(&self) -> Result<std::path::PathBuf, Error> {
        let state = self.state();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(files) = &state.files {
            return Ok(files.path());
        }
        Err(Error::new(ErrorKind::Unsupported, format!("there is no log folder: {}", state.problem.as_deref().unwrap_or(NO_FOLDER))))
    }

    /// What `app.diagnostics` returns; `graphics` is what draws the window. `text` in it is what
    /// a person reads and copies.
    pub fn report(&self, graphics: Option<&str>) -> Value {
        let state = self.state();
        let graphics = graphics.map(|name| Redacted::system_name(name).unwrap_or_else(|| state.redactor.redact(name)));
        let version = crate::build_info::long_version();
        let system = format!("{}, {}", state.system.as_ref().map_or_else(system_kind, |name| name.as_str().to_owned()), std::env::consts::ARCH);
        let ffmpeg = state.ffmpeg.unwrap_or("not checked");
        #[cfg(not(target_arch = "wasm32"))]
        let kept = state.files.is_some();
        #[cfg(target_arch = "wasm32")]
        let kept = false;
        // A warning on the list came from somewhere, whoever passed it on.
        let collected = state.collecting || !state.recent.is_empty();
        let log = match (&state.problem, kept) {
            _ if !state.collecting && !kept => "only the desktop app keeps one".to_owned(),
            (Some(problem), true) => format!("may miss lines: {problem}"),
            (Some(problem), false) => format!("not written: {problem}"),
            (None, true) => "written to the logs folder in NodeCraft's settings folder".to_owned(),
            (None, false) => format!("not written: {NO_FOLDER}"),
        };
        let skipped = state.recent.len().saturating_sub(MAX_LISTED);
        let warnings: Vec<&Entry> = state.recent.iter().skip(skipped).collect();
        let mut text = format!(
            "NodeCraft {version}\nSystem: {system}\nGraphics: {}\nFFmpeg: {ffmpeg}\nLog: {log}\n",
            graphics.as_ref().map_or("not known", Redacted::as_str)
        );
        if !collected {
            text.push_str(NOT_COLLECTED);
        } else if warnings.is_empty() {
            text.push_str("\nNo warnings since NodeCraft started.\n");
        } else {
            text.push_str("\nWarnings since NodeCraft started (times are UTC):\n");
            for entry in &warnings {
                text.push_str(&entry.line());
                if entry.times > 1 {
                    text.push_str(&format!(" ({} times)", entry.times));
                }
                text.push('\n');
            }
        }
        if let Some(earlier) = &state.earlier {
            text.push_str("\nThe session before");
            if let Some(time) = &earlier.last_line {
                text.push_str(&format!(" (last line {time})"));
            }
            text.push_str(if earlier.closed { " closed normally" } else { " didn't close normally" });
            text.push_str(if earlier.lines.is_empty() { ", without warnings at its end.\n" } else { ". Its last warnings:\n" });
            for line in &earlier.lines {
                text.push_str(line.as_str());
                text.push('\n');
            }
        }
        json!({
            "text": text,
            "version": version,
            "system": system,
            "graphics": graphics.as_ref().map(Redacted::as_str),
            "ffmpeg": ffmpeg,
            "log": {"written": kept, "problem": state.problem},
            "warnings": collected.then(|| warnings.iter().map(|entry| json!({
                "time": stamp(entry.at), "severity": entry.severity.name(), "source": entry.source, "message": entry.message.as_str(), "times": entry.times,
            })).collect::<Vec<_>>()),
            "earlier": state.earlier.as_ref().map(|earlier| json!({
                "closed_normally": earlier.closed, "last_line": earlier.last_line, "warnings": earlier.lines.iter().map(Redacted::as_str).collect::<Vec<_>>(),
            })),
        })
    }
}

/// Where the log's own lines come from.
const SOURCE: &str = "nodecraft";
const NO_FOLDER: &str = "NodeCraft has no settings folder here";
/// What a report says in place of warnings where nothing passes them on.
#[cfg(not(target_arch = "wasm32"))]
const NOT_COLLECTED: &str = "\nWarnings aren't collected here.\n";
#[cfg(target_arch = "wasm32")]
const NOT_COLLECTED: &str = "\nWarnings aren't collected in the browser. Its developer console may show them.\n";

impl State {
    fn record(&mut self, at: u64, severity: Severity, source: &str, message: &str) {
        let (start, count) = self.window;
        if at.abs_diff(start) >= WINDOW_SECONDS {
            self.window = (at, 1);
            if let Some(left_out) = count.checked_sub(MAX_IN_WINDOW).filter(|n| *n > 0) {
                let message = Redacted::own(format!("{left_out} more lines came too fast and were left out"));
                self.write(Entry { at, severity: Severity::Warning, source: SOURCE.into(), message, times: 1 });
            }
        } else {
            self.window.1 = count.saturating_add(1);
            if count >= MAX_IN_WINDOW {
                return;
            }
        }
        let message = self.redactor.redact(message);
        // A module's path, from the build; cut in case a crate passes something else.
        let source = source.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '-' | '.')).take(120).collect();
        self.write(Entry { at, severity, source, message, times: 1 });
    }

    /// Keeps `entry`, a panic. One that repeats the last goes to the file again, since the
    /// process may end with it; at most once a second, as a panic may come with every frame.
    #[cfg(not(target_arch = "wasm32"))]
    fn write_panic(&mut self, entry: Entry) {
        let Some(last) = self.last.as_mut().filter(|last| last.repeats(&entry)) else { return self.write(entry) };
        let written = std::mem::replace(&mut last.at, entry.at);
        if let Some(kept) = self.recent.back_mut() {
            kept.times = kept.times.saturating_add(1);
            kept.at = entry.at;
        }
        if written != entry.at {
            self.append(&entry.line());
        }
    }

    /// Keeps `entry`. One that repeats the last is only counted, and the count written once
    /// another line comes.
    fn write(&mut self, entry: Entry) {
        if let Some(last) = self.last.as_mut().filter(|last| last.repeats(&entry)) {
            last.times = last.times.saturating_add(1);
            if entry.severity != Severity::Info
                && let Some(kept) = self.recent.back_mut()
            {
                kept.times = last.times;
                kept.at = entry.at;
            }
            return;
        }
        let repeated = self.last.as_ref().filter(|last| last.times > 1).map(|last| {
            let message = Redacted::own(format!("the line above came {} times", last.times));
            Entry { at: entry.at, severity: last.severity, source: SOURCE.into(), message, times: 1 }.line()
        });
        if let Some(repeated) = repeated {
            self.append(&repeated);
        }
        self.append(&entry.line());
        if entry.severity != Severity::Info {
            if self.recent.len() >= MAX_RECENT {
                self.recent.pop_front();
            }
            self.recent.push_back(entry.clone());
        }
        self.last = Some(entry);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn append(&mut self, line: &str) {
        if let Some(files) = &mut self.files {
            // Tried again with the next line: a full disk may have room by then.
            self.problem = files.append(line).err().map(|e| trouble(&e));
        }
    }
    #[cfg(target_arch = "wasm32")]
    fn append(&mut self, _: &str) {}
}

/// Why the log can't be written. The error's own words could name the folder.
#[cfg(not(target_arch = "wasm32"))]
fn trouble(error: &std::io::Error) -> String {
    use std::io::ErrorKind as Io;
    match error.kind() {
        Io::PermissionDenied | Io::ReadOnlyFilesystem => "the logs folder can't be written".into(),
        Io::StorageFull | Io::QuotaExceeded => "the disk is full".into(),
        Io::NotADirectory | Io::AlreadyExists => "something else is where the logs folder belongs".into(),
        kind => format!("the log file can't be written ({kind})"),
    }
}

/// What the end of an earlier session's log says. The file may have been changed since, so its
/// lines are checked like any other text.
#[cfg(not(target_arch = "wasm32"))]
fn earlier(redactor: &Redactor, text: &str) -> Earlier {
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    let last_line = lines.iter().rev().filter_map(|line| line.split(' ').next()).find(|time| is_stamp(time)).map(str::to_owned);
    let warned = |line: &&&str| line.split(' ').nth(1).is_some_and(|severity| severity == "warning" || severity == "error");
    let warnings: Vec<&&str> = lines.iter().filter(warned).collect();
    let skipped = warnings.len().saturating_sub(MAX_EARLIER);
    let lines = warnings
        .into_iter()
        .skip(skipped)
        .map(|line| {
            // The log's own time stamp has the shape of an id.
            let (time, rest) = line.split_once(' ').unwrap_or(("", line));
            let time = if is_stamp(time) { time } else { "" };
            Redacted::own(format!("{time} {}", redactor.redact(rest)).trim().to_owned())
        })
        .collect();
    Earlier { closed: closed_normally(text), last_line, lines }
}

/// Whether a session whose log ends with `text` closed as it should.
#[cfg(not(target_arch = "wasm32"))]
fn closed_normally(text: &str) -> bool {
    // Anywhere in the tail: a line about restarting after an update may follow it.
    let end = format!("{SOURCE}: {CLOSED}");
    text.lines().any(|line| line.ends_with(&end))
}

/// The source file of a panic without the folders of the computer that built the program:
/// `crates/engine/src/session.rs`, `wgpu-29.0.1/src/lib.rs`, `library/core/src/str/mod.rs`.
#[cfg(not(target_arch = "wasm32"))]
fn source_file(file: &str) -> String {
    let file = file.replace('\\', "/");
    for (mark, skip) in [("/registry/src/", 1), ("/git/checkouts/", 2), ("/rustc/", 1)] {
        if let Some((_, rest)) = file.split_once(mark) {
            return rest.splitn(skip + 1, '/').nth(skip).unwrap_or(rest).to_owned();
        }
    }
    if !file.starts_with('/') && !file.contains(":/") {
        return file;
    }
    // A build from another folder than the workspace's names its files from the top.
    let inside = ["/crates/", "/apps/"].into_iter().find_map(|mark| file.rsplit_once(mark).map(|(_, rest)| format!("{}{rest}", mark.trim_start_matches('/'))));
    inside.unwrap_or_else(|| file.rsplit('/').next().unwrap_or_default().to_owned())
}

/// The kind of system, when its version isn't known.
fn system_kind() -> String {
    if cfg!(target_arch = "wasm32") { "a web browser".into() } else { std::env::consts::OS.into() }
}

/// Seconds since 1970. Browsers have no such clock in `std`; nothing is recorded there.
fn now() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
    }
    #[cfg(target_arch = "wasm32")]
    0
}

/// `seconds` since 1970 as `2026-12-22T14:03:11Z`.
fn stamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Years are counted from March, so that the leap day is a year's last: 1970-01-01 is day
    // 719,468 from 0000-03-01, and 400 years have 146,097 days.
    let days = days.min(2_932_896).saturating_add(719_468);
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3_600, rest / 60 % 60, rest % 60)
}

/// Whether `text` is what [`stamp`] writes.
#[cfg(not(target_arch = "wasm32"))]
fn is_stamp(text: &str) -> bool {
    let shape = "0000-00-00T00:00:00Z";
    text.len() == shape.len() && text.bytes().zip(shape.bytes()).all(|(b, want)| if want == b'0' { b.is_ascii_digit() } else { b == want })
}

#[cfg(test)]
mod tests;
