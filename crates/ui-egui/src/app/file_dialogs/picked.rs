//! A project among the files that were picked for the canvas ([`crate::app::first_start`]): it is opened as
//! one from the recent projects is, and the same things refuse it.
use super::*;

impl NodeCraftApp {
    /// Opens the project at `path`, asking about unsaved changes first; whether that is settled. While
    /// something else has the window (a press, a menu, a save), it isn't: ask again later.
    pub(in crate::app) fn open_picked(&mut self, path: &Path, ctx: &egui::Context) -> bool {
        if self.files.pending.is_some() {
            self.notice = self.notices.warning("Another project is being saved or opened. Choose the file again once that is done.");
            return true;
        }
        if self.file_busy(ctx) {
            return false;
        }
        if let Some(message) = self.file_unavailable_message() {
            self.notice = self.notices.error(message);
        } else if self.editors.values().any(EditorState::has_uncommitted) || self.bulk.has_uncommitted() || self.sheet_drafts_pending() {
            self.notice = self.notices.warning("Finish or discard the current field edits before opening a project.");
        } else if self.shaders_applied() && self.commit_mesh_views(ctx, true) {
            self.files.own_frame(ctx);
            self.notice = None;
            self.choose_open(path.to_path_buf(), Stamp::capture(self));
        }
        ctx.request_repaint();
        true
    }
}
