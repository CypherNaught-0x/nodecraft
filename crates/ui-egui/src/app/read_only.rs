//! Says that the open project can't be saved over, why, and what to do about it: once when it opens,
//! and in the project bar and its menu for as long as it is so.
use super::notices::NoticeKind;
use super::*;
use nodecraft_engine::session::DocumentLineage;
use nodecraft_format::{ReadOnlyReason, StorageLocation};

/// The project that was last said to be read-only.
pub(super) struct Told {
    project: DocumentLineage,
    location: Option<StorageLocation>,
    reason: ReadOnlyReason,
}

impl NodeCraftApp {
    /// Why the project in this window is read-only, and what to do; `None` when it isn't.
    pub(super) fn read_only_words(&self) -> Option<String> {
        self.session.file_status().read_only_reason.map(words)
    }

    /// Tells it when a project becomes read-only, whoever opened or saved it, and takes that back when
    /// another project, or a file that can be written, takes its place.
    pub(super) fn tell_read_only(&mut self) {
        let status = self.session.file_status();
        let still = self.read_only.as_ref().is_some_and(|told| {
            Some(told.reason) == status.read_only_reason && told.location == status.location && self.session.is_current_document(&told.project)
        });
        if still || (self.read_only.is_none() && status.read_only_reason.is_none()) {
            return;
        }
        self.notices.withdraw_read_only(&mut self.notice);
        self.read_only = status.read_only_reason.map(|reason| Told { project: self.session.document_lineage(), location: status.location, reason });
        if let Some(reason) = status.read_only_reason {
            // What somebody chose, or a disk is like, needs no answer. The rest stays until it is read.
            self.notice = self.notices.read_only(NoticeKind::Warning, words(reason), !reason.expected());
        }
    }
}

fn words(reason: ReadOnlyReason) -> String {
    format!("This project is read-only. {}", reason.message())
}
