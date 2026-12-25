//! The media a run works on, kept by the run itself (#1264). The open project's media go when another
//! project takes its place, or the same one is opened again, and a run goes on meanwhile: what its next
//! steps read, and what its cards' results name, has to be there all the same. So a run has the project's
//! media as they were when it began, and takes in what its steps make. Its own project gets those as well
//! while it is open; another one gets none of them.
//!
//! What is held here is shared with the project, not copied.
use super::{Active, assets};
use crate::Session;
use crate::action_exec::LocalActions;
use nodecraft_format::AssetStore;
use nodecraft_format::asset_source::{AssetRange, MemorySource, StreamMetrics, TransferCancel};
use nodecraft_graph::Generation;
use nodecraft_nodes::JobSpec;
use nodecraft_types::{ProjectId, Value};
use std::sync::Arc;

/// Why a result of a run whose project isn't open is held.
pub(super) const CLOSED: &str = "it finished while its project was closed";

pub(super) struct RunFiles {
    project: ProjectId,
    store: AssetStore,
}

impl RunFiles {
    /// Those of a run that begins with `session`'s project.
    pub(super) fn of(session: &Session) -> Self {
        Self { project: session.document().id(), store: session.assets().clone() }
    }

    pub(super) fn store(&self) -> &AssetStore {
        &self.store
    }

    /// Whether the project the run works for is the open one.
    pub(super) fn is_open(&self, session: &Session) -> bool {
        session.document().id() == self.project
    }

    /// Takes in what a model made; its outputs.
    pub(super) fn keep(&mut self, session: &mut Session, prepared: assets::Prepared) -> Result<Vec<(String, Value)>, String> {
        let outputs = prepared.adopt(&mut self.store)?;
        self.share(session, outputs.iter().map(|(_, value)| value))?;
        Ok(outputs)
    }

    /// Takes in what the run's actions staged: images and rendered videos. They stay staged, because a
    /// later action of the run may read them.
    pub(super) fn keep_staged(&mut self, actions: &LocalActions, seals: &assets::LocalSeals) -> Result<(), String> {
        for (hash, bytes) in actions.staged().iter() {
            if self.store.contains(hash) || seals.adopt(&mut self.store, hash) {
                continue;
            }
            if self.store.insert(bytes).map_err(|e| e.message)? != *hash {
                return Err("an action's image changed while it was imported".into());
            }
        }
        for (hash, bytes) in actions.staged_videos() {
            if self.store.contains(&hash) || seals.adopt(&mut self.store, &hash) {
                continue;
            }
            // Over the resident limit they stream in.
            let imported = if bytes.len() <= nodecraft_format::MAX_ASSET_BYTES {
                self.store.insert(&bytes)
            } else {
                let length = u64::try_from(bytes.len()).map_err(|_| "a rendered video's extent is out of range")?;
                AssetRange::new(Arc::new(MemorySource::new(bytes)), 0, length)
                    .and_then(|range| self.store.import_stream(&range, &TransferCancel::default(), &StreamMetrics::default()))
            };
            if imported.map_err(|e| e.message)? != hash {
                return Err("a rendered video changed while it was imported".into());
            }
        }
        Ok(())
    }

    /// Gives the run's project the media `values` name, if it is open.
    pub(super) fn share<'a>(&self, session: &mut Session, values: impl IntoIterator<Item = &'a Value>) -> Result<(), String> {
        if !self.is_open(session) {
            return Ok(());
        }
        session.take_run_media(&self.store, &nodecraft_format::assets_in_values(values)).map_err(|e| e.message)
    }

    /// Readies the open project for `result`: what an earlier step or batch item made may have come in
    /// before the project was opened again. `Err` says why it can't be recorded.
    pub(super) fn admit(&self, session: &mut Session, result: &Generation) -> Result<(), String> {
        if !self.is_open(session) {
            return Err(CLOSED.into());
        }
        self.share(session, &result.outputs).map_err(|reason| format!("the result could not be saved: {reason}"))
    }
}

/// A plugin's result is recorded only while the grant it ran under stands (#173).
pub(super) fn check_grant(active: &Active, job: nodecraft_exec::scheduler::JobId) -> Result<(), String> {
    if let Some(JobSpec::Action { action, .. }) = active.run.work(job)
        && crate::plugin_runtime::is_plugin(action)
        && !active.plugins.as_ref().and_then(|p| p.get(action)).is_some_and(|a| !a.is_revoked())
    {
        return Err("this plugin's grant was revoked; its result was dropped".into());
    }
    Ok(())
}
