//! The portable archive a timeline interchange export writes (#166): one ZIP holding the
//! document, a plain-text report of what it leaves out, and exactly the media it names, each
//! once, under the relative paths the document uses. Entries are stored, not compressed (media
//! is compressed already), and every asset is checked against its hash as it is copied. The
//! archive carries no absolute paths, no account details and nothing the timeline doesn't use.
use crate::AssetStore;
use crate::asset_source::TransferCancel;
pub use crate::media_zip::{MAX_ENTRY_NAME_BYTES, Progress, safe_entry_name};
use crate::media_zip::{MediaZip, copy_media, open_media};
use nodecraft_types::{AssetRef, Error, ErrorKind};
use std::collections::BTreeSet;
use std::io::{Seek, Write};

/// Most media files one archive holds.
pub const MAX_MEDIA: usize = 256;
/// Largest document or report, in bytes.
pub const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
/// Media admitted by one archive, including repeated entries. Verification needs at most
/// one source's private scratch at a time, under the same native workspace quota.
pub const MAX_MEDIA_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// The report's entry name.
pub const REPORT: &str = "report.txt";

/// What an archive holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bundle {
    /// The document's entry name, e.g. `Cut.fcpxml`.
    pub document: String,
    pub xml: String,
    /// What the document leaves out, for a person to read.
    pub report: String,
    /// Optional UTF-8 SubRip companion: its relative entry name and text.
    pub subtitles: Option<(String, String)>,
    /// Each media file's entry name (as the document names it) and the asset it holds.
    pub media: Vec<(String, AssetRef)>,
}

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

impl Bundle {
    /// Refuses unsafe, repeated or too many entry names, and oversized text.
    pub fn check(&self) -> Result<(), Error> {
        if self.media.len() > MAX_MEDIA {
            return Err(invalid("the timeline names too many media files to export"));
        }
        if self.xml.len() > MAX_TEXT_BYTES || self.report.len() > MAX_TEXT_BYTES || self.subtitles.as_ref().is_some_and(|(_, text)| text.len() > MAX_TEXT_BYTES)
        {
            return Err(invalid("the exported document is too large"));
        }
        let mut names = BTreeSet::new();
        for name in std::iter::once(self.document.as_str())
            .chain([REPORT])
            .chain(self.subtitles.iter().map(|(name, _)| name.as_str()))
            .chain(self.media.iter().map(|(name, _)| name.as_str()))
        {
            if !safe_entry_name(name) {
                return Err(invalid("an exported file name isn't a safe relative path"));
            }
            if !names.insert(name.to_lowercase()) {
                return Err(invalid("two exported files have the same name"));
            }
        }
        Ok(())
    }

    /// Descriptor-only admission: no body is read or authenticated here.
    pub fn check_assets(&self, assets: &AssetStore) -> Result<u64, Error> {
        self.check()?;
        let mut total = 0u64;
        for (_, asset) in &self.media {
            let descriptor = assets.descriptor(&asset.hash).ok_or_else(|| invalid("the timeline references missing media"))?;
            total = total
                .checked_add(descriptor.bytes)
                .filter(|bytes| *bytes <= MAX_MEDIA_BYTES)
                .ok_or_else(|| invalid("the timeline's media exceeds the 8 GiB export limit"))?;
        }
        Ok(total)
    }

    /// Writes the archive to `out` and hands it back. A failure part way leaves `out` partly
    /// written: callers write into a staged file they publish only on success.
    pub fn write_to<W: Write + Seek>(&self, assets: &AssetStore, out: W, cancel: &TransferCancel) -> Result<W, Error> {
        self.write_controlled(assets, out, cancel, &mut |_| {})
    }

    /// Worker-side streaming, with one independently verified lease per media file. Indexed
    /// sources are never all staged, and no live verified-cache entry is published.
    pub fn write_controlled<W: Write + Seek>(
        &self,
        assets: &AssetStore,
        out: W,
        cancel: &TransferCancel,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<W, Error> {
        cancel.check()?;
        let total_bytes = self.check_assets(assets)?;
        let mut status = Progress { total_media: self.media.len() as u64, total_bytes, ..Default::default() };
        progress(status);
        let mut zip = MediaZip::new(out);
        for (name, text) in [(self.document.as_str(), &self.xml), (REPORT, &self.report)] {
            zip.add_bytes(name, text.as_bytes(), cancel)?;
        }
        if let Some((name, text)) = &self.subtitles {
            zip.add_bytes(name, text.as_bytes(), cancel)?;
        }
        for (name, asset) in &self.media {
            cancel.check()?;
            status.verifying = true;
            progress(status);
            let media = open_media(assets, asset, cancel)?;
            status.verifying = false;
            progress(status);
            zip.add(name, media.byte_len(), |out| copy_media(&media, out, cancel, &mut status, progress))?;
            status.completed_media = status.completed_media.checked_add(1).ok_or_else(|| invalid("the media count overflowed"))?;
            progress(status);
        }
        cancel.check()?;
        let out = zip.finish()?;
        cancel.check()?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
