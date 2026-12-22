//! Bound replay wire plans and checkpoint-plus-tail identity admission.
use crate::asset_source::{StreamMetrics, TransferCancel};
use crate::{AssetStore, StorageCapability, invalid};
use nodecraft_graph::Changeset;
use nodecraft_types::{Blake3, Error, ErrorKind};
#[cfg(not(target_arch = "wasm32"))]
use std::io::SeekFrom;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};
pub const MAX_STREAM_FRAME_BYTES: u64 = 65 * 1024 * 1024 * 1024;
pub const MAX_STREAM_JOURNAL_BYTES: u64 = 132 * 1024 * 1024 * 1024;
pub const MAX_STREAM_TAIL_BYTES: u64 = 65 * 1024 * 1024 * 1024;
/// Independent recovery lifetime budget: GC of the live graph cannot erase bytes that
/// a checkpoint or prior tail frame still records. A successful checkpoint replaces it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecordedAssets {
    lengths: BTreeMap<Blake3, u64>,
    bytes: u64,
}
impl RecordedAssets {
    pub fn new(lengths: &BTreeMap<Blake3, u64>) -> Result<Self, Error> {
        Self::default().admit(lengths)
    }
    pub fn lengths(&self) -> &BTreeMap<Blake3, u64> {
        &self.lengths
    }
    pub fn byte_len(&self) -> u64 {
        self.bytes
    }
    pub fn len(&self) -> usize {
        self.lengths.len()
    }
    pub fn is_empty(&self) -> bool {
        self.lengths.is_empty()
    }
    pub fn admit(&self, additional: &BTreeMap<Blake3, u64>) -> Result<Self, Error> {
        let mut next = self.clone();
        for (hash, bytes) in additional {
            if let Some(old) = next.lengths.get(hash) {
                if old != bytes {
                    return Err(invalid("recorded asset identity has inconsistent lengths"));
                }
                continue;
            }
            if *bytes > crate::asset_source::MAX_LARGE_ASSET_BYTES {
                return Err(invalid("asset exceeds 8 GiB limit"));
            }
            if next.lengths.len() >= crate::MAX_ASSETS {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    format!("the recovery copy holds at most {} media files between two saves; save the project, then try again", crate::MAX_ASSETS),
                ));
            }
            next.bytes = next
                .bytes
                .checked_add(*bytes)
                .filter(|n| *n <= crate::asset_source::MAX_LARGE_TOTAL_ASSET_BYTES)
                .ok_or_else(|| invalid("the recovery copy holds at most 64 GiB of media between two saves; save the project, then try again"))?;
            next.lengths.insert(*hash, *bytes);
        }
        Ok(next)
    }
}
pub struct FramePlan {
    content: Content,
    bytes: u64,
}
#[cfg(not(target_arch = "wasm32"))]
struct JournalFrame {
    checkpoint: Blake3,
    sequence: u64,
    previous: RecordedAssets,
    next: std::sync::Arc<RecordedAssets>,
}
enum Content {
    Small(Vec<u8>),
    Streaming {
        json: Vec<u8>,
        assets: Vec<crate::VerifiedAsset>,
        #[cfg(not(target_arch = "wasm32"))]
        context: crate::AssetContext,
        #[cfg(not(target_arch = "wasm32"))]
        journal: JournalFrame,
    },
}
impl FramePlan {
    pub fn byte_len(&self) -> u64 {
        self.bytes
    }
    pub fn is_empty(&self) -> bool {
        false
    }
    pub fn small_bytes(&self) -> Result<&[u8], Error> {
        match &self.content {
            Content::Small(bytes) => Ok(bytes),
            _ => Err(unsupported()),
        }
    }
    pub fn write_to(&self, output: &mut dyn Write, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<(), Error> {
        cancel.check()?;
        match &self.content {
            Content::Small(bytes) => output.write_all(bytes).map_err(|_| invalid("cannot append bounded legacy frame")),
            Content::Streaming { json, assets, .. } => {
                // The hash comes first, so an output that only goes forward needs a pass for it.
                let hash = self.body(&mut std::io::sink(), json, assets, cancel, metrics)?;
                self.header(output, &hash)?;
                if self.body(output, json, assets, cancel, metrics)? != hash {
                    return Err(invalid("frame bytes changed after admission"));
                }
                Ok(())
            }
        }
    }
    /// Writes the frame at `output`'s position, reading each asset once: the hash is filled in
    /// after the body it covers. Until then it is zero, which no body hashes to, so a frame cut
    /// off at any point reads as a torn tail, as one cut off in the body always has.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn append_to(&self, output: &mut dyn crate::asset_source::WriteSeek, cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<(), Error> {
        let Content::Streaming { json, assets, .. } = &self.content else { return Err(unsupported()) };
        cancel.check()?;
        let failed = |_| invalid("cannot append frame header");
        let start = output.stream_position().map_err(failed)?;
        self.header(output, &Blake3::from_bytes([0; 32]))?;
        let hash = self.body(output, json, assets, cancel, metrics)?;
        let end = output.stream_position().map_err(failed)?;
        output.seek(SeekFrom::Start(start.checked_add(8).ok_or_else(|| invalid("frame extent overflow"))?)).map_err(failed)?;
        output.write_all(hash.as_bytes()).map_err(failed)?;
        output.seek(SeekFrom::Start(end)).map(|_| ()).map_err(failed)
    }
    fn header(&self, output: &mut (impl Write + ?Sized), hash: &Blake3) -> Result<(), Error> {
        let length = self.bytes.checked_sub(40).ok_or_else(|| invalid("invalid frame extent"))?;
        output.write_all(&length.to_le_bytes()).and_then(|()| output.write_all(hash.as_bytes())).map_err(|_| invalid("cannot append frame header"))
    }
    fn body(
        &self,
        output: &mut (impl Write + ?Sized),
        json: &[u8],
        assets: &[crate::VerifiedAsset],
        cancel: &TransferCancel,
        metrics: &StreamMetrics,
    ) -> Result<Blake3, Error> {
        let mut writer = HashWriter { output, hash: blake3::Hasher::new(), bytes: 0 };
        payload(&mut writer, json, assets, cancel, metrics)?;
        if writer.bytes.checked_add(40) != Some(self.bytes) {
            return Err(invalid("frame extent disagrees with its admission"));
        }
        Ok(Blake3::from_bytes(*writer.hash.finalize().as_bytes()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn admit_journal(&self, checkpoint: Blake3, sequence: u64, recorded: &RecordedAssets) -> Result<std::sync::Arc<RecordedAssets>, Error> {
        match &self.content {
            Content::Streaming { journal, .. } if journal.checkpoint == checkpoint && journal.sequence == sequence && &journal.previous == recorded => {
                Ok(journal.next.clone())
            }
            _ => Err(invalid("frame does not match the active checkpoint, sequence and recorded assets")),
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn check_context(&self, context: &crate::AssetContext) -> Result<(), Error> {
        if let Content::Streaming { context: owner, .. } = &self.content
            && !owner.same(context)
        {
            return Err(Error::new(ErrorKind::Conflict, "frame plan belongs to another storage context"));
        }
        Ok(())
    }
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare(
    identity: Blake3,
    sequence: u64,
    changes: &Changeset,
    assets: &AssetStore,
    referenced: &BTreeSet<Blake3>,
    recorded: &RecordedAssets,
    capability: StorageCapability,
    cancel: &TransferCancel,
    metrics: &StreamMetrics,
) -> Result<(FramePlan, RecordedAssets), Error> {
    cancel.check()?;
    let mut lengths = BTreeMap::new();
    let mut additional = BTreeSet::new();
    for hash in referenced {
        let bytes = assets.descriptor(hash).ok_or_else(|| invalid("replay references a missing retained asset"))?.bytes;
        if let Some(old) = recorded.lengths.get(hash) {
            if *old != bytes {
                return Err(invalid("recorded asset identity has inconsistent lengths"));
            }
        } else {
            lengths.insert(*hash, bytes);
            additional.insert(*hash);
        }
    }
    let next = recorded.admit(&lengths)?; // Complete count/byte admission before content I/O.
    if capability == StorageCapability::SmallV1 {
        if !assets.is_resident_small() {
            return Err(unsupported());
        }
        let bytes = crate::journal::frame_admitted(identity, sequence, changes, assets, &additional)?;
        let length = bytes.len() as u64;
        return Ok((FramePlan { content: Content::Small(bytes), bytes: length }, next));
    }
    if !assets.context().supports_large_assets() {
        return Err(unsupported());
    }
    #[derive(serde::Serialize)]
    struct Record<'a> {
        checkpoint: Blake3,
        sequence: u64,
        changes: &'a Changeset,
    }
    let json = crate::archive::bounded_json(&Record { checkpoint: identity, sequence, changes }, 16 * 1024 * 1024)?;
    let bytes = lengths.values().try_fold(56u64.checked_add(json.len() as u64).ok_or_else(|| invalid("frame extent overflow"))?, |n, bytes| {
        n.checked_add(40).and_then(|n| n.checked_add(*bytes)).filter(|n| *n <= MAX_STREAM_FRAME_BYTES).ok_or_else(|| invalid("frame exceeds 65 GiB limit"))
    })?;
    let mut leases = Vec::new();
    leases.try_reserve_exact(lengths.len()).map_err(|_| invalid("cannot allocate bounded frame asset plan"))?;
    // Neither packs backing files nor waits for a copy that holds the storage, unless an asset
    // was never read: an edit is on the UI thread.
    for hash in lengths.keys() {
        leases.push(assets.verified_content(hash, cancel, metrics)?);
    }
    Ok((
        FramePlan {
            content: Content::Streaming {
                json,
                assets: leases,
                #[cfg(not(target_arch = "wasm32"))]
                context: assets.context().clone(),
                #[cfg(not(target_arch = "wasm32"))]
                journal: JournalFrame { checkpoint: identity, sequence, previous: recorded.clone(), next: std::sync::Arc::new(next.clone()) },
            },
            bytes,
        },
        next,
    ))
}
fn payload(output: &mut dyn Write, json: &[u8], assets: &[crate::VerifiedAsset], cancel: &TransferCancel, metrics: &StreamMetrics) -> Result<(), Error> {
    output
        .write_all(&(json.len() as u64).to_le_bytes())
        .and_then(|()| output.write_all(json))
        .and_then(|()| output.write_all(&(assets.len() as u64).to_le_bytes()))
        .map_err(|_| invalid("cannot write bounded frame metadata"))?;
    for asset in assets {
        cancel.check()?;
        output
            .write_all(asset.hash().as_bytes())
            .and_then(|()| output.write_all(&asset.byte_len().to_le_bytes()))
            .map_err(|_| invalid("cannot write frame asset header"))?;
        let actual = crate::asset_source::copy_and_hash(asset.range(), output, cancel, metrics)?;
        if actual.hash != asset.hash() || actual.bytes != asset.byte_len() {
            return Err(invalid("frame asset changed after verification"));
        }
    }
    Ok(())
}
struct HashWriter<'a, W: Write + ?Sized> {
    output: &'a mut W,
    hash: blake3::Hasher,
    bytes: u64,
}
impl<W: Write + ?Sized> Write for HashWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let n = self.output.write(bytes)?;
        self.bytes = self.bytes.checked_add(n as u64).ok_or_else(|| std::io::Error::other("frame extent overflow"))?;
        self.hash.update(bytes.get(..n).ok_or_else(|| std::io::Error::other("frame write length mismatch"))?);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}
fn unsupported() -> Error {
    Error::new(ErrorKind::Unsupported, "legacy storage requires bounded resident replay; streaming frame capability is unavailable")
}
