//! Copies of recovery journals kept beside the live one, `<journal>.unrecovered-<n>`: the unsaved
//! work of sessions that ended uncleanly, until the person saves or deletes it. The host makes the
//! copies; here are their names, what one holds at a glance, and their removal.
use crate::asset_source::{StreamMetrics, TransferCancel};
use crate::journal::{MAX_CHANGES_BYTES, MAX_JOURNAL_BYTES, Record, RecoveryDamage, RecoveryDamageReason};
use crate::storage::KeptCopy;
use crate::{NativeAssetWorkspace, invalid};
use nodecraft_graph::{Project, Replay};
use nodecraft_types::{Blake3, Error, ErrorKind};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// How many copies one journal can have.
pub const MAX_KEPT: u32 = 99;

/// What may stand beside a copy and goes with it: the records of the project file its work belongs
/// to, that it can't be read, and the lock taken while it was.
const RECORDS: [&str; 4] = [".location", ".origin", ".unreadable", ".lock"];

fn beside(path: &Path, extension: &str) -> PathBuf {
    let mut name = path.file_name().map(|name| name.to_os_string()).unwrap_or_default();
    name.push(extension);
    path.with_file_name(name)
}

/// The copies of the journal at `recovery`, by slot number, which says nothing about their age. A
/// name that can't be looked at counts as one: it is neither free nor to be deleted unseen.
pub fn paths(recovery: &Path) -> Vec<PathBuf> {
    if recovery.file_name().and_then(|name| name.to_str()).is_none() {
        return Vec::new();
    }
    (1..=MAX_KEPT)
        .map(|n| beside(recovery, &format!(".unrecovered-{n}")))
        .filter(|path| !matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound))
        .collect()
}

/// The copy at `path`; none for anything but a regular file.
pub fn describe(path: &Path) -> Option<KeptCopy> {
    let metadata = std::fs::symlink_metadata(path).ok().filter(std::fs::Metadata::is_file)?;
    let name = path.file_name()?.to_str()?.to_owned();
    let (_, slot) = name.rsplit_once(".unrecovered-")?;
    let since = metadata.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let changed_ms = since.and_then(|since| u64::try_from(since.as_millis()).ok());
    // Copies never change once made, so a slot used again has another id.
    let id = format!("{slot}-{}-{}", metadata.len(), since.map_or(0, |since| since.as_nanos()));
    Some(KeptCopy { id, name, bytes: metadata.len(), changed_ms })
}

/// The copies of the journal at `recovery`, the one changed last first.
pub fn list(recovery: &Path) -> Vec<KeptCopy> {
    let mut copies: Vec<KeptCopy> = paths(recovery).iter().filter_map(|path| describe(path)).collect();
    copies.sort_by_key(|copy| std::cmp::Reverse(copy.changed_ms));
    copies
}

/// Where the copy `id` of the journal at `recovery` is, while it is still that copy.
pub fn find(recovery: &Path, id: &str) -> Result<PathBuf, Error> {
    paths(recovery)
        .into_iter()
        .find(|path| describe(path).is_some_and(|copy| copy.id == id))
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "that recovery copy is not there any more"))
}

/// Deletes a copy and what was recorded beside it. One that is gone already is no error.
pub fn remove(kept: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(kept) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    // Left behind, they name a copy that isn't there, and the next one in its place replaces them.
    for record in RECORDS {
        let _ = std::fs::remove_file(beside(kept, record));
    }
    Ok(())
}

/// What a journal holds, read without its media.
pub struct Glance {
    pub project: Project,
    /// As [`crate::journal::Recovered::checkpoint`].
    pub checkpoint: Blake3,
    /// The unsaved changes it holds.
    pub changes: u64,
    /// Where reading stopped before the end, if it did.
    pub damage: Option<RecoveryDamage>,
}

/// Reads the project in the journal at `path` as its last readable change left it. Media is neither
/// read nor checked, which only [`crate::NativeStorage::recover_with`] does, so what is said here is
/// for showing, never for adopting. Nothing is written.
pub fn glance(path: &Path, cancel: &TransferCancel) -> Result<Glance, Error> {
    cancel.check()?;
    let mut file = File::open(path).map_err(|_| unread())?;
    let length = file.metadata().map_err(|_| unread())?.len();
    let mut header = [0; 80];
    let mut magic = [0; 8];
    if length < 16 || !fill(&mut file, &mut magic)? {
        return Err(invalid("truncated recovery checkpoint"));
    }
    if matches!(&magic, b"NCRJ0001" | b"NCRJ0002" | b"NCRJ0003") {
        return classic(&mut file, length);
    }
    if &magic != b"NCRJ0004" {
        return Err(Error::new(ErrorKind::Unsupported, "unsupported recovery checkpoint version; use a compatible NodeCraft build"));
    }
    file.seek(SeekFrom::Start(0)).map_err(|_| unread())?;
    if !fill(&mut file, &mut header)? {
        return Err(invalid("truncated recovery checkpoint header"));
    }
    let (archive_bytes, _, checkpoint) = crate::checkpoint_plan::read_header(&header)?;
    let mut offset = archive_bytes.checked_add(80).filter(|end| *end <= length).ok_or_else(|| invalid("truncated recovery checkpoint archive"))?;
    // The range has the file's cursor while the index is read; afterwards every read seeks first.
    let input = NativeAssetWorkspace::input_range(file.try_clone().map_err(|_| unread())?, length)?;
    let index = crate::zip_index::ArchiveIndex::read(&input.slice(80, archive_bytes)?, cancel, &StreamMetrics::default())?;
    let mut replay = Replay::new(crate::archive::decode_indexed_graph(&index)?);
    let (mut sequence, mut changes, mut damage) = (0u64, 0u64, None);
    while offset < length {
        cancel.check()?;
        sequence = sequence.checked_add(1).ok_or_else(|| invalid("recovery sequence overflow"))?;
        match frame(&mut file, offset, length, checkpoint, sequence, &mut replay)? {
            Ok((end, holds)) => (offset, changes) = (end, changes.saturating_add(holds)),
            Err(reason) => {
                damage = Some(RecoveryDamage { offset, reason });
                break;
            }
        }
    }
    Ok(Glance { project: replay.into_document(), checkpoint, changes, damage })
}

/// The classic envelopes are small and hold their media in memory anyway.
fn classic(file: &mut File, length: u64) -> Result<Glance, Error> {
    let size = usize::try_from(length).ok().filter(|size| *size <= MAX_JOURNAL_BYTES).ok_or_else(|| invalid("legacy recovery exceeds size limit"))?;
    file.seek(SeekFrom::Start(0)).map_err(|_| unread())?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| unread())?;
    file.take(length).read_to_end(&mut bytes).map_err(|_| unread())?;
    let recovered = crate::journal::recover(&bytes)?;
    Ok(Glance { project: recovered.snapshot.project, checkpoint: recovered.checkpoint, changes: recovered.changes, damage: recovered.damage })
}

type Frame = Result<(u64, u64), RecoveryDamageReason>;

/// Applies the change in the frame at `offset`: where the frame ends and how many changes it stands
/// for, or why reading stops here.
fn frame(file: &mut File, offset: u64, length: u64, checkpoint: Blake3, sequence: u64, replay: &mut Replay) -> Result<Frame, Error> {
    let mut outer = [0; 48];
    file.seek(SeekFrom::Start(offset)).map_err(|_| unread())?;
    if length.saturating_sub(offset) < 48 || !fill(file, &mut outer)? {
        return Ok(Err(RecoveryDamageReason::IncompleteHeader));
    }
    if outer.iter().all(|byte| *byte == 0) {
        return Ok(Err(RecoveryDamageReason::ZeroFilledHeader));
    }
    let number = |at: usize| {
        let bytes = outer.get(at..at.saturating_add(8)).and_then(|bytes| <[u8; 8]>::try_from(bytes).ok());
        bytes.map(u64::from_le_bytes).ok_or_else(|| invalid("invalid frame header"))
    };
    let (payload, json) = (number(0)?, number(40)?);
    if !(16..=crate::frame_plan::MAX_STREAM_FRAME_BYTES - 40).contains(&payload) {
        return Ok(Err(RecoveryDamageReason::InvalidFrameLength));
    }
    let Some(end) = offset.checked_add(40).and_then(|start| start.checked_add(payload)).filter(|end| *end <= length) else {
        return Ok(Err(RecoveryDamageReason::IncompletePayload));
    };
    let Some(size) = usize::try_from(json).ok().filter(|size| *size <= MAX_CHANGES_BYTES && json <= payload - 16) else {
        return Ok(Err(RecoveryDamageReason::UnreadableChange));
    };
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| unread())?;
    bytes.resize(size, 0);
    if !fill(file, &mut bytes)? {
        return Ok(Err(RecoveryDamageReason::IncompletePayload));
    }
    let record = serde_json::from_slice::<Record>(&bytes).ok().filter(|record| record.checkpoint == checkpoint && record.sequence == sequence);
    let Some(Record { changes, holds, .. }) = record else {
        return Ok(Err(RecoveryDamageReason::UnreadableChange));
    };
    Ok(replay.apply(changes, size).map(|()| (end, holds)).map_err(|_| RecoveryDamageReason::UnreadableChange))
}

/// Fills `bytes`, or says that the file ended first.
fn fill(file: &mut File, bytes: &mut [u8]) -> Result<bool, Error> {
    match file.read_exact(bytes) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(_) => Err(unread()),
    }
}
fn unread() -> Error {
    Error::new(ErrorKind::Conflict, "the recovery copy can't be read now")
}
