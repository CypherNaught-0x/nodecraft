//! The one writer of ZIPs that hold a project's media: the timeline interchange archive (#166) and
//! the results a person saves as one file (#1224). Entries are stored, not compressed (media is
//! compressed already), in the order they are added and without a date, so the same contents always
//! make the same file. Names are safe relative paths with `/` between folders on every system, and
//! no two differ only in case. An entry of 4 GiB or more, and an archive larger than that, is ZIP64.
use crate::AssetStore;
use crate::asset_source::{StreamMetrics, TransferCancel};
use crate::asset_store::VerifiedAsset;
use nodecraft_types::{AssetRef, Error, ErrorKind};
use std::collections::BTreeSet;
use std::io::{Seek, SeekFrom, Write};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

/// Longest name of a file or folder in an entry's path, in bytes: what common file systems hold.
pub const MAX_ENTRY_NAME_BYTES: usize = 255;
/// Longest entry, its folders included, in bytes.
pub const MAX_ENTRY_PATH_BYTES: usize = 1024;

/// Content-free progress. Bytes count media only, after verification and while copying into
/// the staged ZIP; they never imply that a destination has already been published.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Progress {
    pub verifying: bool,
    pub completed_media: u64,
    pub total_media: u64,
    pub copied_bytes: u64,
    pub total_bytes: u64,
}

/// Whether `name` is a safe relative entry name: `/`-separated segments, none empty, `.` or
/// `..` or longer than [`MAX_ENTRY_NAME_BYTES`], no backslash, colon or control character, and in all
/// no longer than [`MAX_ENTRY_PATH_BYTES`].
pub fn safe_entry_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_ENTRY_PATH_BYTES
        && !name.chars().any(|c| c.is_control() || matches!(c, '\\' | ':'))
        && name.split('/').all(|segment| !segment.is_empty() && segment.len() <= MAX_ENTRY_NAME_BYTES && segment != "." && segment != "..")
}

fn failed() -> Error {
    Error::new(ErrorKind::Internal, "the archive couldn't be written")
}

/// A ZIP being written to `out`. Once a write failed, an entry failed or this was dropped
/// unfinished, nothing more is written.
pub struct MediaZip<W: Write + Seek> {
    // Before `zip`: fields are dropped in this order.
    over: Over,
    zip: ZipWriter<Guarded<W>>,
    names: BTreeSet<String>,
}

/// Whether the archive is given up.
struct Over(Arc<AtomicBool>);
impl Over {
    fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}
impl Drop for Over {
    fn drop(&mut self) {
        self.set();
    }
}

/// The caller's file, until the archive is given up. A `ZipWriter` that is dropped unfinished still
/// tries to complete its entry and directory, which on a full disk fails again (and asserts that
/// the file didn't shrink); from then on it writes into nothing.
struct Guarded<W> {
    out: W,
    over: Arc<AtomicBool>,
    /// The furthest position there was.
    end: u64,
}
impl<W> Guarded<W> {
    fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }
    fn seen<T>(&self, result: std::io::Result<T>) -> std::io::Result<T> {
        if result.as_ref().is_err_and(|error| error.kind() != std::io::ErrorKind::Interrupted) {
            self.over.store(true, Ordering::Relaxed);
        }
        result
    }
}
impl<W: Write + Seek> Write for Guarded<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.is_over() {
            return Ok(bytes.len());
        }
        let written = self.out.write(bytes);
        self.seen(written)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.is_over() {
            return Ok(());
        }
        let flushed = self.out.flush();
        self.seen(flushed)
    }
}
impl<W: Seek> Seek for Guarded<W> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        if self.is_over() {
            return Ok(if let SeekFrom::Start(at) = to { at } else { self.end });
        }
        let at = self.out.seek(to);
        let at = self.seen(at)?;
        self.end = self.end.max(at);
        Ok(at)
    }
}

impl<W: Write + Seek> MediaZip<W> {
    pub fn new(out: W) -> Self {
        let over = Arc::new(AtomicBool::new(false));
        Self { zip: ZipWriter::new(Guarded { out, over: Arc::clone(&over), end: 0 }), over: Over(over), names: BTreeSet::new() }
    }

    /// Whether an entry already has this name, in any case.
    pub fn holds(&self, name: &str) -> bool {
        self.names.contains(&name.to_lowercase())
    }

    /// Adds the entry `name`, whose at most `length` bytes `fill` writes. An error leaves the archive
    /// unusable: the caller throws away what was written.
    pub fn add<T>(&mut self, name: &str, length: u64, fill: impl FnOnce(&mut dyn Write) -> Result<T, Error>) -> Result<T, Error> {
        if !safe_entry_name(name) {
            return Err(Error::new(ErrorKind::InvalidInput, "an exported file name isn't a safe relative path"));
        }
        if !self.names.insert(name.to_lowercase()) {
            return Err(Error::new(ErrorKind::InvalidInput, "two exported files have the same name"));
        }
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored).large_file(length >= u64::from(u32::MAX));
        self.zip.start_file(name, options).map_err(|_| failed())?;
        let filled = fill(&mut self.zip);
        if filled.is_err() {
            self.over.set();
        }
        filled
    }

    /// Adds the entry `name` with exactly these bytes.
    pub fn add_bytes(&mut self, name: &str, bytes: &[u8], cancel: &TransferCancel) -> Result<(), Error> {
        cancel.check()?;
        self.add(name, bytes.len() as u64, |out| {
            for chunk in bytes.chunks(crate::asset_source::TRANSFER_BYTES) {
                cancel.check()?;
                out.write_all(chunk).map_err(|_| failed())?;
            }
            cancel.check()
        })
    }

    /// Writes the directory and hands back what the archive was written to.
    pub fn finish(self) -> Result<W, Error> {
        let Self { over, zip, .. } = self;
        let out = zip.finish().map_err(|_| failed())?;
        drop(over);
        Ok(out.out)
    }
}

/// `asset`, checked against its hash, for a worker that may wait for storage another thread uses.
pub fn open_media(assets: &AssetStore, asset: &AssetRef, cancel: &TransferCancel) -> Result<VerifiedAsset, Error> {
    #[cfg(target_arch = "wasm32")]
    {
        assets.open_verified(asset, cancel, &StreamMetrics::default())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            cancel.check()?;
            match assets.open_export_verified(asset, cancel, &StreamMetrics::default()) {
                Err(error) if error.kind == ErrorKind::Busy && std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
                result => return result,
            }
        }
    }
}

/// Copies all of `media` to `out`, counting its bytes in `status`.
pub fn copy_media(
    media: &VerifiedAsset,
    out: &mut dyn Write,
    cancel: &TransferCancel,
    status: &mut Progress,
    progress: &mut dyn FnMut(Progress),
) -> Result<u64, Error> {
    let copied = media.copy_to(&mut Counting { output: out, status, progress }, cancel, &StreamMetrics::default())?;
    if copied != media.byte_len() {
        return Err(Error::new(ErrorKind::Internal, "a media file changed while it was exported"));
    }
    Ok(copied)
}

struct Counting<'a> {
    output: &'a mut dyn Write,
    status: &'a mut Progress,
    progress: &'a mut dyn FnMut(Progress),
}
impl Write for Counting<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let n = self.output.write(bytes)?;
        self.status.copied_bytes = self
            .status
            .copied_bytes
            .checked_add(n as u64)
            .filter(|bytes| *bytes <= self.status.total_bytes)
            .ok_or_else(|| std::io::Error::other("the media byte count changed"))?;
        (self.progress)(*self.status);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}

#[cfg(test)]
mod tests;
