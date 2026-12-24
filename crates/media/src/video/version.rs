//! Which version an installed tool says it is, for a person who chose it.
use super::{Result, VideoError, process};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

/// The programs video and sound need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Ffmpeg,
    Ffprobe,
}

/// Asking for a version takes a moment, or the program hangs.
const PATIENCE: Duration = Duration::from_secs(10);
/// The most of its answer that is read.
const ANSWER: usize = 64 * 1024;
/// The longest version shown.
const LONGEST: usize = 40;

/// Runs the program at `path` with `-version` and returns the version it gives, such as `7.1`. Fails
/// for a program that isn't `tool`, doesn't answer in time or can't run. It blocks: call it off the
/// interface's thread, and only with a path a person or this computer's setup named.
pub fn tool_version(tool: Tool, path: &Path) -> Result<String> {
    if !path.is_absolute() {
        return Err(VideoError::Invalid);
    }
    let deadline = Instant::now().checked_add(PATIENCE).ok_or(VideoError::Timeout)?;
    let (cancel, closed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let watch = process::Watchdog { cancel: &cancel, closed: &closed, deadline, counters: None, status: &Arc::default(), progress: None, sink: None };
    let reply = process::run(path, &process::args(&["-version"]), &std::env::temp_dir(), None, ANSWER, watch, &mut || {})?;
    parse(tool, &reply.bytes).ok_or(VideoError::Unsupported)
}

/// The version in the first line, `ffmpeg version 7.1 Copyright (c) ...`.
fn parse(tool: Tool, answer: &[u8]) -> Option<String> {
    let name = match tool {
        Tool::Ffmpeg => "ffmpeg",
        Tool::Ffprobe => "ffprobe",
    };
    let answer = String::from_utf8_lossy(answer);
    let version = answer.lines().next()?.strip_prefix(name)?.strip_prefix(" version ")?.split_whitespace().next()?;
    let version: String = version.chars().filter(|c| c.is_ascii_graphic()).take(LONGEST).collect();
    (!version.is_empty()).then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tools_own_first_line_is_a_version() {
        let read = |tool, text: &str| parse(tool, text.as_bytes());
        assert_eq!(read(Tool::Ffmpeg, "ffmpeg version 7.1 Copyright (c) 2000-2024\nbuilt with"), Some("7.1".into()));
        assert_eq!(read(Tool::Ffprobe, "ffprobe version N-1234-gabcdef Copyright"), Some("N-1234-gabcdef".into()));
        assert_eq!(read(Tool::Ffmpeg, "ffmpeg version 6.0-static\r\n"), Some("6.0-static".into()));
        for other in ["", "\n", "ffmpeg", "ffmpeg version ", "ffmpeg version \u{7}", "ffprobe version 7.1", "curl 8.1", "x\nffmpeg version 7.1"] {
            assert_eq!(read(Tool::Ffmpeg, other), None, "{other:?}");
        }
        assert_eq!(parse(Tool::Ffmpeg, &[0xff; 200]), None);
        assert_eq!(read(Tool::Ffmpeg, &format!("ffmpeg version {}", "9".repeat(500))).unwrap().len(), LONGEST);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_is_asked_and_one_that_is_no_tool_fails() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nodecraft-tool-version-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = |name: &str, script: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let good = program("good", "[ \"$1\" = -version ] && echo 'ffmpeg version 7.1 Copyright'");
        assert_eq!(tool_version(Tool::Ffmpeg, &good), Ok("7.1".into()));
        assert!(tool_version(Tool::Ffprobe, &good).is_err(), "it is the other one");
        for bad in [program("fails", "echo 'ffmpeg version 7.1'; exit 3"), program("other", "echo hello"), dir.join("missing"), dir.clone()] {
            assert!(tool_version(Tool::Ffmpeg, &bad).is_err(), "{bad:?}");
        }
        assert_eq!(tool_version(Tool::Ffmpeg, Path::new("ffmpeg")), Err(VideoError::Invalid), "never looked up");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
