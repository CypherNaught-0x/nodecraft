//! The log's files: `logs/` in NodeCraft's settings folder.
//!
//! Each run of the app is a session with files of its own, since several windows may run at once
//! and none may write into another's. A session's name says when it started (UTC) and its process
//! id: `nodecraft-2026-12-22T14-03-11Z-4242.log`, then `….2.log`, `….3.log` as the files fill up.
//! The first file (how the session started) and the last two are kept, so a session takes at
//! most three times [`FILE_BYTES`].
//!
//! Starting a session removes older ones beyond the newest [`KEEP`]. Only files whose name this
//! module could have written are touched, never through a link, and never those of a session that
//! still runs: it holds a lock on its `.lock` file until it ends. The lock is a file of its own
//! because Windows lets nobody read a locked one.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The folder's name inside the settings folder.
pub const FOLDER: &str = "logs";
/// The most one file holds.
pub(super) const FILE_BYTES: u64 = 512 * 1024;
/// How many sessions are kept, the running one included.
pub(super) const KEEP: usize = 10;
/// The most entries of the folder looked at.
const MAX_ENTRIES: usize = 10_000;
/// The most read back of an earlier session's last file.
const TAIL_BYTES: u64 = 64 * 1024;
/// Where files can't be locked, a session unchanged for this long is taken to have ended.
const ABANDONED: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const PREFIX: &str = "nodecraft-";

/// The files of the running session.
#[derive(Debug)]
pub(super) struct LogFiles {
    dir: PathBuf,
    session: String,
    file: File,
    /// Which file of the session is written: 1 for `….log`, then 2 for `….2.log`.
    part: u32,
    written: u64,
    /// The last write failed and may have left half a line.
    torn: bool,
    /// Held locked until the session ends.
    lock: File,
}

impl LogFiles {
    /// Starts a session in `settings/logs`, first removing old ones. Also returns the end of the
    /// session before this one, if there is one that has ended.
    pub fn start(settings: &Path, now: u64, pid: u32) -> io::Result<(Self, Option<String>)> {
        let dir = settings.join(FOLDER);
        make_folder(&dir)?;
        let mut attempt = 0u64;
        let (session, lock) = loop {
            let session = format!("{PREFIX}{}-{pid}", super::stamp(now.saturating_add(attempt)).replace(':', "-"));
            match create(&dir.join(format!("{session}.lock"))) {
                Ok(lock) => break (session, lock),
                // An earlier process with this id started in the same second.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 10 => attempt = attempt.saturating_add(1),
                Err(e) => return Err(e),
            }
        };
        // Where files can't be locked, no other session can lock this one either; `ABANDONED`
        // keeps it then.
        let _ = lock.try_lock();
        let earlier = sessions(&dir).into_iter().filter(|name| *name != session).collect::<Vec<_>>();
        let tail = earlier.iter().rev().find(|name| ended(&dir, name)).and_then(|name| tail(&dir, name));
        let old = earlier.len().saturating_add(1).saturating_sub(KEEP);
        for name in earlier.iter().take(old).filter(|name| ended(&dir, name)) {
            remove(&dir, name);
        }
        let file = create(&dir.join(file_name(&session, 1)))?;
        Ok((Self { dir, session, file, part: 1, written: 0, torn: false, lock }, tail))
    }

    /// Adds `line` (one line, without its end), in a new file once this one is full.
    pub fn append(&mut self, line: &str) -> io::Result<()> {
        let bytes = u64::try_from(line.len()).unwrap_or(u64::MAX).saturating_add(1);
        if self.written > 0 && self.written.saturating_add(bytes) > FILE_BYTES {
            self.next_file()?;
        }
        let text = if self.torn { format!("\n{line}\n") } else { format!("{line}\n") };
        let result = self.file.write_all(text.as_bytes());
        self.torn = result.is_err();
        self.written = self.written.saturating_add(bytes);
        result
    }

    fn next_file(&mut self) -> io::Result<()> {
        make_folder(&self.dir)?;
        let part = self.part.saturating_add(1);
        self.file = create(&self.dir.join(file_name(&self.session, part)))?;
        self.part = part;
        self.written = 0;
        self.torn = false;
        // The first file stays: it says how the session started.
        if let Some(old) = part.checked_sub(2).filter(|old| *old > 1) {
            let _ = std::fs::remove_file(self.dir.join(file_name(&self.session, old)));
        }
        Ok(())
    }

    /// Asks the system to put what was written on the disk: the process may be about to end.
    pub fn sync(&self) {
        let _ = self.file.sync_data();
    }

    /// The file being written.
    pub fn path(&self) -> PathBuf {
        self.dir.join(file_name(&self.session, self.part))
    }
}

impl Drop for LogFiles {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
        let _ = std::fs::remove_file(self.dir.join(format!("{}.lock", self.session)));
    }
}

fn file_name(session: &str, part: u32) -> String {
    if part <= 1 { format!("{session}.log") } else { format!("{session}.{part}.log") }
}

/// Makes the log folder, private to the person. A link in its place is refused: the clean-up must
/// not reach files elsewhere.
fn make_folder(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    if std::fs::symlink_metadata(dir)?.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::NotADirectory, "the log folder is a link"));
    }
    Ok(())
}

/// A new file only its owner can read; never one that is already there, or a link.
fn create(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// What a file of the log is: its session, and which file of it (`None` for the lock).
fn parse(name: &str) -> Option<(&str, Option<u32>)> {
    let (stem, part) = if let Some(session) = name.strip_suffix(".lock") {
        (session, None)
    } else {
        let stem = name.strip_suffix(".log")?;
        match stem.rsplit_once('.') {
            Some((session, part)) if part.len() < 10 && !part.starts_with('0') && part.bytes().all(|b| b.is_ascii_digit()) => {
                (session, Some(part.parse().ok().filter(|part| *part > 1)?))
            }
            Some(_) => return None,
            None => (stem, Some(1)),
        }
    };
    let (time, pid) = stem.strip_prefix(PREFIX)?.rsplit_once('-')?;
    let shape = "0000-00-00T00-00-00Z";
    let timed = time.len() == shape.len() && time.bytes().zip(shape.bytes()).all(|(b, want)| if want == b'0' { b.is_ascii_digit() } else { b == want });
    let numbered = (1..=10).contains(&pid.len()) && pid.bytes().all(|b| b.is_ascii_digit());
    (timed && numbered).then_some((stem, part))
}

/// The log's own files in `dir`: names this module writes, and nothing but plain files.
fn files(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .take(MAX_ENTRIES)
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| parse(name).is_some())
        .collect()
}

/// The sessions with files in `dir`, oldest first: their names start with their time.
fn sessions(dir: &Path) -> Vec<String> {
    let names: std::collections::BTreeSet<String> = files(dir).iter().filter_map(|name| parse(name)).map(|(session, _)| session.to_owned()).collect();
    names.into_iter().collect()
}

/// Whether `session` runs no more: its lock file is gone, or nobody holds it. The app's own log
/// lives as long as the process, so its lock file stays behind until the session is removed.
fn ended(dir: &Path, session: &str) -> bool {
    let path = dir.join(format!("{session}.lock"));
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return true,
        Ok(meta) if meta.is_file() => {}
        _ => return false,
    }
    let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else { return false };
    match file.try_lock() {
        Ok(()) => true,
        Err(std::fs::TryLockError::WouldBlock) => false,
        Err(std::fs::TryLockError::Error(_)) => {
            let newest = files(dir)
                .iter()
                .filter(|name| parse(name).is_some_and(|(of, _)| of == session))
                .filter_map(|name| std::fs::symlink_metadata(dir.join(name)).and_then(|meta| meta.modified()).ok())
                .max();
            newest.and_then(|at| at.elapsed().ok()).is_some_and(|age| age > ABANDONED)
        }
    }
}

fn remove(dir: &Path, session: &str) {
    for name in files(dir).iter().filter(|name| parse(name).is_some_and(|(of, _)| of == session)) {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

/// The end of `session`'s last file.
fn tail(dir: &Path, session: &str) -> Option<String> {
    let last = files(dir).iter().filter_map(|name| parse(name)).filter(|(of, _)| *of == session).filter_map(|(_, part)| part).max()?;
    let mut file = File::open(dir.join(file_name(session, last))).ok()?;
    let length = file.metadata().ok()?.len();
    let start = length.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    // The first line may have lost its start, and with it what marks it as safe to show.
    Some(if start > 0 { text.split_once('\n').map_or_else(String::new, |(_, rest)| rest.to_owned()) } else { text })
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
