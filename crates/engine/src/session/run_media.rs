//! Media a run needs that nothing in the document refers to. What a Technique's step made is
//! recorded only with the last of its steps, and a card may have been deleted, its undo steps
//! trimmed as well, while a step still reads what it had. The project's media is let go of by
//! what the document and its history refer to, so whatever lets go of some keeps all of it while
//! a run is going (#1256), and the run host lets go of the rest after the last one.
//!
//! None of it reaches the project's file: an archive holds what the document refers to.
use super::{Session, guard};
use nodecraft_format::AssetStore;
use nodecraft_types::{Blake3, Error};
use std::{collections::BTreeSet, sync::Arc};

impl Session {
    /// What a save leaves in the session.
    pub(super) fn kept_by_save(&self) -> Result<BTreeSet<Blake3>, Error> {
        let mut kept = self.retained_assets()?;
        if self.runs_in_progress() {
            kept.extend(self.assets.hashes().copied());
        }
        Ok(kept)
    }

    /// Takes over what the project lacks of `hashes`, which a run holds in `files`, its own store.
    /// Like an import, it changes no document.
    pub(crate) fn take_run_media(&mut self, files: &AssetStore, hashes: &BTreeSet<Blake3>) -> Result<(), Error> {
        let lacks = |hash: &&Blake3| !self.assets.contains(hash) && files.contains(hash);
        if !hashes.iter().any(|hash| lacks(&hash)) {
            return Ok(());
        }
        self.settle_for_edit()?;
        guard(|| {
            let next = self.execution.next()?;
            let mut assets = self.assets.clone();
            for hash in hashes {
                assets.take_over(files, hash)?;
            }
            self.assets = assets;
            self.admission_identity = Arc::new(());
            self.execution.advance(next);
            Ok(())
        })
    }

    /// Lets go of the media that was kept only because a run was going, once none is. Cheap
    /// enough to ask after every pump.
    pub(crate) fn let_go_of_run_media(&mut self) {
        // A save still writing publishes what it was started with; the next pump comes after it.
        if !self.run_media || self.runs_in_progress() || self.pending.is_some() {
            return;
        }
        self.run_media = false;
        // One that fails keeps too much until the next save.
        let _ = self.retain_rooted(|_| Ok(()));
    }
}
