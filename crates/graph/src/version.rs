//! Named project versions: the state a person chose to keep, inside the project itself
//! (`docs/decisions/2026-12-22-named-versions.md`). A version is a record, not a copy: the graph
//! as it was is one content-hashed asset, and it names the media that graph uses, which the
//! project already holds under the same hashes. So keeping one costs its text, not its media, it
//! travels with the file, and saving, restoring or deleting one undoes like any edit.
use nodecraft_types::{Blake3, Error, VersionId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::validate::{invalid, text};

/// Most bytes in a version's name.
pub const MAX_VERSION_NAME_BYTES: usize = 128;
/// Most bytes in a version's note.
pub const MAX_VERSION_NOTE_BYTES: usize = 1024;
/// Most versions one project keeps.
pub const MAX_VERSIONS: usize = 64;
/// Most media files one version names: as many as a project holds.
const MAX_VERSION_MEDIA: usize = 1024;

/// One kept state of the project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    pub id: VersionId,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// When it was kept, in milliseconds since the Unix epoch, as this computer's clock said.
    pub created_ms: u64,
    /// How many canvases and cards it holds, so a list needn't open it.
    pub canvases: u32,
    pub cards: u32,
    /// The project as it was, without its versions: the JSON asset with this hash.
    pub state: Blake3,
    /// Every media file that state names. The project keeps them while it keeps the version.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub media: BTreeSet<Blake3>,
}

impl Version {
    pub fn validate(&self) -> Result<(), Error> {
        if self.name.trim().is_empty() {
            return Err(invalid("a version needs a name"));
        }
        text(&self.name, MAX_VERSION_NAME_BYTES)?;
        if self.name.chars().any(char::is_control) {
            return Err(invalid("a version's name is one line"));
        }
        text(&self.note, MAX_VERSION_NOTE_BYTES)?;
        if self.media.len() > MAX_VERSION_MEDIA {
            return Err(invalid("a version names too many files"));
        }
        Ok(())
    }

    /// Every asset the project keeps for this version: its state and that state's media.
    pub fn assets(&self) -> impl Iterator<Item = Blake3> + '_ {
        std::iter::once(self.state).chain(self.media.iter().copied())
    }
}

/// The versions of one project: each valid and under its own id.
pub fn validate_versions(versions: &BTreeMap<VersionId, Version>) -> Result<(), Error> {
    if versions.len() > MAX_VERSIONS {
        return Err(invalid("a project keeps at most 64 versions; delete one first"));
    }
    for (id, version) in versions {
        if *id != version.id {
            return Err(invalid("version map key does not match its id"));
        }
        version.validate()?;
    }
    Ok(())
}
