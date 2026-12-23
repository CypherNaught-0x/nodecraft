//! Writes a recipe with an exported image: inside a PNG, or in a small file beside another image.
//! The image is never lost to its recipe: what goes wrong here is reported with the export.
#[cfg(not(target_arch = "wasm32"))]
use super::MAX_BYTES;
use super::{KEYWORD, SIDECAR};
#[cfg(not(target_arch = "wasm32"))]
use nodecraft_format::export::OldRecipe;
use nodecraft_format::export::{ExportRecipe, RecipeOutcome};
use nodecraft_media::PngTextWriter;
use nodecraft_types::{AssetRef, Error, ErrorKind};
use std::io::Write;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

/// What copying an image did about its recipe.
pub(crate) enum Copied<'a> {
    /// Nothing more to do; `None` when no recipe was asked for, or the file isn't an image.
    Done(Option<RecipeOutcome>),
    /// The format holds no recipe: this text goes in a file beside the image.
    Beside(&'a str),
}

/// Runs `copy` into `out`, with the recipe put into a PNG on its way. Returns the bytes written,
/// the recipe's included.
pub(crate) fn copy<'a>(
    asset: &AssetRef,
    recipe: Option<&'a ExportRecipe>,
    out: &mut dyn Write,
    copy: impl FnOnce(&mut dyn Write) -> Result<u64, Error>,
) -> Result<(u64, Copied<'a>), Error> {
    let mime = asset.mime.essence();
    let recipe = recipe.filter(|_| mime.starts_with("image/"));
    let text = match recipe {
        None => return Ok((copy(out)?, Copied::Done(None))),
        Some(ExportRecipe::Unavailable(reason)) => {
            let outcome = RecipeOutcome::NotRecorded { reason: reason.clone() };
            return Ok((copy(out)?, Copied::Done(Some(outcome))));
        }
        Some(ExportRecipe::Text(text)) => text,
    };
    if mime != "image/png" {
        return Ok((copy(out)?, Copied::Beside(text)));
    }
    let mut writer = PngTextWriter::new(out, KEYWORD, text).map_err(|error| Error::new(ErrorKind::Internal, error.to_string()))?;
    let bytes = copy(&mut writer)?;
    let (_, added) = writer.finish().map_err(|error| crate::export::io_error(error.kind()))?;
    match added {
        Some(added) => Ok((bytes.saturating_add(added), Copied::Done(Some(RecipeOutcome::Embedded)))),
        // Stored as a PNG but not laid out like one: leave it as it is.
        None => Ok((bytes, Copied::Beside(text))),
    }
}

/// Whether [`copy`] can store this recipe, for a writer that can't take back what it has begun.
pub(crate) fn check(asset: &AssetRef, recipe: Option<&ExportRecipe>) -> Result<(), Error> {
    match recipe {
        Some(ExportRecipe::Text(text)) if asset.mime.essence() == "image/png" => {
            PngTextWriter::new(std::io::sink(), KEYWORD, text).map(|_| ()).map_err(|error| Error::new(ErrorKind::Internal, error.to_string()))
        }
        _ => Ok(()),
    }
}

/// The name of the recipe file beside `image`.
pub(crate) fn sidecar_name(image: &str) -> String {
    format!("{image}{SIDECAR}")
}

/// What a recipe file that couldn't be written means for the export.
pub(crate) fn not_saved(error: &Error) -> RecipeOutcome {
    let reason = if crate::export::name_conflict(error) { "a file with the recipe's name is already there".to_owned() } else { error.message.clone() };
    RecipeOutcome::NotSaved { reason }
}

/// Whether an existing file's bytes are a recipe, so replacing the image may replace it too.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn replaceable(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(super::is_recipe)
}

/// Removes the recipe file beside a replaced image once it describes another one: `outcome` says
/// whether the new image's own recipe took its place. When no image was `replaced` the file is
/// someone's still, so it stays. `None` when there is none, or the file under its name isn't a
/// recipe.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn clear_old(path: &Path, outcome: Option<&RecipeOutcome>, replaced: bool) -> Option<OldRecipe> {
    if matches!(outcome, Some(RecipeOutcome::Sidecar { .. })) {
        return None;
    }
    let mut file = path.file_name()?.to_os_string();
    file.push(SIDECAR);
    let path = path.with_file_name(file);
    existing(&path).filter(|bytes| replaceable(bytes))?;
    if !replaced {
        return Some(OldRecipe::Left);
    }
    // This takes away the name itself, so a link put there meanwhile is never followed.
    Some(if std::fs::remove_file(&path).is_ok() { OldRecipe::Removed } else { OldRecipe::Kept })
}

/// Writes `text` beside the image at `path`. A recipe there is replaced when the image was;
/// any other file is left alone.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn beside(path: &Path, text: &str, replaced: bool) -> RecipeOutcome {
    let Some(name) = path.file_name() else { return not_saved(&Error::new(ErrorKind::InvalidInput, "the export path must end in a file name")) };
    let mut file = name.to_os_string();
    file.push(SIDECAR);
    let shown = sidecar_name(&name.to_string_lossy());
    let path: PathBuf = path.with_file_name(file);
    let fill = |out: &mut std::fs::File| out.write_all(text.as_bytes());
    let there = existing(&path);
    if there.as_deref() == Some(text.as_bytes()) {
        return RecipeOutcome::Sidecar { file: shown };
    }
    let old = replaced && there.is_some_and(|bytes| replaceable(&bytes));
    let written = if old { craft_atomic::atomic_write_with(&path, fill) } else { craft_atomic::write_new_with(&path, fill) };
    match written {
        Ok(()) => RecipeOutcome::Sidecar { file: shown },
        Err(error) => not_saved(&crate::export::io_error(error.kind())),
    }
}

/// A regular file's bytes when it is small enough to be a recipe. Never follows a link.
#[cfg(not(target_arch = "wasm32"))]
fn existing(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}
