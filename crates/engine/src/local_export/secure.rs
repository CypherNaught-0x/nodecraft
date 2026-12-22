//! Unix folder-grant implementation: never resolve an output through a mutable pathname.
//! All directory traversal and publication use descriptors held under the originally opened root.
use crate::recipe::store;
use nodecraft_format::AssetStore;
use nodecraft_format::export::{ExportRecipe, MAX_NAME_BYTES, OldRecipe, RecipeOutcome};
use nodecraft_types::{AssetRef, Error, ErrorKind};
use rustix::fs::{self, AtFlags, Mode, OFlags};
use std::fs::File;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Component, Path};
use std::sync::Arc;

const CHANGED: &str = "the export folder changed during export; choose the folder again";
const LINK: &str = "an export folder or file name is a symbolic link; choose another name";
/// The mode a new export file is created with. `openat` applies the process umask to it, so a
/// batch file gets the same permissions `history.export` gives a file.
const PUBLIC_MODE: Mode = Mode::from_bits_truncate(0o666);

fn error(error: rustix::io::Errno) -> Error {
    if error == rustix::io::Errno::NOSYS || error == rustix::io::Errno::OPNOTSUPP {
        return Error::new(ErrorKind::Unsupported, "this filesystem lacks secure descriptor-relative export operations; choose another folder");
    }
    crate::export::io_error(std::io::Error::from(error).kind())
}

fn safe_component(dir: impl AsFd, name: &std::ffi::OsStr) -> Result<OwnedFd, Error> {
    // Stat without following links for an actionable refusal, then open with O_NOFOLLOW
    // independently: an attacker changing the component between these calls cannot win.
    let stat = fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(error)?;
    if fs::FileType::from_raw_mode(stat.st_mode).is_symlink() {
        return Err(Error::new(ErrorKind::InvalidInput, LINK));
    }
    fs::openat(&dir, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()).map_err(|err| {
        if err == rustix::io::Errno::NOSYS || err == rustix::io::Errno::OPNOTSUPP { error(err) } else { Error::new(ErrorKind::InvalidInput, CHANGED) }
    })
}

/// Open a canonical absolute root once. The host keeps this descriptor for the entire grant.
/// Canonicalization of an app-picked root is intentional; its *descendants* never follow links.
pub(super) fn open_root(root: &Path) -> Result<Arc<File>, Error> {
    let mut current = fs::open("/", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).map_err(error)?;
    for part in root.components() {
        match part {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => current = safe_component(&current, name)?,
            _ => return Err(Error::new(ErrorKind::InvalidInput, CHANGED)),
        }
    }
    Ok(Arc::new(File::from(current)))
}

fn relative(root: &File, remainder: &Path) -> Result<File, Error> {
    let mut current = fs::openat(root, ".", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()).map_err(error)?;
    for part in remainder.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => current = safe_component(&current, name)?,
            _ => return Err(Error::new(ErrorKind::InvalidInput, CHANGED)),
        }
    }
    Ok(File::from(current))
}

/// Unwinding a reader/worker must release its private output link as well as its file.
struct Staging<'a> {
    parent: &'a File,
    name: &'a str,
    identity: fs::Stat,
    done: bool,
}
impl Staging<'_> {
    fn clean(&mut self) -> Result<(), Error> {
        let current = fs::statat(self.parent, self.name, AtFlags::SYMLINK_NOFOLLOW).map_err(error)?;
        if current.st_dev != self.identity.st_dev || current.st_ino != self.identity.st_ino {
            return Err(Error::new(ErrorKind::Conflict, "the private export staging name changed"));
        }
        fs::unlinkat(self.parent, self.name, AtFlags::empty()).map_err(error)?;
        self.done = true;
        Ok(())
    }
}
impl Drop for Staging<'_> {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.clean();
        }
    }
}

/// Pinned destination; compare its inode to the folder reachable from the granted root
/// immediately before each publication. A replaced component is never traversed as a link.
pub(crate) struct Destination<'a> {
    root: &'a File,
    root_path: &'a Path,
    remainder: &'a Path,
    parent: File,
}

impl<'a> Destination<'a> {
    /// New workflow saves publish complete files only, with no replacement fallback. Both
    /// the data and manifest use this same pinned-parent authority, never a pathname writer.
    pub(crate) fn publish_new(
        &self,
        name: &str,
        cancel: &nodecraft_format::asset_source::TransferCancel,
        fill: impl FnOnce(&mut File) -> Result<u64, Error>,
    ) -> Result<(u64, Option<String>), Error> {
        self.verify()?;
        cancel.check()?;
        if name.is_empty() || name.len() > 240 || name.contains(['/', '\\', '\0']) || name.contains("..") {
            return Err(Error::new(ErrorKind::InvalidInput, "the export file name is invalid"));
        }
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| Error::new(ErrorKind::Internal, "could not create an export staging name"))?;
        let staging = format!(".nodecraft-results-{}", hex_name(&nonce));
        let fd = fs::openat(&self.parent, staging.as_str(), OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, PUBLIC_MODE)
            .map_err(error)?;
        let mut file = File::from(fd);
        let meta = fs::fstat(&file).map_err(error)?;
        let mut staging_guard = Staging { parent: &self.parent, name: &staging, identity: meta, done: false };
        let result = fill(&mut file).and_then(|bytes| {
            cancel.check()?;
            file.sync_all().map_err(|e| crate::export::io_error(e.kind()))?;
            self.verify()?;
            cancel.check()?;
            // linkat is atomic no-replace publication. A filesystem without hard links
            // refuses rather than exposing a partially copied final file.
            fs::linkat(&self.parent, staging.as_str(), &self.parent, name, AtFlags::empty()).map_err(error)?;
            Ok(bytes)
        });
        drop(file);
        // This private inode's temporary link is owned only by this operation. A failure to
        // remove it is reported even if the complete public link was already published.
        let cleaned = staging_guard.clean();
        result.map(|bytes|(bytes,cleaned.err().map(|_|"The completed file was saved, but its private staging link could not be removed; check hidden .nodecraft-results files in the chosen folder".into())))
    }
    pub(super) fn open(root: &'a File, root_path: &'a Path, remainder: &'a Path) -> Result<Self, Error> {
        let parent = relative(root, remainder)?;
        Ok(Self { root, root_path, remainder, parent })
    }

    fn verify(&self) -> Result<(), Error> {
        let root_now = open_root(self.root_path)?;
        let granted = fs::fstat(self.root).map_err(error)?;
        let live = fs::fstat(root_now.as_ref()).map_err(error)?;
        if granted.st_dev != live.st_dev || granted.st_ino != live.st_ino {
            return Err(Error::new(ErrorKind::InvalidInput, CHANGED));
        }
        let reachable = relative(self.root, self.remainder)?;
        let expected = fs::fstat(&self.parent).map_err(error)?;
        let actual = fs::fstat(&reachable).map_err(error)?;
        if expected.st_dev != actual.st_dev || expected.st_ino != actual.st_ino {
            return Err(Error::new(ErrorKind::InvalidInput, CHANGED));
        }
        Ok(())
    }

    pub(crate) fn occupied(&self, name: &str) -> Result<bool, Error> {
        self.verify()?;
        match fs::statat(&self.parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(true),
            Err(rustix::io::Errno::NOENT) => Ok(false),
            Err(e) => Err(error(e)),
        }
    }
    pub(super) fn taken(&self, name: &str) -> Result<bool, Error> {
        self.verify()?;
        match fs::statat(&self.parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(meta) if fs::FileType::from_raw_mode(meta.st_mode).is_symlink() => Err(Error::new(ErrorKind::InvalidInput, LINK)),
            Ok(_) => Ok(true),
            Err(rustix::io::Errno::NOENT) => Ok(false),
            Err(err) => Err(error(err)),
        }
    }

    /// Exclusive final creation for new names, staged rename within the pinned parent for
    /// overwrite. No path is ever re-opened by its spelling to write the contents.
    ///
    /// An image's recipe goes into the file, or into one beside it under the same rules. That
    /// second file only ever replaces another recipe, and failing to write it is reported
    /// without undoing the image. When no new one took its place, the recipe of the image that was
    /// replaced goes too: it describes a picture that is gone. When none was, it stays.
    pub(super) fn write(
        &self,
        assets: &AssetStore,
        asset: &AssetRef,
        recipe: Option<&ExportRecipe>,
        name: &str,
        overwrite: bool,
        wait: &crate::export::Wait<'_>,
    ) -> Result<(u64, Option<RecipeOutcome>, Option<OldRecipe>), Error> {
        let replaced = overwrite && self.taken(name).unwrap_or(false);
        // Before the file is made: a cancel ends the wait, and a file that was begun is finished.
        let lease = wait.read(|| assets.open_verified(asset, &Default::default(), &Default::default()))?;
        let mut copied = store::Copied::Done(None);
        let bytes = self.write_file(
            name,
            overwrite,
            || {},
            |file| {
                let (bytes, done) = crate::export::copy_asset_to(&lease, asset, recipe, file)?;
                copied = done;
                Ok(bytes)
            },
        )?;
        let outcome = match copied {
            store::Copied::Done(outcome) => outcome,
            store::Copied::Beside(text) => Some(self.beside(name, text, replaced)),
        };
        let own = matches!(outcome, Some(RecipeOutcome::Sidecar { .. }));
        let old = if own { None } else { self.clear_old(&store::sidecar_name(name), replaced) };
        Ok((bytes, outcome, old))
    }

    fn beside(&self, name: &str, text: &str, replaced: bool) -> RecipeOutcome {
        let file = store::sidecar_name(name);
        if self.holds(&file, text) {
            return RecipeOutcome::Sidecar { file };
        }
        let replace = replaced && self.read_small(&file, crate::recipe::MAX_BYTES).is_some_and(|bytes| store::replaceable(&bytes));
        let written = self.write_named(
            &file,
            MAX_NAME_BYTES.saturating_add(crate::recipe::SIDECAR.len()),
            replace,
            || {},
            |out| {
                std::io::Write::write_all(out, text.as_bytes()).map_err(|err| crate::export::io_error(err.kind()))?;
                Ok(text.len() as u64)
            },
        );
        match written {
            Ok(_) => RecipeOutcome::Sidecar { file },
            Err(error) => store::not_saved(&error),
        }
    }

    /// Whether the file `name` already holds exactly this recipe, so there is nothing to write.
    pub(crate) fn holds(&self, name: &str, text: &str) -> bool {
        self.read_small(name, crate::recipe::MAX_BYTES).is_some_and(|bytes| bytes == text.as_bytes())
    }

    /// Removes `name` when it is a recipe and its image was `replaced`. Whatever else is there, a
    /// link too, stays.
    pub(crate) fn clear_old(&self, name: &str, replaced: bool) -> Option<OldRecipe> {
        self.read_small(name, crate::recipe::MAX_BYTES).filter(|bytes| store::replaceable(bytes))?;
        if !replaced {
            return Some(OldRecipe::Left);
        }
        let removed = self.verify().and_then(|()| fs::unlinkat(&self.parent, name, AtFlags::empty()).map_err(error));
        Some(if removed.is_ok() { OldRecipe::Removed } else { OldRecipe::Kept })
    }

    /// A regular file's bytes, when it has at most `cap` of them. Links aren't followed.
    fn read_small(&self, name: &str, cap: usize) -> Option<Vec<u8>> {
        use std::io::Read;
        let fd = fs::openat(&self.parent, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()).ok()?;
        let file = File::from(fd);
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(cap as u64 + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() <= cap).then_some(bytes)
    }

    #[cfg(test)]
    pub(super) fn write_with_hook(
        &self,
        assets: &AssetStore,
        asset: &AssetRef,
        name: &str,
        overwrite: bool,
        before_publish: impl FnOnce(),
    ) -> Result<u64, Error> {
        let lease = assets.open_verified(asset, &Default::default(), &Default::default())?;
        self.write_file(name, overwrite, before_publish, |file| crate::export::copy_asset_to(&lease, asset, None, file).map(|(bytes, _)| bytes))
    }

    fn write_file(&self, name: &str, overwrite: bool, before_publish: impl FnOnce(), fill: impl FnOnce(&mut File) -> Result<u64, Error>) -> Result<u64, Error> {
        self.write_named(name, MAX_NAME_BYTES, overwrite, before_publish, fill)
    }

    /// [`Self::write_file`] for a name of at most `longest` bytes.
    fn write_named(
        &self,
        name: &str,
        longest: usize,
        overwrite: bool,
        before_publish: impl FnOnce(),
        fill: impl FnOnce(&mut File) -> Result<u64, Error>,
    ) -> Result<u64, Error> {
        self.verify()?;
        if name.is_empty() || name.len() > longest || name.contains(['/', '\\', '\0']) || name.contains("..") {
            return Err(Error::new(ErrorKind::InvalidInput, "the export file name is invalid"));
        }
        if overwrite {
            // The replacement keeps the existing file's permission bits, as the single-file writer does.
            let existing = match fs::statat(&self.parent, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(meta) if fs::FileType::from_raw_mode(meta.st_mode).is_symlink() => return Err(Error::new(ErrorKind::InvalidInput, LINK)),
                Ok(meta) => Some(Mode::from_raw_mode(meta.st_mode & 0o777)),
                Err(rustix::io::Errno::NOENT) => None,
                Err(err) => return Err(error(err)),
            };
            // A random, exclusively-created staging name cannot alias an existing user file.
            let mut nonce = [0_u8; 16];
            getrandom::fill(&mut nonce).map_err(|_| Error::new(ErrorKind::Internal, "could not generate an export staging name"))?;
            let staging = format!(".nodecraft-export-{}", hex_name(&nonce));
            let fd =
                fs::openat(&self.parent, staging.as_str(), OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, PUBLIC_MODE)
                    .map_err(error)?;
            let mut file = File::from(fd);
            let kept = existing.map_or(Ok(()), |mode| fs::fchmod(&file, mode).map_err(error));
            let result = kept.and_then(|()| fill(&mut file));
            let result = result.and_then(|bytes| {
                file.sync_all().map_err(|err| crate::export::io_error(err.kind()))?;
                before_publish();
                self.verify()?;
                // renameat replaces a symlink *itself* (never its target). Still refuse links
                // here so the person's existing link is not silently destroyed.
                // `taken` refuses a link, including a dangling one; renameat itself never
                // follows a link swapped in after that lookup (it replaces the link inode).
                let _ = self.taken(name)?;
                fs::renameat(&self.parent, staging.as_str(), &self.parent, name).map_err(error)?;
                Ok(bytes)
            });
            drop(file);
            if result.is_err() {
                let _ = fs::unlinkat(&self.parent, staging.as_str(), AtFlags::empty());
            }
            result
        } else {
            // Never silently use a path-based fallback when link/rename primitives are missing.
            // An exclusive final descriptor rules out dangling and existing symlinks as targets.
            let fd = fs::openat(&self.parent, name, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, PUBLIC_MODE)
                .map_err(error)?;
            let mut file = File::from(fd);
            let result = fill(&mut file).and_then(|bytes| {
                file.sync_all().map_err(|err| crate::export::io_error(err.kind()))?;
                before_publish();
                self.verify()?;
                Ok(bytes)
            });
            if result.is_err() {
                // Only unlink the inode we created, never a concurrent process's replacement.
                if let (Ok(created), Ok(current)) = (fs::fstat(&file), fs::statat(&self.parent, name, AtFlags::SYMLINK_NOFOLLOW))
                    && created.st_dev == current.st_dev
                    && created.st_ino == current.st_ino
                {
                    let _ = fs::unlinkat(&self.parent, name, AtFlags::empty());
                }
            }
            result
        }
    }
}

fn hex_name(bytes: &[u8; 16]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(32);
    for byte in bytes {
        let _ = write!(result, "{byte:02x}");
    }
    result
}
