//! Direct-child supervisor. Pipe workers never own cancellation or child wait.
use super::{JobStatus, Result, VideoError};
use std::{
    ffi::OsString,
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
type Writer = Box<dyn FnOnce(&mut dyn Write) -> Result<()> + Send>;
/// Takes what the tool writes as it writes it.
pub(super) type Sink = Box<dyn FnOnce(&mut dyn Read) -> Result<()> + Send>;
pub(super) struct Input {
    pub write: Writer,
    pub stop: Arc<AtomicBool>,
}
#[derive(Default)]
pub(super) struct Counters {
    pub spawned: std::sync::atomic::AtomicUsize,
    pub captured: std::sync::atomic::AtomicUsize,
}
fn increment(value: &std::sync::atomic::AtomicUsize, n: usize) {
    let mut old = value.load(Ordering::Relaxed);
    loop {
        match value.compare_exchange_weak(old, old.saturating_add(n), Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(now) => old = now,
        }
    }
}
pub(super) struct Reply {
    pub bytes: Vec<u8>,
}
fn drain(mut read: impl Read, cap: usize, refusal: Option<Arc<AtomicBool>>, counters: Option<Arc<Counters>>) -> Result<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    out.try_reserve_exact(cap).map_err(|_| VideoError::Limit)?;
    if out.capacity() != cap {
        return Err(VideoError::Limit);
    }
    if let Some(c) = counters {
        increment(&c.captured, out.capacity());
    }
    let mut buf = [0u8; 16384];
    let mut overflow = false;
    loop {
        let n = read.read(&mut buf).map_err(|_| VideoError::Io)?;
        if n == 0 {
            break;
        }
        let left = cap.saturating_sub(out.len());
        let keep = n.min(left);
        out.extend_from_slice(buf.get(..keep).ok_or(VideoError::Io)?);
        overflow |= keep < n;
        if overflow && let Some(flag) = &refusal {
            flag.store(true, Ordering::Release);
        }
    }
    Ok((out, overflow))
}
/// The most of a tool's messages kept: their end, where it says why it stopped.
const MESSAGES: usize = 16384;
/// Reads everything, keeping the last `cap` bytes.
fn drain_end(mut read: impl Read, cap: usize) -> Result<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = read.read(&mut buf).map_err(|_| VideoError::Io)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(buf.get(..n).ok_or(VideoError::Io)?);
        if out.len() > cap.saturating_mul(2) {
            out.drain(..out.len().saturating_sub(cap));
        }
    }
    out.drain(..out.len().saturating_sub(cap));
    Ok((out, false))
}
/// Which line of FFmpeg's `-progress` report says how far it is.
#[derive(Clone, Copy)]
pub(super) enum Unit {
    Frames,
    Micros,
}
/// Follows the `-progress pipe:1` report instead of keeping the tool's output.
#[derive(Clone, Copy)]
pub(super) struct Progress {
    pub unit: Unit,
    pub total: u64,
    /// How long the tool may get nowhere before it is stopped.
    pub stall: Duration,
}
/// Notes every step forward in a `-progress` report; keeps nothing.
fn follow(mut read: impl Read, progress: Progress, status: &JobStatus) -> Result<(Vec<u8>, bool)> {
    const LONGEST_LINE: usize = 256;
    let key: &[u8] = match progress.unit {
        Unit::Frames => b"frame=",
        Unit::Micros => b"out_time_us=",
    };
    let mut buf = [0u8; 4096];
    let mut line = Vec::new();
    let mut reached = 0u64;
    loop {
        let n = read.read(&mut buf).map_err(|_| VideoError::Io)?;
        if n == 0 {
            return Ok((Vec::new(), false));
        }
        for byte in buf.get(..n).ok_or(VideoError::Io)? {
            if *byte != b'\n' {
                if line.len() < LONGEST_LINE {
                    line.push(*byte);
                }
                continue;
            }
            let value = line.strip_prefix(key).and_then(|v| std::str::from_utf8(v).ok()).and_then(|v| v.trim().parse::<u64>().ok());
            if let Some(value) = value.filter(|v| *v > reached) {
                reached = value;
                status.advance(value, progress.total);
            }
            line.clear();
        }
    }
}
/// The last few things a tool said that explain a failure, for a person to read: no paths, memory
/// addresses or control characters, and none of FFmpeg's closing lines that only say it stopped.
pub(super) fn explain(messages: &[u8], cwd: &Path) -> Option<String> {
    const LINES: usize = 3;
    const LONGEST: usize = 200;
    const CLOSING: [&str; 6] = [
        "Error opening input",
        "Error opening output",
        "Error initializing complex filters",
        "Conversion failed",
        "Nothing was written into output",
        "Exiting",
    ];
    let text = String::from_utf8_lossy(messages);
    let text = match cwd.to_str() {
        Some(dir) if !dir.is_empty() => text.replace(dir, "…"),
        _ => text.into_owned(),
    };
    let mut lines: Vec<String> = Vec::new();
    let mut closing = None;
    for line in text.lines() {
        let words: Vec<String> = line.split_whitespace().map(readable).collect();
        let mut line = words.join(" ");
        while let Some((before, after)) = line.split_once(" @ 0x") {
            line = format!("{before}{}", after.trim_start_matches(|c: char| c.is_ascii_hexdigit()));
        }
        let line: String = line.chars().filter(|c| !c.is_control()).take(LONGEST).collect();
        if line.is_empty() {
            continue;
        }
        if CLOSING.iter().any(|c| line.split("] ").last().is_some_and(|said| said.starts_with(c))) {
            closing = Some(line);
        } else if !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines.drain(..lines.len().saturating_sub(LINES));
    if lines.is_empty() {
        return closing;
    }
    Some(lines.join("\n"))
}
/// A word as it was, unless it looks like part of a path.
fn readable(word: &str) -> String {
    // The step that failed, as FFmpeg names it: `[out#0/webm`, `[vost#0:0/libvpx-vp9`.
    let step = word.strip_prefix('[').is_some_and(|name| {
        let name = name.trim_end_matches(']');
        let word = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ','));
        name.split_once('#').is_some_and(|(kind, rest)| {
            let format = |(number, format): (&str, &str)| number.chars().all(|c| c.is_ascii_digit() || c == ':') && word(format);
            word(kind) && rest.split_once('/').is_some_and(format)
        })
    });
    // The commonest reason of all, for a disk that failed.
    if step || word.trim_end_matches(['.', ',', ':', ';', ')']) == "Input/output" {
        return word.to_owned();
    }
    let ratio = word.split('/').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ')' | '(')));
    if word.contains('\\') || (word.contains('/') && !ratio && !word.starts_with("N/A")) { "…".to_owned() } else { word.to_owned() }
}
pub(super) struct Watchdog<'a> {
    pub cancel: &'a Arc<AtomicBool>,
    pub closed: &'a Arc<AtomicBool>,
    pub deadline: Instant,
    pub counters: Option<Arc<Counters>>,
    /// Told how far the tool gets, and what it said if it fails.
    pub status: &'a Arc<JobStatus>,
    pub progress: Option<Progress>,
    /// Given the tool's output, which is then not kept. It has to end soon after a cancel, the
    /// service closing or the deadline, as the tool's end is waited for with it.
    pub sink: Option<Sink>,
}
pub(super) fn run(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    input: Option<Input>,
    cap: usize,
    watchdog: Watchdog<'_>,
    tick: &mut dyn FnMut(),
) -> Result<Reply> {
    let Watchdog { cancel, closed, deadline, counters, status: job, progress, sink } = watchdog;
    job.explain(None);
    if cancel.load(Ordering::Acquire) || closed.load(Ordering::Acquire) {
        return Err(VideoError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(VideoError::Timeout);
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .env("HOME", cwd)
        .env("TMPDIR", cwd)
        .env("TEMP", cwd)
        .env("TMP", cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    for name in ["SystemRoot", "WINDIR"] {
        if let Some(value) = std::env::var_os(name)
            && value.len() <= 4096
        {
            command.env(name, value);
        }
    }
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let refused = Arc::new(AtomicBool::new(false));
    let output_refused = Arc::clone(&refused);
    let writer_stop = input.as_ref().map(|i| Arc::clone(&i.stop));
    let mut child = command.spawn().map_err(|_| VideoError::Unavailable)?;
    if let Some(c) = &counters {
        increment(&c.spawned, 1);
    }
    let workers = (|| {
        let stdout = child.stdout.take().ok_or(VideoError::Process)?;
        let stderr = child.stderr.take().ok_or(VideoError::Process)?;
        let follower = Arc::clone(job);
        let out = thread::Builder::new()
            .name("video-output".into())
            .spawn(move || match (sink, progress) {
                (Some(sink), _) => {
                    let mut stdout = stdout;
                    sink(&mut stdout).map(|()| (Vec::new(), false))
                }
                (None, Some(progress)) => follow(stdout, progress, &follower),
                (None, None) => drain(stdout, cap, Some(output_refused), counters),
            })
            .map_err(|_| VideoError::Unavailable)?;
        let err = match thread::Builder::new().name("video-errors".into()).spawn(move || drain_end(stderr, MESSAGES)) {
            Ok(h) => h,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out.join();
                return Err(VideoError::Unavailable);
            }
        };
        let writer = if let Some(write) = input {
            let Some(mut stdin) = child.stdin.take() else {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out.join();
                let _ = err.join();
                return Err(VideoError::Process);
            };
            match thread::Builder::new().name("video-input".into()).spawn(move || (write.write)(&mut stdin)) {
                Ok(h) => Some(h),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out.join();
                    let _ = err.join();
                    return Err(VideoError::Unavailable);
                }
            }
        } else {
            None
        };
        Ok((out, err, writer))
    })();
    let (out, err, writer) = match workers {
        Ok(w) => w,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };
    let mut failure = None;
    // Time without a sign of life. Each look adds a second at most, so a computer that slept, or
    // was too busy to look, doesn't count as a tool that got stuck.
    let (mut beats, mut idle, mut looked) = (job.beats(), Duration::ZERO, Instant::now());
    let status = loop {
        tick();
        let now = Instant::now();
        let current = job.beats();
        if current == beats {
            idle = idle.saturating_add(now.saturating_duration_since(looked).min(Duration::from_secs(1)));
        } else {
            (beats, idle) = (current, Duration::ZERO);
        }
        looked = now;
        if cancel.load(Ordering::Acquire) || closed.load(Ordering::Acquire) {
            failure = Some(VideoError::Cancelled);
        } else if refused.load(Ordering::Acquire) {
            failure = Some(VideoError::Limit);
        } else if now >= deadline || progress.is_some_and(|p| idle >= p.stall) {
            failure = Some(VideoError::Timeout);
        }
        if failure.is_some() {
            let _ = child.kill();
        }
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {}
            Err(_) => {
                failure = Some(VideoError::Process);
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
        thread::sleep(Duration::from_millis(10));
    };
    if let Some(stop) = writer_stop {
        stop.store(true, Ordering::Release);
    }
    // Supported tools do not leave descendants holding these pipes. Reap precedes joining.
    let joined = join_workers(out, err, writer)?;
    if let Some(e) = failure {
        return Err(e);
    }
    if !status.is_some_and(|s| s.success()) {
        job.explain(explain(&joined.messages, cwd));
        return Err(VideoError::Process);
    }
    joined.written?;
    let (bytes, overflow) = joined.stdout?;
    if overflow {
        return Err(VideoError::Limit);
    }
    Ok(Reply { bytes })
}
type DrainResult = Result<(Vec<u8>, bool)>;
struct JoinedWorkers {
    stdout: DrainResult,
    /// The end of what the tool said on its error output.
    messages: Vec<u8>,
    written: Result<()>,
}
fn join_workers(
    out: thread::JoinHandle<DrainResult>,
    err: thread::JoinHandle<DrainResult>,
    writer: Option<thread::JoinHandle<Result<()>>>,
) -> Result<JoinedWorkers> {
    // Collect ALL acknowledgements before inspecting any error or panic.
    let stdout = out.join();
    let stderr = err.join();
    let written = writer.map(|handle| handle.join());
    let stdout = stdout.map_err(|_| VideoError::Process)?;
    let (messages, _) = stderr.map_err(|_| VideoError::Process)??;
    let written = written.transpose().map_err(|_| VideoError::Process)?.unwrap_or(Ok(()));
    Ok(JoinedWorkers { stdout, messages, written })
}
pub(super) fn args(parts: &[&str]) -> Vec<OsString> {
    parts.iter().map(OsString::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The file a fixture's working directory holds when a test launched it. `run` clears the
    /// environment, so this is how a fixture tells it was launched rather than picked up by
    /// `cargo test -- --ignored`, where it returns at once.
    const LAUNCHED: &str = "nodecraft-process-fixture";
    fn launched() -> bool {
        Path::new(LAUNCHED).is_file()
    }
    fn fixture(name: &str, input: Option<Input>, cap: usize, cancel: Arc<AtomicBool>) -> Result<Reply> {
        let exe = std::env::current_exe().unwrap();
        let dir = std::env::temp_dir().join(format!("{LAUNCHED}-{}-{}", std::process::id(), name.rsplit("::").next().unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(LAUNCHED), b"").unwrap();
        let reply = run(
            &exe,
            &args(&["--ignored", "--exact", name, "--nocapture"]),
            &dir,
            input,
            cap,
            Watchdog {
                cancel: &cancel,
                closed: &Arc::new(AtomicBool::new(false)),
                deadline: Instant::now() + Duration::from_millis(250),
                counters: None,
                status: &Arc::default(),
                progress: None,
                sink: None,
            },
            &mut || {},
        );
        let _ = std::fs::remove_dir_all(&dir);
        reply
    }
    #[test]
    #[ignore = "subprocess fixture, never run directly"]
    fn child_flood() {
        if !launched() {
            return;
        }
        let buf = [b'x'; 65536];
        let mut out = std::io::stdout().lock();
        while out.write_all(&buf).is_ok() {}
    }
    #[test]
    #[ignore = "subprocess fixture, never run directly"]
    fn child_wait() {
        if !launched() {
            return;
        }
        thread::sleep(Duration::from_secs(10));
    }
    #[test]
    fn overflow_kills_and_reaps_instead_of_retaining_or_waiting() {
        let start = Instant::now();
        assert!(matches!(fixture("video::process::tests::child_flood", None, 4096, Arc::new(AtomicBool::new(false))), Err(VideoError::Limit)));
        assert!(start.elapsed() < Duration::from_secs(3));
    }
    #[test]
    fn blocked_writer_and_full_pipe_are_cancelled_by_supervisor() {
        let stop = Arc::new(AtomicBool::new(false));
        let input = Input {
            stop,
            write: Box::new(|out| {
                let buf = [0; 65536];
                loop {
                    out.write_all(&buf).map_err(|_| VideoError::Io)?;
                }
            }),
        };
        let start = Instant::now();
        assert!(matches!(fixture("video::process::tests::child_wait", Some(input), 65536, Arc::new(AtomicBool::new(false))), Err(VideoError::Timeout)));
        assert!(start.elapsed() < Duration::from_secs(3));
    }
    fn followed(report: &[u8], unit: Unit, total: u64) -> (f32, u64) {
        let status = JobStatus::default();
        follow(report, Progress { unit, total, stall: Duration::ZERO }, &status).unwrap();
        (status.done.load(Ordering::Relaxed) as f32 / 1_000_000.0, status.beats())
    }
    #[test]
    fn a_progress_report_says_how_far_it_is_and_only_news_counts_as_alive() {
        let report = b"frame=0\nfps=0.00\nout_time_us=N/A\nprogress=continue\nframe=30\nout_time_us=1000000\nprogress=continue\nframe=30\nprogress=continue\nframe=45\nprogress=end\n";
        assert_eq!(followed(report, Unit::Frames, 60), (0.75, 2));
        assert_eq!(followed(report, Unit::Micros, 4_000_000), (0.25, 1));
        // Whatever it claims, it's never more than done.
        assert_eq!(followed(b"frame=99999999999\nframe=99999999999999999999999\nframe=-1\nframe=x\nframe=\n", Unit::Frames, 0), (1.0, 1));
        let long = [vec![b'x'; 100_000], b"\nframe=5\n".to_vec()].concat();
        assert_eq!(followed(&long, Unit::Frames, 10), (0.5, 1));
        assert_eq!(followed(b"frame=5", Unit::Frames, 10), (0.0, 0), "an unfinished line says nothing yet");
    }
    #[test]
    fn only_the_end_of_a_tools_messages_is_kept() {
        let text: Vec<u8> = (0..20_000u32).flat_map(|n| format!("{n}\n").into_bytes()).collect();
        let (kept, _) = drain_end(text.as_slice(), 100).unwrap();
        assert_eq!(kept.len(), 100);
        assert!(text.ends_with(&kept));
        assert_eq!(drain_end(&b"short"[..], 100).unwrap().0, b"short");
    }
    #[test]
    fn a_failure_is_explained_without_paths_or_noise() {
        let cwd = Path::new("/private/tmp/My Files/nodecraft-video-1");
        let said = |text: &str| explain(text.as_bytes(), cwd);
        assert_eq!(
            said("[mov,mp4,m4a @ 0x7c9500d380] moov atom not found\n[in#0 @ 0x12ab] Error opening input: Invalid data found when processing input\nError opening input file /private/tmp/My Files/nodecraft-video-1/asset-3.\nError opening input files: Invalid data found when processing input\n").as_deref(),
            Some("[mov,mp4,m4a] moov atom not found")
        );
        assert_eq!(
            said("[AVFilterGraph @ 0x1] No such filter: 'boguss'\nError opening output files: Filter not found\n").as_deref(),
            Some("[AVFilterGraph] No such filter: 'boguss'")
        );
        // Only what's there: a closing line is better than nothing.
        assert_eq!(said("Conversion failed!\n").as_deref(), Some("Conversion failed!"));
        assert_eq!(said("\n  \n"), None);
        // No path of any kind gets out; numbers with a slash do.
        let shown = said("cannot open /Users/someone/clip.mov or C:\\Users\\someone\\clip.mov: at 30000/1001 (1/2)\n/private/tmp/My Files/nodecraft-video-1/asset-1: no space\n").unwrap();
        assert_eq!(shown, "cannot open … or … at 30000/1001 (1/2)\n… no space");
        // The step that failed and an I/O error aren't paths, but what only looks like them is.
        assert_eq!(
            said("[out#0/webm @ 0x9fc] Error writing trailer: Input/output error\n[vost#0:0/libvpx-vp9 @ 0x1] Error submitting a packet\n").as_deref(),
            Some("[out#0/webm] Error writing trailer: Input/output error\n[vost#0:0/libvpx-vp9] Error submitting a packet")
        );
        assert_eq!(said("[out#0/home/me x\n[in#0/clip.mov] y\n[/Users#1/me] z Input/output/secret\n").as_deref(), Some("… x\n… y\n… z …"));
        // Repeats are said once, the last three things win, and hostile text stays short and plain.
        let flood = "same thing\n".repeat(1000) + "a\nb\nc\n";
        assert_eq!(said(&flood).as_deref(), Some("a\nb\nc"));
        let hostile = said(&format!("\u{1b}[31mred{}\u{0}", "x".repeat(9999))).unwrap();
        assert!(hostile.chars().count() <= 200 && !hostile.chars().any(char::is_control), "{hostile}");
    }
    #[test]
    fn a_tool_that_gets_nowhere_is_stopped_long_before_its_deadline() {
        let status = Arc::new(JobStatus::default());
        let start = Instant::now();
        let run = |input: Option<Input>| {
            let exe = std::env::current_exe().unwrap();
            let dir = std::env::temp_dir().join(format!("{LAUNCHED}-{}-stall-{}", std::process::id(), input.is_some()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(LAUNCHED), b"").unwrap();
            let never = Arc::new(AtomicBool::new(false));
            let result = run(
                &exe,
                &args(&["--ignored", "--exact", "video::process::tests::child_wait", "--nocapture"]),
                &dir,
                input,
                0,
                Watchdog {
                    cancel: &never,
                    closed: &never,
                    deadline: Instant::now() + Duration::from_secs(60),
                    counters: None,
                    status: &status,
                    progress: Some(Progress { unit: Unit::Frames, total: 10, stall: Duration::from_millis(300) }),
                    sink: None,
                },
                &mut || {},
            );
            let _ = std::fs::remove_dir_all(&dir);
            result.err()
        };
        assert_eq!(run(None), Some(VideoError::Timeout));
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        // One that shows it's alive for a while is left alone meanwhile.
        let start = Instant::now();
        let alive = Arc::clone(&status);
        let stop = Arc::new(AtomicBool::new(false));
        let write: Writer = Box::new(move |_| {
            for _ in 0..20 {
                alive.touch();
                thread::sleep(Duration::from_millis(50));
            }
            Ok(())
        });
        assert_eq!(run(Some(Input { write, stop })), Some(VideoError::Timeout));
        assert!(start.elapsed() > Duration::from_secs(1), "{:?}", start.elapsed());
    }
    #[test]
    fn already_cancelled_does_not_launch_even_missing_program() {
        let flag = Arc::new(AtomicBool::new(true));
        let result = run(
            Path::new("/not/a/tool"),
            &[],
            &std::env::temp_dir(),
            None,
            0,
            Watchdog { cancel: &flag, closed: &flag, deadline: Instant::now(), counters: None, status: &Arc::default(), progress: None, sink: None },
            &mut || {},
        );
        assert!(matches!(result, Err(VideoError::Cancelled)));
    }
}

#[cfg(test)]
mod join_tests {
    use super::*;
    #[test]
    fn reader_error_and_panic_acknowledge_all_other_workers_before_return() {
        for panic in [false, true] {
            let err_done = Arc::new(AtomicBool::new(false));
            let writer_done = Arc::new(AtomicBool::new(false));
            let err_flag = Arc::clone(&err_done);
            let writer_flag = Arc::clone(&writer_done);
            let out = thread::spawn(move || {
                if panic {
                    panic!("authored read worker panic");
                }
                Err(VideoError::Io)
            });
            let err = thread::spawn(move || {
                thread::sleep(Duration::from_millis(20));
                err_flag.store(true, Ordering::Release);
                Ok((Vec::new(), false))
            });
            let writer = thread::spawn(move || {
                thread::sleep(Duration::from_millis(30));
                writer_flag.store(true, Ordering::Release);
                Ok(())
            });
            let result = join_workers(out, err, Some(writer));
            assert!(err_done.load(Ordering::Acquire));
            assert!(writer_done.load(Ordering::Acquire));
            if panic {
                assert!(matches!(result, Err(VideoError::Process)));
            } else {
                assert!(matches!(result.unwrap().stdout, Err(VideoError::Io)));
            }
        }
    }
}
