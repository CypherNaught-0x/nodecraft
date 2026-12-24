//! Writes one asset's bytes (`history.export`, #557), a timeline interchange archive
//! (`timeline.export_interchange`, #166), a deck's slides (`deck.export`, #692), a copy of the
//! project (`file.save_copy`), a backup (`backup.create`) or results as one ZIP
//! (`export.results_zip`, #1224) to a file the caller names: never over an existing file unless
//! asked, staged so a failed write leaves nothing behind.
#[cfg(not(target_arch = "wasm32"))]
use crate::recipe::store;
use nodecraft_format::AssetStore;
use nodecraft_format::export::ExportRecipe;
use nodecraft_format::interchange::Bundle;
use nodecraft_types::{AssetRef, Error, ErrorKind};
use std::path::Path;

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
    /// The project with its media, as a project file (`file.save_copy`).
    Project(Box<nodecraft_graph::Project>),
    /// A deck's slides, each drawn as a PNG of its own in the folder the path names, called
    /// `name` and a number (`deck.export_images`).
    SlideImages { slides: Box<crate::deck_export::SlidesExport>, name: String },
    /// The project and the person's libraries as one backup (`backup.create`).
    Backup(Box<crate::backup::Backup>),
    /// Results as one ZIP (`export.results_zip`, `export.node_zip`, #1224).
    Zip(Box<crate::zip_export::Archive>),
}

/// Longest export path, in bytes.
pub const MAX_PATH_BYTES: usize = 4096;
const NAME_TAKEN: &str = "a file with that name is already there; export with overwrite to replace it";
pub(crate) fn name_conflict(error: &Error) -> bool {
    error.kind == ErrorKind::Conflict && error.message == NAME_TAKEN
}

/// Said when the project's storage is in use for longer than a reader waits.
pub(crate) fn storage_busy() -> Error {
    Error::new(ErrorKind::Busy, "the project's storage is busy, perhaps with a large import; try again when it's done")
}

/// How long to wait for storage another thread is using. Importing or tidying a large file holds
/// it for that long, and says nothing about the file being read.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub(crate) struct Wait<'a> {
    pub cancel: &'a nodecraft_format::asset_source::TransferCancel,
    pub patience: std::time::Duration,
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> Wait<'a> {
    /// On a thread of its own, where waiting holds nobody up.
    pub fn worker(cancel: &'a nodecraft_format::asset_source::TransferCancel) -> Self {
        Self { cancel, patience: std::time::Duration::from_secs(30) }
    }
    /// On the thread that asked, which may be the window's.
    pub fn caller(cancel: &'a nodecraft_format::asset_source::TransferCancel) -> Self {
        Self { cancel, patience: std::time::Duration::from_secs(2) }
    }
    /// `read`, again for as long as it is only `Busy`, until it answers, the patience is over or
    /// the work is cancelled.
    pub fn read<T>(&self, mut read: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
        let started = std::time::Instant::now();
        loop {
            self.cancel.check()?;
            match read() {
                Err(error) if error.kind == ErrorKind::Busy && started.elapsed() < self.patience => std::thread::sleep(std::time::Duration::from_millis(20)),
                Err(error) if error.kind == ErrorKind::Busy => return Err(storage_busy()),
                answer => return answer,
            }
        }
    }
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
    write_controlled(assets, what, path, overwrite, None)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_background(
    assets: &AssetStore,
    what: &Exported,
    path: &Path,
    overwrite: bool,
    control: &crate::export_job::Control,
) -> Result<serde_json::Value, Error> {
    write_controlled(assets, what, path, overwrite, Some(control))
}

#[cfg(not(target_arch = "wasm32"))]
fn write_controlled(
    assets: &AssetStore,
    what: &Exported,
    path: &Path,
    overwrite: bool,
    control: Option<&crate::export_job::Control>,
) -> Result<serde_json::Value, Error> {
    use nodecraft_format::asset_source::StreamMetrics;
    use std::io::Seek;
    if let Some(control) = control {
        control.phase(crate::export_job::ExportPhase::Checking)?;
    }
    if let Exported::SlideImages { slides, name } = what {
        return crate::deck_export::write_images(assets, slides, name, path, control);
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
    let wait = if control.is_some() { Wait::worker(&cancel) } else { Wait::caller(&cancel) };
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
        Some(wait.read(|| assets.open_export_verified(asset, &cancel, &StreamMetrics::default()))?)
    } else {
        None
    };
    // Checked before the file appears. The archive checks each asset as it copies it, into a
    // staged file, so a missing or damaged asset leaves nothing behind either way.
    match what {
        // Checked once, it is at hand for the copy below even if storage is busy again by then.
        Exported::Asset(asset, _) if lease.is_none() => {
            drop(wait.read(|| assets.open_verified(asset, &cancel, &StreamMetrics::default()))?);
        }
        Exported::Asset(..) => {}
        Exported::Bundle(bundle) => {
            bundle.check_assets(assets)?;
        }
        // Each result is checked before its entry begins, and a missing one is that entry's failure.
        Exported::Slides(_) | Exported::Project(_) | Exported::Backup(_) | Exported::Zip(_) => {}
        Exported::Timeline(_) | Exported::SlideImages { .. } => return Err(unprepared()),
    }
    // Slides are drawn before the file appears, so a slide that can't be drawn leaves nothing.
    let drawn = match what {
        Exported::Slides(slides) => {
            let total = u32::try_from(slides.slides.len()).unwrap_or(u32::MAX);
            let step = |drawn: usize| {
                control.map_or(Ok(()), |control| {
                    control.drawing(crate::export_job::ExportProgress {
                        completed: u32::try_from(drawn).unwrap_or(u32::MAX),
                        total,
                        written: 0,
                        failed: 0,
                        recipes_left: 0,
                    })
                })
            };
            Some(crate::deck_export::render(assets, slides, &wait, &step)?)
        }
        _ => None,
    };
    // The archive is prepared, and all its media checked, before the file appears.
    let archive = match what {
        Exported::Project(project) => Some(wait.read(|| archive(project, assets, &cancel))?),
        Exported::Backup(backup) => backup.project.as_ref().map(|project| wait.read(|| archive(project, assets, &cancel))).transpose()?,
        _ => None,
    };
    let backup = match what {
        Exported::Backup(backup) => Some(crate::backup::files::prepare(backup, archive.clone(), &cancel)?),
        _ => None,
    };
    if let Some(control) = control {
        control.phase(crate::export_job::ExportPhase::Writing)?;
    }
    let mut copied: Result<u64, Error> = Ok(0);
    let mut failed = None;
    let mut stored = store::Copied::Done(None);
    let mut zipped = None;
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
            Exported::Project(_) => {
                archive.as_ref().ok_or_else(unprepared).and_then(|plan| plan.write_to(&mut out, &cancel, &StreamMetrics::default()).map(|()| plan.byte_len()))
            }
            Exported::Backup(what) => backup.as_ref().ok_or_else(unprepared).and_then(|backup| {
                backup.write_to(&mut out, what.passphrase.as_ref(), &cancel, |progress| {
                    if let Some(control) = control {
                        control.archive_progress(progress);
                    }
                })
            }),
            Exported::Zip(archive) => archive
                .write_to(assets, &mut out, &cancel, &mut |progress| {
                    if let Some(control) = control {
                        control.archive_progress(progress);
                    }
                })
                .and_then(|(out, result)| {
                    zipped = Some(result);
                    out.stream_position().map_err(|_| Error::new(ErrorKind::Internal, "the archive couldn't be written"))
                }),
            Exported::Timeline(_) | Exported::SlideImages { .. } => Err(unprepared()),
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
            let picture = matches!(what, Exported::Asset(..) | Exported::Slides(_));
            let old_recipe = picture.then(|| store::clear_old(path, recipe.as_ref(), replaced)).flatten();
            let mut result = match (what, &drawn) {
                (Exported::Zip(_), _) if let Some(mut result) = zipped => {
                    result["bytes"] = serde_json::json!(bytes);
                    result
                }
                (Exported::Slides(slides), Some(drawn)) => slides.result(bytes, drawn),
                (Exported::Backup(_), _) if let Some(backup) = &backup => {
                    let mut result = backup.result();
                    result["bytes"] = serde_json::json!(bytes);
                    result
                }
                _ => serde_json::json!({"bytes": bytes}),
            };
            if let Some(recipe) = &recipe {
                result["recipe"] = serde_json::json!(recipe);
            }
            if let Some(old) = old_recipe {
                result["old_recipe"] = serde_json::json!(old);
            }
            result
        }),
        // A write that failed inside the copy says why the file did; else the copy's own error.
        Err(error) => Err(match (failed, copied) {
            (Some(kind), _) => io_error(kind),
            (None, Err(copy)) => copy,
            (None, Ok(_)) => io_error(error.kind()),
        }),
    }
}

/// `project` with the media it uses as a project file, prepared as the session's storage can: a
/// session without any (a joined window) holds everything in memory.
#[cfg(not(target_arch = "wasm32"))]
fn archive(
    project: &nodecraft_graph::Project,
    assets: &AssetStore,
    cancel: &nodecraft_format::asset_source::TransferCancel,
) -> Result<nodecraft_format::ArchivePlan, Error> {
    use nodecraft_format::StorageCapability::{SmallV1, StreamingV2};
    let snapshot = nodecraft_format::Snapshot { project: project.clone(), assets: assets.clone(), epoch: 0 };
    let capability = if assets.context().supports_large_assets() { StreamingV2 } else { SmallV1 };
    nodecraft_format::ArchivePlan::prepare(&snapshot, capability, cancel, &nodecraft_format::asset_source::StreamMetrics::default())
}

#[cfg(not(target_arch = "wasm32"))]
fn unprepared() -> Error {
    Error::new(ErrorKind::Internal, "the export wasn't prepared")
}

/// Copy one asset, opened by the caller, into a *held* file descriptor using the same verifying copy as history.export.
/// Folder-granted exports provide their own descriptor-relative publication; they cannot use
/// `write`'s path-based publication because a folder can be renamed concurrently.
///
/// Unix only, like its only caller: the descriptor-relative writer in `local_export::secure` is
/// the sole user, and elsewhere folder export is refused rather than done by a weaker path.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub(crate) fn copy_asset_to<'a>(
    lease: &nodecraft_format::VerifiedAsset,
    asset: &AssetRef,
    recipe: Option<&'a ExportRecipe>,
    file: &mut std::fs::File,
) -> Result<(u64, store::Copied<'a>), Error> {
    use nodecraft_format::asset_source::{StreamMetrics, TransferCancel};
    let cancel = TransferCancel::default();
    let mut failed = None;
    let mut output = Recording { file, failed: &mut failed };
    let result = store::copy(asset, recipe, &mut output, |out| lease.copy_to(out, &cancel, &StreamMetrics::default()));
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

/// Storage in use, for tests of what reads it meanwhile.
#[cfg(test)]
pub(crate) mod busy {
    use nodecraft_types::Error;

    /// `files` as a project keeps them on disk, in `dir`: reading one needs the storage.
    pub(crate) fn on_disk(dir: &std::path::Path, files: &[&[u8]]) -> nodecraft_format::AssetStore {
        let storage = nodecraft_format::NativeStorage::new(dir.join("recovery")).unwrap();
        let mut assets = nodecraft_format::AssetStore::with_context(nodecraft_format::ProjectStorage::asset_context(&storage).unwrap());
        for file in files {
            let hash = assets.import_reader(&mut std::io::Cursor::new(file.to_vec()), &Default::default(), &Default::default()).unwrap();
            assert!(assets.get(&hash).is_none(), "it is on disk");
        }
        assets
    }

    /// Media that can't be read until the test lets it: storing it keeps the project's storage in
    /// use for that long, as a large import does.
    struct Slow {
        reading: std::sync::mpsc::SyncSender<()>,
        go_on: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl nodecraft_format::asset_source::AssetSource for Slow {
        fn byte_len(&self) -> u64 {
            5
        }
        fn read_at(&self, offset: u64, buffer: &mut [u8]) -> Result<usize, Error> {
            // Only the first read has anyone at the other end.
            if self.reading.send(()).is_ok() {
                let _ = self.go_on.lock().unwrap().recv();
            }
            let rest = b"large".get(usize::try_from(offset).unwrap()..).unwrap_or_default();
            let n = rest.len().min(buffer.len());
            buffer[..n].copy_from_slice(&rest[..n]);
            Ok(n)
        }
    }

    /// The storage of a project in use, until this is dropped.
    pub(crate) struct Hold {
        free: Option<std::sync::mpsc::Sender<()>>,
        large: Option<std::thread::JoinHandle<Result<(), Error>>>,
    }

    impl Hold {
        pub(crate) fn new(assets: &nodecraft_format::AssetStore) -> Self {
            use nodecraft_format::asset_source::AssetRange;
            let ((reading, started), (free, go_on)) = (std::sync::mpsc::sync_channel(0), std::sync::mpsc::channel::<()>());
            let store = assets.clone();
            let large = std::thread::spawn(move || {
                let source = Slow { reading, go_on: go_on.into() };
                store.seal(&AssetRange::new(std::sync::Arc::new(source), 0, 5).unwrap(), &Default::default(), &Default::default()).map(|_| ())
            });
            started.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            Self { free: Some(free), large: Some(large) }
        }
    }

    impl Drop for Hold {
        /// The storage is free once this returns.
        fn drop(&mut self) {
            drop(self.free.take());
            let done = self.large.take().map(std::thread::JoinHandle::join);
            if !std::thread::panicking() {
                done.unwrap().unwrap().unwrap();
            }
        }
    }

    /// Runs `work` while the storage of `assets` is in use, and frees it once `until` has passed,
    /// or without one when `work` is done.
    pub(crate) fn while_busy<T>(assets: &nodecraft_format::AssetStore, until: Option<std::time::Duration>, work: impl FnOnce() -> T) -> T {
        let hold = Hold::new(assets);
        let Some(until) = until else { return work() };
        let free = std::thread::spawn(move || {
            std::thread::sleep(until);
            drop(hold);
        });
        let done = work();
        free.join().unwrap();
        done
    }
}
