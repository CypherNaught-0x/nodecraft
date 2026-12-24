//! Named versions (`version.*`): keeping one adds its state as an asset in the edit that lists
//! it, restoring one is an ordinary edit, and opening one replaces the document as a recovery does.
use super::*;
use crate::persistence::CopyFrom;
use crate::version_cmds::{self, Keep, Request};
use nodecraft_format::asset_source::{AssetRange, MemorySource, StreamMetrics, TransferCancel};
use nodecraft_types::VersionId;
use serde_json::json;
use std::task::Poll;

/// The edit a request makes, and the state it adds to the project's assets.
pub(super) struct VersionEdit {
    pub(super) changes: Changeset,
    state: Option<Vec<u8>>,
    result: Value,
}

impl Session {
    pub(super) fn version_request(&mut self, command: &'static str, request: Request) -> Result<Value, Error> {
        match request {
            Request::Compare { version, with } => guard(|| version_cmds::compared(&self.context(Phase::Dispatch), &version, with.as_deref())),
            Request::Open { version, discard_dirty, background } => {
                let project = guard(|| nodecraft_format::versions::read(&version, &self.assets))?;
                let mut assets = self.assets.clone();
                assets.retain(&version.media);
                self.open_copy(command, CopyFrom::Snapshot(Box::new(Snapshot { project, assets, epoch: 0 })), discard_dirty, background)
            }
            request => {
                let prepared = guard(|| {
                    let VersionEdit { changes, state, result } = self.version_edit(request)?;
                    let effect = Effect::Edit { changes, result, gesture: None };
                    let Some(state) = state else { return self.prepare(effect) };
                    let length = u64::try_from(state.len()).map_err(|_| invalid("the version is too large"))?;
                    let range = AssetRange::new(Arc::new(MemorySource::new(Arc::from(state))), 0, length)?;
                    let batch = self.prepare_imports(&[range], &TransferCancel::default(), &StreamMetrics::default())?;
                    self.prepare_imported_edit(effect, batch)
                })?;
                // The file must still take the project: a version it has no room for is no safety.
                guard(|| nodecraft_format::validate_current_project(&prepared.document))
                    .map_err(|_| Error::new(ErrorKind::Conflict, "the project file has no room for this version; delete an older version first"))?;
                self.commit_prepared(prepared, command)
            }
        }
    }

    pub(super) fn version_edit(&self, request: Request) -> Result<VersionEdit, Error> {
        match request {
            Request::Keep(keep) => {
                let Keep { version, state } = *keep;
                let result = version_cmds::summary(&version);
                Ok(VersionEdit { changes: Changeset::new(vec![Change::PutVersion { version }]), state: Some(state), result })
            }
            Request::Restore { version, keep } => {
                let target = nodecraft_format::versions::read(&version, &self.assets)?;
                let current = nodecraft_format::versions::capture(&self.document)?;
                let state = nodecraft_types::Blake3::from_bytes(*blake3::hash(&current.state).as_bytes());
                if state == version.state {
                    return Err(Error::new(ErrorKind::Conflict, "the project is already as this version kept it"));
                }
                // A version that already holds what is here now is its safety copy.
                let held = self.document.versions().values().any(|kept| kept.state == state);
                let kept = match keep.filter(|_| !held) {
                    Some(at) => {
                        let id = self.version_id(&version.id, &state, at);
                        Some(version_cmds::keep(&self.document, id, version_cmds::before_restoring(&version), String::new(), at)?)
                    }
                    None => None,
                };
                let live = self.resources.get::<crate::canvas_cmds::SharedLive>().is_some();
                let (changes, private) = version_cmds::restoring(&self.document, target, kept.as_ref().map(|kept| &kept.version), live)?;
                // More than the undo history holds of one step: the copy can still be opened.
                changes.validate_replay_budget(MAX_HISTORY_BYTES.saturating_sub(12)).map_err(|_| version_cmds::too_different())?;
                let result = json!({"restored": version.id, "kept": kept.as_ref().map(|kept| kept.version.id), "private": private});
                Ok(VersionEdit { changes, state: kept.map(|kept| kept.state), result })
            }
            Request::Compare { .. } | Request::Open { .. } => Err(invalid("this version request is not an edit")),
        }
    }

    /// An id for a version nobody named an id for: what it holds and when, and no other's here.
    fn version_id(&self, of: &VersionId, state: &nodecraft_types::Blake3, at: u64) -> VersionId {
        let mut salt = 0u64;
        loop {
            let mut hasher = blake3::Hasher::new_derive_key("nodecraft 2026-12-22 kept before restoring");
            hasher.update(of.as_bytes());
            hasher.update(state.as_bytes());
            hasher.update(&at.to_le_bytes());
            hasher.update(&salt.to_le_bytes());
            let mut bytes = [0; 16];
            hasher.finalize_xof().fill(&mut bytes);
            let id = VersionId::from_bytes(bytes);
            if !self.document.versions().contains_key(&id) {
                return id;
            }
            salt = salt.saturating_add(1);
        }
    }

    /// `file.versions` and the commands beside it: what the host kept of the project's file.
    pub(super) fn earlier_save_request(&mut self, command: &'static str, request: crate::earlier_save_cmds::Request) -> Result<Value, Error> {
        use crate::earlier_save_cmds::Request as Earlier;
        if let Earlier::Open { location, id, discard_dirty, background } = request {
            return self.open_copy(command, CopyFrom::EarlierSave { location, id }, discard_dirty, background);
        }
        let storage = self.persistence.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "project storage is not configured"))?;
        storage.with_storage(|storage| match request {
            Earlier::Forget { location } => Ok(json!({"deleted": storage.forget_earlier_saves(&location)?})),
            Earlier::List { location } | Earlier::Open { location, .. } => Ok(crate::earlier_save_cmds::summary(&storage.earlier_saves(&location)?)),
        })
    }

    /// Host boundary for "save, then open an earlier save": keeps `id`, one of the open file's
    /// earlier saves (`file.versions`), through the next save, which could otherwise let it go to make
    /// room. `file.restore_version` finds it afterwards even if that save went to another file.
    pub fn hold_earlier_save(&mut self, id: &str) -> Result<(), Error> {
        let location =
            self.file_status().location.ok_or_else(|| Error::new(ErrorKind::NotFound, "this project has no file yet, so it has no earlier saves"))?;
        let storage = self.persistence.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "project storage is not configured"))?;
        storage.with_storage(|storage| storage.hold_earlier_save(&location, id))
    }

    /// `recovery.*`: the unsaved work the host kept from sessions that ended uncleanly.
    pub(super) fn kept_copy_request(&mut self, command: &'static str, request: crate::recovery_cmds::Request) -> Result<Value, Error> {
        use crate::recovery_cmds::Request as Kept;
        if let Kept::Open { id, discard_dirty, background } = request {
            return self.open_copy(command, CopyFrom::KeptCopy { id }, discard_dirty, background);
        }
        let storage = self.persistence.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "project storage is not configured"))?;
        storage.with_storage(|storage| match request {
            Kept::Delete { id } => storage.delete_kept_copy(&id).map(|()| json!({"deleted": true})),
            Kept::List | Kept::Open { .. } => Ok(crate::recovery_cmds::summary(&storage.kept_copies()?)),
        })
    }

    /// `backup.inspect` and `backup.restore`.
    pub(super) fn backup_request(&mut self, request: crate::backup::Request) -> Result<Value, Error> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = request;
            Err(Error::new(ErrorKind::Unsupported, "reading a backup needs the desktop app"))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::backup::{Request, files};
            match request {
                Request::Inspect { path, passphrase } => super::guard(|| files::inspect(&path, passphrase.as_ref())),
                Request::Restore { restore, background: true } => Ok(json!({"pending": self.exports.start_restore(*restore)?})),
                Request::Restore { restore, background: false } => {
                    let restored = super::guard(|| files::restore(&restore, &crate::export_job::Control::new(0)));
                    self.reread_libraries();
                    restored
                }
            }
        }
    }

    /// Reads the person's libraries again, after something other than their own commands changed
    /// them: `backup.restore` in the background, or another program.
    pub fn reread_libraries(&mut self) {
        for (service, list) in [(crate::library::LIBRARY_SERVICE, json!({"op": "list"})), (crate::shader_library::SHADERS_SERVICE, json!({"op": "list"}))] {
            // A host without that library has none to read again.
            let _ = self.services.invoke(service, &list);
        }
        if let Some(shelf) = self.resources.get::<crate::element_library::ElementShelf>().cloned() {
            let _ = crate::element_library::handle(&shelf, &self.assets, crate::element_library::Request::List);
        }
        if let Some(shelf) = self.resources.get::<crate::asset_library::AssetShelf>().cloned() {
            let list = crate::asset_library::Request::List { offset: 0, limit: 1, kind: None, query: None };
            let _ = crate::asset_library::handle(&shelf, &self.assets, list);
        }
    }

    /// Replaces the document with a copy of a kept state of a project, untitled and unsaved, as
    /// opening a file replaces it: refused over unsaved changes unless told to discard them, and
    /// with `background` it runs on the save runner until [`Self::poll_file`] says it opened.
    pub(super) fn open_copy(&mut self, command: &'static str, from: CopyFrom, discard_dirty: bool, background: bool) -> Result<Value, Error> {
        if self.file_status().dirty && !discard_dirty {
            return Err(Error::new(ErrorKind::Conflict, "opening would discard unsaved changes"));
        }
        let revision = self.revision.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Overflow, "document revision overflow"))?;
        let next = self.execution.next()?;
        let pending = PendingOpen { revision, next, identity: Arc::new(()) };
        self.reserve_event()?;
        let runner = if background { self.save_runner.clone() } else { None };
        let context = self.assets.context().clone();
        let storage = self.persistence.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "project storage is not configured"))?;
        Ok(match storage.open_copy(from, context, runner.as_deref())? {
            Poll::Ready(document) => self.copied(*document, pending, command),
            Poll::Pending => {
                self.pending = Some(PendingFile::Copy(pending, command));
                json!({"opened": false, "opening": true})
            }
        })
    }

    /// Publishes an opened copy: unsaved work, which nothing may replace or forget without asking.
    pub(super) fn copied(&mut self, document: project_identity::OpenedDocument, pending: PendingOpen, command: &'static str) -> Value {
        self.replaced(document, pending, command);
        self.adopted_revision = None;
        json!({"opened": true, "read_only": false, "copy": true})
    }
}
