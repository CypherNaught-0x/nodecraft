//! How much of its limits a project's storage uses, and making room in it. A project holds at
//! most [`MAX_ASSETS`] media files, with what undo keeps, and its recovery copy at most as many
//! between two saves. `project.storage` says how full both are; `project.remove_unused_media`
//! lets go of media only undo still holds. Nothing here changes the document.
use crate::commands::{CommandSpec, Context, Effect, params};
use nodecraft_format::{AssetStore, MAX_ASSETS};
use nodecraft_types::{Blake3, Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// From this share of a limit on, a host says that the project is nearly full.
const NEARLY_FULL_PERCENT: u64 = 80;
/// The smallest a model's result is taken to be when a run is checked for room: how large it
/// will be isn't known before it arrives.
const SMALLEST_RESULT: u64 = 256 * 1024;

/// Why unused media can't be removed now: a run's results are in the project before their step is
/// recorded, and what it was given may have left the canvas since.
const RUNS_IN_PROGRESS: &str = "runs are in progress and may still need media that no card shows yet; wait for them to finish or cancel them, then try again";

/// An amount against its limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meter {
    pub used: u64,
    pub limit: u64,
}
impl Meter {
    fn room(self) -> u64 {
        self.limit.saturating_sub(self.used)
    }
    /// How full it is, from 0 to 100, rounded down.
    pub fn percent(self) -> u64 {
        let percent = u128::from(self.used).saturating_mul(100).checked_div(u128::from(self.limit)).unwrap_or(100);
        u64::try_from(percent.min(100)).unwrap_or(100)
    }
    pub fn nearly_full(self) -> bool {
        self.percent() >= NEARLY_FULL_PERCENT
    }
    fn json(self) -> Value {
        json!({"used": self.used, "limit": self.limit})
    }
}

/// What the recovery copy holds since the last save, and the project as it was then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryUse {
    pub files: Meter,
    pub bytes: Meter,
    /// The edits since the last save.
    pub edits: Meter,
}

/// A project's use of its storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageUse {
    /// Media files the project holds, with those only undo holds.
    pub files: Meter,
    pub bytes: Meter,
    /// `None` without project storage, as in a test.
    pub recovery: Option<RecoveryUse>,
}
impl StorageUse {
    pub(crate) fn of(assets: &AssetStore, recovery: Option<RecoveryUse>) -> Result<Self, Error> {
        let (files, bytes) = assets.context().retained_usage()?;
        Ok(Self {
            files: Meter { used: files as u64, limit: MAX_ASSETS as u64 },
            bytes: Meter { used: bytes, limit: assets.context().retained_limit() },
            recovery,
        })
    }
    /// The project itself is nearly full: deleting media makes room.
    pub fn media_nearly_full(&self) -> bool {
        self.files.nearly_full() || self.bytes.nearly_full()
    }
    /// The recovery copy is nearly full: saving makes room.
    pub fn recovery_nearly_full(&self) -> bool {
        self.recovery.is_some_and(|recovery| recovery.files.nearly_full() || recovery.bytes.nearly_full() || recovery.edits.nearly_full())
    }
    /// The fullest of its limits, in percent.
    pub fn percent(&self) -> u64 {
        let recovery = self.recovery.map(|recovery| [recovery.files, recovery.bytes, recovery.edits]);
        [self.files, self.bytes].into_iter().chain(recovery.into_iter().flatten()).map(Meter::percent).max().unwrap_or(0)
    }
    /// Why a run that makes `files` media files can't be kept, when `promised` more are still to
    /// come from runs already started. A paid result that finds no room is held, not lost, but
    /// it is better not to buy it yet.
    pub(crate) fn refuses(&self, files: u64, promised: u64) -> Option<String> {
        if files == 0 {
            return None;
        }
        let fit = |files: Meter, bytes: Meter| files.room().min(bytes.room() / SMALLEST_RESULT).saturating_sub(promised);
        let (project, recovery) = (fit(self.files, self.bytes), self.recovery.map(|recovery| fit(recovery.files, recovery.bytes)));
        let makes = |room: u64| {
            let waiting = if promised > 0 { ", counting the runs in progress" } else { "" };
            let room = if room == 0 { "no room for more".to_owned() } else { format!("room for {room} more") };
            format!("This run makes {} and this project has {room}{waiting}.", counted(files))
        };
        if project < files {
            let delete = if promised > 0 { "When they have finished, delete" } else { "Delete" };
            return Some(format!("{} {delete} media or results you don't need, then use Remove unused media in Project storage.", makes(project)));
        }
        recovery.filter(|room| *room < files).map(|room| format!("{} Save the project to make room.", makes(room)))
    }
}
/// `1 media file`, `12 media files`.
pub fn counted(files: u64) -> String {
    if files == 1 { "1 media file".into() } else { format!("{files} media files") }
}

/// The media the project holds that its canvases don't use: files, and their bytes.
pub(crate) fn unused(c: &Context<'_>) -> Result<(u64, u64), Error> {
    Ok(outside(c.assets, &c.assets.validate_project_presence(c.document)?))
}
/// The files in `assets` that aren't among `used`, and their bytes.
pub(crate) fn outside(assets: &AssetStore, used: &BTreeSet<Blake3>) -> (u64, u64) {
    assets.hashes().filter(|hash| !used.contains(hash)).fold((0, 0), |(files, bytes): (u64, u64), hash| {
        let size = assets.descriptor(hash).map_or(0, |asset| asset.bytes);
        (files.saturating_add(1), bytes.saturating_add(size))
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}
fn report(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_report(c, value)?;
    if c.phase == crate::commands::Phase::Preview {
        return Ok(Effect::None { result: Value::Null });
    }
    let used = StorageUse::of(c.assets, c.recovery)?;
    let (files, bytes) = unused(c)?;
    let result = json!({
        "media": {"files": used.files.json(), "bytes": used.bytes.json()},
        "unused": {"files": files, "bytes": bytes},
        "runs_in_progress": c.services.run_host_busy(),
        "recovery": used.recovery.map(|recovery| json!({"files": recovery.files.json(), "bytes": recovery.bytes.json(), "edits": recovery.edits.json()})),
        "media_nearly_full": used.media_nearly_full(),
        "recovery_nearly_full": used.recovery_nearly_full(),
    });
    Ok(Effect::None { result })
}
fn enabled_report(_: &Context<'_>, value: &Value) -> Result<(), Error> {
    if value.is_null() {
        return Ok(());
    }
    params::<Empty>(value).map(|_| ())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    /// The caller knows that undo can't bring the media back.
    confirm: bool,
}
fn remove(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let Remove { confirm } = params(value)?;
    if !confirm {
        return Err(Error::new(ErrorKind::InvalidInput, "removing unused media can't be undone; pass confirm: true to go ahead"));
    }
    if c.services.run_host_busy() {
        return Err(Error::new(ErrorKind::Busy, RUNS_IN_PROGRESS));
    }
    Ok(Effect::RemoveUnusedMedia)
}
fn enabled_remove(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    remove(c, value)?;
    if unused(c)?.0 == 0 {
        return Err(Error::new(ErrorKind::Conflict, "there is no unused media to remove"));
    }
    Ok(())
}

fn schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "properties": {}, "required": []})
}
fn remove_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": ["confirm"], "properties": {"confirm": {"type": "boolean"}}})
}
pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "project.storage",
            label: "Project storage",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{} -> {media: {files, bytes}, unused: {files, bytes}, runs_in_progress, recovery: {files, bytes, edits} | null, media_nearly_full, recovery_nearly_full}; each of media and recovery is {used, limit}. `media` is what the project holds, with what only undo keeps (`unused`; while `runs_in_progress`, also with results no card shows yet); deleting media and then project.remove_unused_media makes room there. `recovery` is what the recovery copy holds since the last save; saving makes room there. Nearly full is 80% of a limit. Read-only.",
            enabled: enabled_report,
            run: report,
        },
        CommandSpec {
            id: "project.remove_unused_media",
            label: "Remove unused media",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: remove_schema,
            params_doc: "{confirm: true} -> {files, bytes, steps}: lets go of media no canvas uses, which only undo and redo still keep, with the undo and redo steps that show it and those before them (`steps`). The canvases and the project file don't change. It can't be undone. Refused while a run is in progress.",
            enabled: enabled_remove,
            run: remove,
        },
    ]
}

#[cfg(test)]
mod tests;
