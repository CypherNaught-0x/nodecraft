//! Has the recovery journal replaced by one checkpoint when the person has paused for a moment
//! ([`Session::compact_recovery`]), so a long session without a save doesn't leave a crash
//! thousands of edits to replay.
//!
//! [`Session::compact_recovery`]: nodecraft_engine::Session::compact_recovery
use super::NodeCraftApp;
use std::time::Duration;

/// How long nothing has to have changed.
const PAUSE: f64 = 20.0;

/// Since when the document is as it is.
#[derive(Default)]
pub(super) struct Upkeep {
    revision: u64,
    since: f64,
}

impl NodeCraftApp {
    /// Every frame.
    pub(super) fn journal_upkeep(&mut self, ctx: &egui::Context) {
        let (now, busy) = ctx.input(|i| (i.time, i.pointer.any_down()));
        let revision = self.session.revision();
        if revision != self.upkeep.revision || busy || !now.is_finite() || now < self.upkeep.since {
            self.upkeep = Upkeep { revision, since: if now.is_finite() { now } else { 0.0 } };
        }
        if self.session.compacting_recovery() {
            // `poll_file` takes it in, with a frame of ours or of anything else.
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if !self.session.recovery_wants_checkpoint() {
            return;
        }
        let left = PAUSE - (now - self.upkeep.since);
        if left > 0.0 {
            ctx.request_repaint_after(Duration::try_from_secs_f64(left).unwrap_or_default());
            return;
        }
        match self.session.compact_recovery() {
            Ok(true) => ctx.request_repaint_after(Duration::from_millis(100)),
            Ok(false) => self.upkeep.since = now,
            // The journal is as it was, and every edit is still in it.
            Err(error) => log::warn!("recovery: the journal wasn't shortened: {}", error.message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::storage::{self, StorageSetup};
    use egui_kittest::Harness;
    use serde_json::json;

    #[test]
    fn a_pause_after_many_edits_shortens_the_journal_and_a_crash_still_offers_them_all() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("recovery");
        let setup = StorageSetup { recovery: journal.clone(), locks: None, open: None };
        let app = NodeCraftApp::with_services_and_storage(Default::default(), setup).unwrap();
        let mut h = Harness::builder().with_size(egui::vec2(900.0, 600.0)).with_step_dt(1.0).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        h.run_steps(2);
        let canvas = h.state().canvas;
        let id = nodecraft_types::NodeId::from_bytes([3; 16]);
        h.state_mut().session.dispatch("node.create", &json!({"canvas": canvas, "id": id, "kind": "source.text", "pos": {"x": -1, "y": 0}})).unwrap();
        for x in 0..1000 {
            h.state_mut().session.dispatch("node.move", &json!({"canvas": canvas, "id": id, "pos": {"x": x, "y": 0}})).unwrap();
        }
        let long = std::fs::metadata(&journal).unwrap().len();
        h.run_steps(10);
        assert_eq!(std::fs::metadata(&journal).unwrap().len(), long, "not while someone may still be working");
        h.run_steps(15);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while h.state().session.compacting_recovery() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
            h.step();
        }
        assert!(std::fs::metadata(&journal).unwrap().len() < long / 5, "a checkpoint of a project with one card");
        assert!(h.state().session.file_status().dirty && h.state().notice.is_none(), "nobody is told, and the project is as unsaved as it was");
        let expected = h.state().session.document().clone();
        drop(h);
        let offer = crate::app::recovery::RecoveryOffer::read(journal.clone());
        let found = offer.found.as_ref().unwrap();
        assert_eq!((found.changes, &found.snapshot.project), (1001, &expected));
        drop(offer);
        let (_, _, kept, _) = NodeCraftApp::storage_session(StorageSetup { recovery: journal.clone(), locks: None, open: None }).unwrap();
        assert_eq!(storage::kept_journals(&journal), [kept.unwrap()], "the next launch keeps it to offer");
    }
}
