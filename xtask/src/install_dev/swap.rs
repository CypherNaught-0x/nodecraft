//! Putting what was staged in place, or taking an install away, so that a failure leaves what was
//! there before. Everything is staged and set aside beside where it goes, so each step is a rename on
//! one volume.
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

// Not the names of the release's own updater (`.NodeCraft-update-…`), which removes what has those.
const NEW: &str = ".nodecraft-dev-new-";
const OLD: &str = ".nodecraft-dev-old-";
const GONE: &str = ".nodecraft-dev-gone-";

fn beside(dest: &Path, prefix: &str) -> PathBuf {
    let mut name = std::ffi::OsString::from(prefix);
    name.push(dest.file_name().unwrap_or_default());
    dest.with_file_name(name)
}

/// Where the new copy of `dest` is made.
pub fn staged(dest: &Path) -> PathBuf {
    beside(dest, NEW)
}

/// Where the old copy of `dest` waits until the new one is in.
pub fn aside(dest: &Path) -> PathBuf {
    beside(dest, OLD)
}

/// Where an uninstalled `dest` waits to be deleted. Nothing is brought back from here.
pub fn gone(dest: &Path) -> PathBuf {
    beside(dest, GONE)
}

/// Whether anything is at `path`, a dangling link included.
pub fn exists(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(false),
        Err(e) => Err(format!("look at {}: {e}", path.display())),
    }
}

/// Removes a file, link or folder; what isn't there is as good. Links aren't followed.
pub fn remove(path: &Path) -> Result<(), String> {
    let folder = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta.is_dir(),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(()),
        Err(e) => return Err(format!("look at {}: {e}", path.display())),
    };
    let removed = if folder { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
    removed.map_err(|e| format!("remove {}: {e}", path.display()))
}

fn rename(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to).map_err(|e| format!("move {} to {}: {e}", from.display(), to.display()))
}

/// Clears away what a run that was killed left: an old copy goes back where nothing took its place,
/// unless an uninstall had set every item aside. That one is finished instead, as what it began to
/// delete can't be made whole again.
pub fn recover(dests: &[PathBuf]) -> Result<(), String> {
    let mut uninstalled = false;
    for dest in dests {
        uninstalled |= exists(&gone(dest))?;
    }
    for dest in dests {
        if !uninstalled && exists(&aside(dest))? && !exists(dest)? {
            rename(&aside(dest), dest)?;
        }
        remove(&aside(dest))?;
        remove(&staged(dest))?;
    }
    // Last, as these say that the rest was to go.
    dests.iter().try_for_each(|dest| remove(&gone(dest)))
}

/// Removes the staged copies when dropped, whatever happened. Those that were put in place are gone
/// from there already.
pub struct Staging<'a>(pub &'a [PathBuf]);

impl Drop for Staging<'_> {
    fn drop(&mut self) {
        for dest in self.0 {
            if let Err(error) = remove(&staged(dest)) {
                eprintln!("warning: {error}");
            }
        }
    }
}

/// What was done to one destination.
struct Step<'a> {
    dest: &'a Path,
    set_aside: bool,
    placed: bool,
    gone: bool,
}

/// Sets every destination's old copy aside and, unless this is an uninstall, puts the staged one in.
/// If anything fails, all of them are put back. What is left to clean up afterwards is a warning.
pub fn swap(dests: &[PathBuf], uninstall: bool) -> Result<Vec<String>, String> {
    let mut steps: Vec<Step<'_>> = Vec::new();
    for dest in dests {
        let mut step = Step { dest, set_aside: false, placed: false, gone: false };
        let done = (|| {
            if exists(dest)? {
                rename(dest, &aside(dest))?;
                step.set_aside = true;
            }
            if !uninstall {
                rename(&staged(dest), dest)?;
                step.placed = true;
            }
            Ok(())
        })();
        steps.push(step);
        if let Err(error) = done {
            return Err(put_back(&steps, error));
        }
    }
    if !uninstall {
        return Ok(dests.iter().filter_map(|dest| remove(&aside(dest)).err()).collect());
    }
    // From the first of these renames on, `recover` finishes the uninstall; deleting starts after the last.
    let mut failed = None;
    for step in steps.iter_mut().filter(|step| step.set_aside) {
        match rename(&aside(step.dest), &gone(step.dest)) {
            Ok(()) => step.gone = true,
            Err(error) => {
                failed = Some(error);
                break;
            }
        }
    }
    if let Some(error) = failed {
        return Err(put_back(&steps, error));
    }
    Ok(dests.iter().filter_map(|dest| remove(&gone(dest)).err()).collect())
}

fn put_back(steps: &[Step<'_>], mut error: String) -> String {
    let mut whole = true;
    // All of these first: while one is left, `recover` would finish the uninstall.
    for step in steps.iter().filter(|step| step.gone) {
        if let Err(why) = rename(&gone(step.dest), &aside(step.dest)) {
            whole = false;
            error.push_str(&format!("\nand it couldn't be put back: {why}"));
        }
    }
    for step in steps.iter().rev() {
        let undone = (|| {
            if step.placed {
                rename(step.dest, &staged(step.dest))?;
            }
            if step.set_aside {
                rename(&aside(step.dest), step.dest)?;
            }
            Ok::<_, String>(())
        })();
        if let Err(why) = undone {
            whole = false;
            error.push_str(&format!("\nand it couldn't be put back: {why}"));
        }
    }
    if whole {
        error.push_str("\nnothing was changed");
    }
    error
}
