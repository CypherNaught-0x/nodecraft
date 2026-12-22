//! Writes one asset's bytes (`history.export`, #557), a timeline interchange archive
//! (`timeline.export_interchange`, #166) or a deck's slides (`deck.export`, #692) to a file the
//! caller names: never over an existing file unless asked, staged so a failed write leaves
//! nothing behind.
use nodecraft_format::AssetStore;
use nodecraft_format::export::ExportRecipe;
use nodecraft_format::interchange::Bundle;
use nodecraft_types::{AssetRef, Error, ErrorKind};
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use {
    crate::recipe::store,
    nodecraft_format::export::{OldRecipe, RecipeOutcome},
};

/// What an export writes.
#[derive(Clone, Debug, PartialEq)]
pub enum Exported {
    /// One asset's bytes, as they are stored; an image can take its recipe along.
    Asset(AssetRef, Option<ExportRecipe>),
    /// An archive of a document and the media it names.
    Bundle(Box<Bundle>),
    /// Metadata-only timeline input. Its XML is assembled on the export worker.
    Timeline(Box<crate::interchange_job::Recipe>),
    /// A deck's slides drawn as a PNG or a PDF (`deck.export`, #692).
    Slides(Box<crate::deck_export::SlidesExport>),
}

/// Longest export path, in bytes.
pub const MAX_PATH_BYTES: usize = 4096;
#[cfg(not(target_arch = "wasm32"))]
const NAME_TAKEN: &str = "a file with that name is already there; export with overwrite to replace it";
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn name_conflict(error: &Error) -> bool {
    error.kind == ErrorKind::Conflict && error.message == NAME_TAKEN
}

/// Refuses a path that can't name a new file: relative, a folder, or too long. Messages never
/// repeat the path.
pub(crate) fn check(path: &Path) -> Result<(), Error> {
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.is_empty() || bytes.len() > MAX_PATH_BYTES || bytes.contains(&0) {
        return Err(Error::new(ErrorKind::InvalidInput, "the export path is empty, too long or malformed"));
    }
    if !path.is_absolute() {
        return Err(Error::new(ErrorKind::InvalidInput, "the export path must be absolute"));
    }
    if path.file_name().is_none() {
        return Err(Error::new(ErrorKind::InvalidInput, "the export path must end in a file name"));
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn write(_: &AssetStore, _: &Exported, _: &Path, _: bool) -> Result<serde_json::Value, Error> {
    Err(Error::new(ErrorKind::Unsupported, "exporting to a file needs the desktop app"))
}

/// Streams `what` to `path`; returns the command's result, with how many bytes were written.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write(assets: &AssetStore, what: &Exported, path: &Path, overwrite: bool) -> Result<serde_json::Value, Error> {
    write_controlled(assets, what, path, overwrite, None).map(|(_, result)| result)
}

/// What a file export wrote.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Saved {
    pub bytes: u64,
    /// What became of the recipe, when one was asked for and the file is an image.
    pub recipe: Option<RecipeOutcome>,
    /// What became of a recipe file that was there already, under this image's name.
    pub old_recipe: Option<OldRecipe>,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_background(
    assets: &AssetStore,
    what: &Exported,
    path: &Path,
    overwrite: bool,
    control: &crate::export_job::Control,
) -> Result<Saved, Error> {
    write_controlled(assets, what, path, overwrite, Some(control)).map(|(saved, _)| saved)
}

#[cfg(not(target_arch = "wasm32"))]
fn write_controlled(
    assets: &AssetStore,
    what: &Exported,
    path: &Path,
    overwrite: bool,
    control: Option<&crate::export_job::Control>,
) -> Result<(Saved, serde_json::Value), Error> {
    use nodecraft_format::asset_source::StreamMetrics;
    use std::io::Seek;
    if let Some(control) = control {
        control.phase(crate::export_job::ExportPhase::Checking)?;
    }
    check(path)?;
    if path.is_dir() {
        return Err(Error::new(ErrorKind::InvalidInput, "the export path is a folder; name a file in it"));
    }
    if !path.parent().is_some_and(Path::is_dir) {
        return Err(Error::new(ErrorKind::NotFound, "the export folder doesn't exist"));
    }
    // Numbered folder exports should skip occupied names before authenticating a large body.
    // The atomic writer still enforces no replacement if a file appears after this check.
    if !overwrite && path.symlink_metadata().is_ok() {
        return Err(io_error(std::io::ErrorKind::AlreadyExists));
    }
    let cancel = control.map(|control| control.cancel.clone()).unwrap_or_default();
    let timeline;
    let what = if let Exported::Timeline(recipe) = what {
        recipe.check(assets)?;
        timeline = Exported::Bundle(Box::new(recipe.prepare(&mut || cancel.check())?.bundle()?));
        &timeline
    } else {
        what
    };
    // The verifier creates managed scratch only for uncached indexed bytes. It shares the
    // session's quota while leaving the live context and transfer gate available. The
    // pinned reader owns its scratch through cleanup; the process slot bounds workers.
    let lease = if control.is_some()
        && let Exported::Asset(asset, _) = what
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        Some(loop {
            cancel.check()?;
            match assets.open_export_verified(asset, &cancel, &StreamMetrics::default()) {
                Ok(lease) => break lease,
                Err(error) if error.kind == ErrorKind::Busy && std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(error) => return Err(error),
            }
        })
    } else {
        None
    };
    // Checked before the file appears. The archive checks each asset as it copies it, into a
    // staged file, so a missing or damaged asset leaves nothing behind either way.
    match what {
        Exported::Asset(asset, _) if lease.is_none() => drop(assets.open_verified(asset, &cancel, &StreamMetrics::default())?),
        Exported::Asset(..) => {}
        Exported::Bundle(bundle) => {
            bundle.check_assets(assets)?;
        }
        Exported::Slides(_) => {}
        Exported::Timeline(_) => return Err(Error::new(ErrorKind::Internal, "the timeline export wasn't prepared")),
    }
    // Slides are drawn before the file appears, so a slide that can't be drawn leaves nothing.
    let drawn = match what {
        Exported::Slides(slides) => Some(crate::deck_export::render(assets, slides)?),
        Exported::Asset(..) | Exported::Bundle(_) | Exported::Timeline(_) => None,
    };
    if let Some(control) = control {
        control.phase(crate::export_job::ExportPhase::Writing)?;
    }
    let mut copied: Result<u64, Error> = Ok(0);
    let mut failed = None;
    let mut stored = store::Copied::Done(None);
    let fill = |file: &mut std::fs::File| {
        let mut out = Recording { file, failed: &mut failed };
        copied = match what {
            Exported::Asset(asset, recipe) => {
                let done = store::copy(asset, recipe.as_ref(), &mut out, |out| match &lease {
                    Some(lease) => lease.copy_to(out, &cancel, &StreamMetrics::default()),
                    None => assets.copy_verified_to(asset, out, &cancel, &StreamMetrics::default()),
                });
                done.map(|(bytes, done)| {
                    stored = done;
                    bytes
                })
            }
            Exported::Bundle(bundle) => bundle
                .write_controlled(assets, &mut out, &cancel, &mut |progress| {
                    if let Some(control) = control {
                        control.archive_progress(progress);
                    }
                })
                .and_then(|out| out.stream_position().map_err(|_| Error::new(ErrorKind::Internal, "the archive couldn't be written"))),
            Exported::Slides(_) => {
                let bytes = drawn.as_ref().map_or(&[][..], |drawn| &drawn.bytes);
                std::io::Write::write_all(&mut out, bytes)
                    .map(|()| bytes.len() as u64)
                    .map_err(|_| Error::new(ErrorKind::Internal, "the file couldn't be written"))
            }
            Exported::Timeline(_) => Err(Error::new(ErrorKind::Internal, "the timeline export wasn't prepared")),
        };
        if copied.is_ok()
            && let Some(control) = control
            && let Err(error) = control.phase(crate::export_job::ExportPhase::Finishing)
        {
            copied = Err(error);
        }
        match &copied {
            Ok(_) => Ok(()),
            Err(_) => Err(std::io::Error::other("the export couldn't be written")),
        }
    };
    let replaced = overwrite && path.symlink_metadata().is_ok();
    let written = if overwrite { craft_atomic::atomic_write_with(path, fill) } else { craft_atomic::write_new_with(path, fill) };
    match written {
        Ok(()) => copied.map(|bytes| {
            // The image is in place; a recipe file beside it can fail without undoing that.
            let recipe = match stored {
                store::Copied::Done(outcome) => outcome,
                store::Copied::Beside(text) => Some(store::beside(path, text, replaced)),
            };
            let old_recipe = matches!(what, Exported::Asset(..)).then(|| store::clear_old(path, recipe.as_ref(), replaced)).flatten();
            let mut result = match (what, &drawn) {
                (Exported::Slides(slides), Some(drawn)) => slides.result(bytes, &drawn.unreadable, &drawn.font_fallbacks),
                _ => serde_json::json!({"bytes": bytes}),
            };
            if let Some(recipe) = &recipe {
                result["recipe"] = serde_json::json!(recipe);
            }
            if let Some(old) = old_recipe {
                result["old_recipe"] = serde_json::json!(old);
            }
            (Saved { bytes, recipe, old_recipe }, result)
        }),
        // A write that failed inside the copy says why the file did; else the copy's own error.
        Err(error) => Err(match (failed, copied) {
            (Some(kind), _) => io_error(kind),
            (None, Err(copy)) => copy,
            (None, Ok(_)) => io_error(error.kind()),
        }),
    }
}

/// Copy one asset into a *held* file descriptor using the same verifying copy as history.export.
/// Folder-granted exports provide their own descriptor-relative publication; they cannot use
/// `write`'s path-based publication because a folder can be renamed concurrently.
///
/// Unix only, like its only caller: the descriptor-relative writer in `local_export::secure` is
/// the sole user, and elsewhere folder export is refused rather than done by a weaker path.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub(crate) fn copy_asset_to<'a>(
    assets: &AssetStore,
    asset: &AssetRef,
    recipe: Option<&'a ExportRecipe>,
    file: &mut std::fs::File,
) -> Result<(u64, store::Copied<'a>), Error> {
    use nodecraft_format::asset_source::{StreamMetrics, TransferCancel};
    let cancel = TransferCancel::default();
    drop(assets.open_verified(asset, &cancel, &StreamMetrics::default())?);
    let mut failed = None;
    let mut output = Recording { file, failed: &mut failed };
    let result = store::copy(asset, recipe, &mut output, |out| assets.copy_verified_to(asset, out, &cancel, &StreamMetrics::default()));
    match failed {
        Some(kind) => Err(io_error(kind)),
        None => result,
    }
}

/// A file writer that remembers why a write failed, which the copy's own error doesn't carry.
#[cfg(not(target_arch = "wasm32"))]
struct Recording<'a> {
    file: &'a mut std::fs::File,
    failed: &'a mut Option<std::io::ErrorKind>,
}
#[cfg(not(target_arch = "wasm32"))]
impl std::io::Write for Recording<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.file.write(bytes);
        record(self.failed, &written);
        written
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let flushed = self.file.flush();
        record(self.failed, &flushed);
        flushed
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl std::io::Seek for Recording<'_> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let sought = self.file.seek(to);
        record(self.failed, &sought);
        sought
    }
}

/// Keeps the first real failure; `write_all` retries an interrupted write, so that isn't one.
#[cfg(not(target_arch = "wasm32"))]
fn record<T>(failed: &mut Option<std::io::ErrorKind>, result: &std::io::Result<T>) {
    if let Err(error) = result
        && error.kind() != std::io::ErrorKind::Interrupted
        && failed.is_none()
    {
        *failed = Some(error.kind());
    }
}

/// What a failed write means to the person exporting, without the path.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn io_error(kind: std::io::ErrorKind) -> Error {
    use std::io::ErrorKind as Io;
    match kind {
        Io::AlreadyExists => Error::new(ErrorKind::Conflict, NAME_TAKEN),
        Io::StorageFull | Io::QuotaExceeded | Io::FileTooLarge => Error::new(ErrorKind::Internal, "the disk is full; free some space and export again"),
        Io::PermissionDenied | Io::ReadOnlyFilesystem => Error::new(ErrorKind::InvalidInput, "NodeCraft can't write there; choose another folder"),
        Io::NotFound => Error::new(ErrorKind::NotFound, "the export folder doesn't exist"),
        Io::IsADirectory => Error::new(ErrorKind::InvalidInput, "the export path is a folder; name a file in it"),
        _ => Error::new(ErrorKind::Internal, "the file couldn't be written"),
    }
}

#[cfg(test)]
mod tests;
