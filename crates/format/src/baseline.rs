//! What a project's file held when this window last read or wrote it, so a save can tell that
//! something else has changed the file since.
use nodecraft_types::{Blake3, Error, ErrorKind};
use serde::{Deserialize, Serialize};

const CHANGED_ON_DISK: &str = "something else changed this project's file since it was opened or last saved, so nothing was written; keep both with file.save_as to a new file, reopen the file with file.open, or replace it with overwrite: true";

/// Whether `error` is a save's refusal to replace a project file that something else changed.
/// No other failure has this meaning: they share [`ErrorKind::Conflict`], not the reason.
pub fn is_changed_on_disk(error: &Error) -> bool {
    error.kind == ErrorKind::Conflict && error.message == CHANGED_ON_DISK
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn changed_on_disk() -> Error {
    Error::new(ErrorKind::Conflict, CHANGED_ON_DISK)
}

/// Cheap evidence that a file is untouched. A difference proves nothing (a sync client may only
/// have moved its times), so the content decides then.
///
/// Equal stamps leave one gap: a write of just as many bytes in the same tick of the system's clock
/// (up to some 16 ms) as the one recorded. Reading the file each time would close it, but a save
/// would then read a whole project between its last look and the replacement, and leave far more
/// time for another program to write unseen.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    bytes: u64,
    /// Since the Unix epoch.
    modified: Option<(u64, u32)>,
    /// Device, inode and status-change time, where the platform has them.
    #[serde(default)]
    inode: Option<(u64, u64, i64, i64)>,
}

/// The state of a project file this window's document descends from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileBaseline {
    stamp: Stamp,
    /// The whole file's hash; unknown when only its metadata was ever seen.
    digest: Option<Blake3>,
}

/// How a file compares with a [`FileBaseline`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileChange {
    /// No file is there, so writing one replaces nothing.
    Missing,
    Unchanged,
    Changed,
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::asset_source::TransferCancel;
    use std::{
        fs::{File, Metadata},
        io::{ErrorKind as IoKind, Read},
        path::Path,
        time::UNIX_EPOCH,
    };

    const CHUNK: usize = 1024 * 1024;

    impl Stamp {
        fn of(metadata: &Metadata) -> Self {
            let modified = metadata.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map(|at| (at.as_secs(), at.subsec_nanos()));
            #[cfg(unix)]
            let inode = {
                use std::os::unix::fs::MetadataExt;
                Some((metadata.dev(), metadata.ino(), metadata.ctime(), metadata.ctime_nsec()))
            };
            #[cfg(not(unix))]
            let inode = None;
            Self { bytes: metadata.len(), modified, inode }
        }
        /// Whether a file with this stamp needn't be read again. A file whose modification time is
        /// unknown (or before 1970) always is: [`FileBaseline::still`] then serves only to tell
        /// that it didn't change while it was read.
        fn proves(&self, now: &Self) -> bool {
            self.modified.is_some() && self == now
        }
    }

    impl FileBaseline {
        /// `metadata` must have been taken from the same handle as the hashed bytes, before they
        /// were read: a write during the read then shows as a difference.
        pub(crate) fn new(metadata: &Metadata, digest: Blake3) -> Self {
            Self { stamp: Stamp::of(metadata), digest: Some(digest) }
        }
        /// The file now at `path` judged by its metadata alone, or a baseline no file matches
        /// when there is none.
        pub fn of_metadata(path: &Path) -> Self {
            std::fs::metadata(path).map_or_else(|_| Self::default(), |metadata| Self { stamp: Stamp::of(&metadata), digest: None })
        }
        /// Compares the file at `path`, reading it only when its metadata differs and its size
        /// doesn't already settle it. A file that is there but can't be read counts as changed.
        pub fn check(&self, path: &Path, cancel: &TransferCancel) -> Result<FileChange, Error> {
            cancel.check()?;
            if self.check_metadata(path) == FileChange::Unchanged { Ok(FileChange::Unchanged) } else { self.check_content(path, cancel) }
        }
        /// As [`Self::check`], but always reading the file: for one that isn't the file this was
        /// taken from, whose equal size and time say nothing about its content.
        pub(crate) fn check_content(&self, path: &Path, cancel: &TransferCancel) -> Result<FileChange, Error> {
            cancel.check()?;
            let metadata = match std::fs::metadata(path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == IoKind::NotFound => return Ok(FileChange::Missing),
                Err(_) => return Ok(FileChange::Changed),
            };
            let Some(digest) = self.digest else { return Ok(FileChange::Changed) };
            if !metadata.is_file() || metadata.len() != self.stamp.bytes {
                return Ok(FileChange::Changed);
            }
            let Ok(mut file) = File::open(path) else { return Ok(FileChange::Changed) };
            let mut hash = blake3::Hasher::new();
            let mut buffer = vec![0u8; CHUNK];
            let mut left = self.stamp.bytes;
            loop {
                cancel.check()?;
                let read = match file.read(&mut buffer) {
                    Ok(read) => read,
                    Err(error) if error.kind() == IoKind::Interrupted => continue,
                    Err(_) => return Ok(FileChange::Changed),
                };
                if read == 0 {
                    break;
                }
                // A file that grows while it is read isn't the one recorded.
                let Some(rest) = left.checked_sub(read as u64) else { return Ok(FileChange::Changed) };
                left = rest;
                hash.update(buffer.get(..read).unwrap_or_default());
            }
            let same = left == 0 && *hash.finalize().as_bytes() == *digest.as_bytes();
            Ok(if same { FileChange::Unchanged } else { FileChange::Changed })
        }
        /// As [`Self::check`], from metadata alone: any difference counts as a change. For the UI
        /// thread, which must not read a large file.
        pub fn check_metadata(&self, path: &Path) -> FileChange {
            match std::fs::metadata(path) {
                Ok(metadata) if self.stamp.proves(&Stamp::of(&metadata)) => FileChange::Unchanged,
                Err(error) if error.kind() == IoKind::NotFound => FileChange::Missing,
                _ => FileChange::Changed,
            }
        }
        /// The same metadata, whatever either says of the content.
        pub(crate) fn same_stamp(&self, other: &Self) -> bool {
            self.stamp == other.stamp
        }
        /// Whether the metadata differs from `before` in nothing but the time of the last change to
        /// the metadata itself, as after the file got another name: writing to it moves its
        /// modification time too.
        pub(crate) fn only_renamed_since(&self, before: &Self) -> bool {
            let of = |stamp: &Stamp| (stamp.bytes, stamp.modified, stamp.inode.map(|(device, inode, _, _)| (device, inode)));
            before.stamp.modified.is_some() && of(&self.stamp) == of(&before.stamp)
        }
        /// Whether the file at `path` has exactly the metadata recorded here (or still isn't there),
        /// an unknown modification time included. Tells whether a file just compared by content has
        /// moved since; on its own it doesn't prove one unchanged, as [`Self::check`] does.
        pub fn still(&self, path: &Path) -> bool {
            Self::of_metadata(path).stamp == self.stamp
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::Duration;

        fn baseline(path: &Path) -> FileBaseline {
            FileBaseline::new(&std::fs::metadata(path).unwrap(), crate::hash(&std::fs::read(path).unwrap()))
        }

        #[test]
        fn only_different_content_counts_as_changed() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("a.ncraft");
            let cancel = TransferCancel::default();
            std::fs::write(&path, b"one").unwrap();
            let seen = baseline(&path);
            assert_eq!(seen.check(&path, &cancel).unwrap(), FileChange::Unchanged);
            // A sync client that rewrites the same bytes, or moves the times.
            std::fs::remove_file(&path).unwrap();
            assert_eq!(seen.check(&path, &cancel).unwrap(), FileChange::Missing);
            assert_eq!(seen.check_metadata(&path), FileChange::Missing);
            std::fs::write(&path, b"one").unwrap();
            File::options().write(true).open(&path).unwrap().set_modified(UNIX_EPOCH).unwrap();
            assert_eq!(seen.check_metadata(&path), FileChange::Changed, "metadata alone can't tell");
            assert_eq!(seen.check(&path, &cancel).unwrap(), FileChange::Unchanged);
            for other in [&b"two"[..], b"longer", b""] {
                std::fs::write(&path, other).unwrap();
                // This test is quicker than some clocks: Windows may give both writes one time.
                File::options().write(true).open(&path).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(1)).unwrap();
                assert_eq!(seen.check(&path, &cancel).unwrap(), FileChange::Changed);
            }
        }

        #[test]
        fn a_cancelled_check_says_so_and_unknown_states_never_match() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("a.ncraft");
            assert_eq!(FileBaseline::of_metadata(&path).check(&path, &TransferCancel::default()).unwrap(), FileChange::Missing);
            let absent = FileBaseline::of_metadata(&path);
            std::fs::write(&path, b"one").unwrap();
            assert_eq!(absent.check(&path, &TransferCancel::default()).unwrap(), FileChange::Changed, "a file that appeared isn't this window's");
            let seen = FileBaseline::of_metadata(&path);
            assert_eq!(seen.check(&path, &TransferCancel::default()).unwrap(), FileChange::Unchanged);
            let cancel = TransferCancel::default();
            cancel.cancel();
            assert!(TransferCancel::is_cancellation(&seen.check(&path, &cancel).unwrap_err()));
        }

        /// Another file of the same size and time, where no inode tells them apart (Windows).
        #[test]
        fn equal_metadata_of_another_file_is_no_proof_of_its_content() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("a.ncraft");
            let cancel = TransferCancel::default();
            std::fs::write(&path, b"two").unwrap();
            let seen = FileBaseline::new(&std::fs::metadata(&path).unwrap(), crate::hash(b"one"));
            assert_eq!(seen.check(&path, &cancel).unwrap(), FileChange::Unchanged, "taken for the same file");
            assert_eq!(seen.check_content(&path, &cancel).unwrap(), FileChange::Changed);
            assert_eq!(baseline(&path).check_content(&path, &cancel).unwrap(), FileChange::Unchanged);
            std::fs::remove_file(&path).unwrap();
            assert_eq!(seen.check_content(&path, &cancel).unwrap(), FileChange::Missing);
        }

        #[test]
        fn a_file_from_before_1970_is_read_and_compared() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("a.ncraft");
            let cancel = TransferCancel::default();
            std::fs::write(&path, b"one").unwrap();
            File::options().write(true).open(&path).unwrap().set_modified(UNIX_EPOCH - Duration::from_secs(86_400)).unwrap();
            let seen = baseline(&path);
            assert_eq!(seen.stamp.modified, None, "the fixture has no usable time");
            assert_eq!(seen.check_metadata(&path), FileChange::Changed, "metadata alone can't tell");
            assert_eq!(seen.check(&path, &cancel).unwrap(), FileChange::Unchanged);
            assert!(seen.still(&path));
            std::fs::write(&path, b"two").unwrap();
            assert!(!seen.still(&path));
        }

        #[test]
        fn a_baseline_survives_its_sidecar() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("a.ncraft");
            std::fs::write(&path, b"one").unwrap();
            let seen = baseline(&path);
            let read: FileBaseline = serde_json::from_slice(&serde_json::to_vec(&seen).unwrap()).unwrap();
            assert_eq!(read, seen);
        }
    }
}
