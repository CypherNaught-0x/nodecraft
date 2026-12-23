//! Keeping the recovery journal short in a long session (documents-i0). Every edit adds a frame to
//! it, and until a save nothing took any away: a day of work without saving left thousands to
//! replay after a crash, and media that were deleted long ago. While nothing else happens the host
//! has the frames replaced by one checkpoint of the document as it is.
//!
//! It is housekeeping, so it never holds anything up: it runs on the save runner, the project file
//! isn't written, the project stays as unsaved as it was, and whatever needs the storage or changes
//! the document stops it first. The journal is replaced in one step or not at all.
use super::Session;
use nodecraft_types::Error;

impl Session {
    /// Whether the journal has grown enough for [`Self::compact_recovery`]. Cheap enough to ask
    /// every frame.
    pub fn recovery_wants_checkpoint(&self) -> bool {
        self.pending.is_none()
            && self.not_held().is_ok()
            && !self.runs_in_progress()
            && self.persistence.as_ref().is_some_and(crate::persistence::Persistence::wants_compaction)
    }
    /// Replaces the journal's frames with a checkpoint, if [`Self::recovery_wants_checkpoint`]:
    /// for a host to call when the person has paused. Whether one was started (on the save
    /// runner; [`Self::poll_file`] takes it in) or made (a host without threads). An error leaves
    /// the journal as it was, and it isn't wanted again until more edits have come.
    pub fn compact_recovery(&mut self) -> Result<bool, Error> {
        if !self.recovery_wants_checkpoint() {
            return Ok(false);
        }
        let retained = self.retained_assets()?;
        let Some(persistence) = self.persistence.as_mut() else { return Ok(false) };
        persistence.compact(&self.document, &self.assets, &retained, self.save_runner.as_deref())
    }
    /// Whether a checkpoint is being written on the save runner.
    pub fn compacting_recovery(&self) -> bool {
        self.persistence.as_ref().is_some_and(crate::persistence::Persistence::compacting)
    }
    pub(super) fn stop_compacting(&mut self) {
        if let Some(persistence) = &mut self.persistence {
            persistence.stop_compacting();
        }
    }
}
