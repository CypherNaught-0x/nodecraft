//! The state a named project version keeps (`docs/decisions/2026-12-22-named-versions.md`): the
//! project's graph as JSON, stored as one asset of the project like any media file, so unchanged
//! states and media are held once. It is read back only when the version is opened, compared or
//! restored, and is checked like a project file then.
use crate::asset_source::{StreamMetrics, TransferCancel};
use crate::{AssetStore, invalid};
use nodecraft_graph::{Project, Version};
use nodecraft_types::{Blake3, Error, ErrorKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// What [`capture`] made of a project.
pub struct Captured {
    /// The bytes to keep as an asset: [`Version::state`] is their hash.
    pub state: Vec<u8>,
    /// [`Version::media`].
    pub media: BTreeSet<Blake3>,
}

/// `project` as a version keeps it: its graph, skills and media references, without the versions
/// it already has.
pub fn capture(project: &Project) -> Result<Captured, Error> {
    #[derive(Serialize)]
    struct State<'a> {
        version: u32,
        project: &'a Project,
    }
    let project = project.without_versions();
    let state = crate::archive::bounded_json(&State { version: crate::archive::GRAPH_V3, project: &project }, crate::MAX_MANIFEST_BYTES)
        .map_err(|_| Error::new(ErrorKind::Unsupported, "this project is too large to keep versions of"))?;
    Ok(Captured { state, media: crate::assets::project_hashes(&project) })
}

/// The project as `version` kept it, from the project's own assets. Its versions are empty.
pub fn read(version: &Version, assets: &AssetStore) -> Result<Project, Error> {
    #[derive(Deserialize)]
    struct Schema {
        version: u32,
    }
    #[derive(Deserialize)]
    struct State {
        project: Project,
    }
    let metrics = StreamMetrics::default();
    let bytes = assets.verified_content(&version.state, &TransferCancel::default(), &metrics)?.read_small(crate::MAX_MANIFEST_BYTES, &metrics)?;
    let schema: Schema = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    if schema.version != crate::archive::GRAPH_V3 {
        return Err(Error::new(ErrorKind::Unsupported, "this version was kept by a newer NodeCraft; update NodeCraft to open it"));
    }
    let State { project } = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    // A project file is untrusted: what the state names must be what the version said it does,
    // since only that was kept for it.
    if !project.versions().is_empty() || !crate::assets::project_hashes(&project).is_subset(&version.media) {
        return Err(unreadable());
    }
    assets.validate_project_presence(&project)?;
    Ok(project)
}

fn unreadable() -> Error {
    invalid("this version can't be read; it is damaged")
}
