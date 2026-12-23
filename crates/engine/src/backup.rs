//! Backups (rec-14): the open project with its media and the person's libraries in one file, to
//! keep safe or to move to another computer.
//!
//! - `backup.create`: writes one, encrypted with a passphrase unless told not to.
//! - `backup.inspect`: what one holds.
//! - `backup.restore`: its project as a new file, and its library entries beside those here.
//!
//! `nodecraft_format::backup` is the container; `docs/backup-format.md` says what goes in it. API
//! keys and accounts live in the OS keychain, which nothing here reads, and the settings file, which
//! names providers, accounts and paths of this computer, isn't taken either. All three commands are a
//! person's to run: they read and write files outside the project, and take a passphrase.
use crate::commands::{CommandSpec, Context, Effect, invalid, params};
use nodecraft_graph::Project;
use nodecraft_types::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod files;
#[cfg(not(target_arch = "wasm32"))]
pub use files::suggested_name;

/// The shortest passphrase a new backup takes, in characters.
pub const MIN_PASSPHRASE_CHARS: usize = 8;
/// The longest passphrase, in bytes.
pub const MAX_PASSPHRASE_BYTES: usize = 1024;
/// What a backup's file name ends in.
pub const EXTENSION: &str = "ncbackup";

/// The folder the person's libraries are in, each in its own folder of it: a session resource the
/// host sets. Without it there are no libraries to back up or restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibrariesFolder(pub PathBuf);

/// Never printed, logged or named in an error.
#[derive(Clone, PartialEq, Eq)]
pub struct Passphrase(String);
impl std::fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Passphrase(…)")
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl Passphrase {
    pub(crate) fn text(&self) -> &str {
        &self.0
    }
}

/// What to write a backup of.
#[derive(Clone, Debug, PartialEq)]
pub struct Backup {
    /// What the project is called, which a restored one is named after.
    pub(crate) name: String,
    pub(crate) project: Option<Box<Project>>,
    pub(crate) libraries: Option<PathBuf>,
    pub(crate) passphrase: Option<Passphrase>,
}

/// What to take out of a backup, and where it goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Restore {
    pub(crate) path: PathBuf,
    pub(crate) passphrase: Option<Passphrase>,
    /// The folder its projects go to, as new files; none leaves them out.
    pub(crate) folder: Option<PathBuf>,
    pub(crate) libraries: Option<PathBuf>,
}

/// What became of a backup's entries in one library.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Merged {
    pub added: usize,
    /// Already here, and left as they are here.
    pub kept: usize,
    /// Of those added, how many got another name because theirs is taken.
    pub renamed: usize,
    /// Left out: they are damaged, or the backup lacks a file they need.
    pub missing: usize,
    /// Left out and still only in the backup: what is here has the same number and other contents.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub different: Vec<String>,
}

/// Reads the file with a hash out of a backup being restored; none when the backup lacks it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type Media<'a> = dyn Fn(&nodecraft_types::Blake3) -> Result<Option<Vec<u8>>, Error> + 'a;

/// What the session is asked for beyond writing a file.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Inspect { path: PathBuf, passphrase: Option<Passphrase> },
    Restore { restore: Box<Restore>, background: bool },
}

fn passphrase(text: Option<String>) -> Result<Option<Passphrase>, Error> {
    match text {
        Some(text) if text.is_empty() || text.len() > MAX_PASSPHRASE_BYTES => Err(invalid("a passphrase has 1 to 1024 bytes")),
        text => Ok(text.map(Passphrase)),
    }
}

fn libraries(c: &Context<'_>, wanted: bool) -> Result<Option<PathBuf>, Error> {
    if !wanted {
        return Ok(None);
    }
    match c.resources.get::<LibrariesFolder>() {
        Some(folder) => Ok(Some(folder.0.clone())),
        None => Err(Error::new(ErrorKind::Unsupported, "your libraries aren't kept on this computer's disk here; pass libraries: false for the project alone")),
    }
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    path: PathBuf,
    #[serde(default)]
    passphrase: Option<String>,
    #[serde(default)]
    unencrypted: bool,
    #[serde(default = "yes")]
    project: bool,
    #[serde(default = "yes")]
    libraries: bool,
    #[serde(default)]
    overwrite: bool,
    #[serde(default)]
    background: bool,
}

fn create(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Create = params(value)?;
    crate::export::check(&p.path)?;
    if !p.project && !p.libraries {
        return Err(invalid("choose the project, your libraries, or both"));
    }
    if p.project {
        c.access.copies()?;
    }
    let own = match &c.file.location {
        Some(nodecraft_format::StorageLocation::Path(own)) => Some(own),
        _ => None,
    };
    if own.is_some_and(|own| crate::save_copy_cmds::same_file(own, &p.path)) {
        return Err(Error::new(ErrorKind::Conflict, "that is this project's own file; name another file for the backup"));
    }
    let passphrase = passphrase(p.passphrase)?;
    match &passphrase {
        Some(_) if p.unencrypted => return Err(invalid("a backup with a passphrase is encrypted; leave out one of the two")),
        Some(passphrase) if passphrase.0.chars().count() < MIN_PASSPHRASE_CHARS => {
            return Err(invalid("the passphrase needs at least 8 characters"));
        }
        None if !p.unencrypted => {
            return Err(invalid("a backup needs a passphrase; pass unencrypted: true for one that anyone who has the file can read"));
        }
        _ => {}
    }
    let title = own.and_then(|own| own.file_stem()).map(|stem| stem.to_string_lossy().into_owned());
    let what = Backup {
        name: title.unwrap_or_else(|| c.document.title().to_owned()),
        project: p.project.then(|| Box::new(c.document.clone())),
        libraries: libraries(c, p.libraries)?,
        passphrase,
    };
    Ok(Effect::Export { what: crate::export::Exported::Backup(Box::new(what)), path: p.path, overwrite: p.overwrite, background: p.background })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inspect {
    path: PathBuf,
    #[serde(default)]
    passphrase: Option<String>,
}

fn inspect(_: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: Inspect = params(value)?;
    crate::export::check(&p.path)?;
    Ok(Effect::Backup { request: Request::Inspect { path: p.path, passphrase: passphrase(p.passphrase)? } })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreParams {
    path: PathBuf,
    #[serde(default)]
    passphrase: Option<String>,
    #[serde(default)]
    folder: Option<PathBuf>,
    #[serde(default = "yes")]
    libraries: bool,
    #[serde(default)]
    background: bool,
}

fn restore(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let p: RestoreParams = params(value)?;
    crate::export::check(&p.path)?;
    if p.folder.as_ref().is_some_and(|folder| !folder.is_absolute() || folder.as_os_str().len() > crate::export::MAX_PATH_BYTES) {
        return Err(invalid("the folder for the restored project must be an absolute path"));
    }
    if p.folder.is_none() && !p.libraries {
        return Err(invalid("name a folder for the project, restore the libraries, or both"));
    }
    let restore = Restore { path: p.path, passphrase: passphrase(p.passphrase)?, folder: p.folder, libraries: libraries(c, p.libraries)? };
    Ok(Effect::Backup { request: Request::Restore { restore: Box::new(restore), background: p.background } })
}

fn schema(properties: Json) -> Json {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": ["path"], "properties": properties})
}
fn path_schema() -> Json {
    json!({"type": "string", "minLength": 1, "maxLength": crate::export::MAX_PATH_BYTES, "description": "Absolute path of the backup, such as /home/ana/sea.ncbackup"})
}
fn passphrase_schema(min: usize) -> Json {
    json!({"type": "string", "minLength": min, "maxLength": MAX_PASSPHRASE_BYTES, "description": "Never stored or shown; a lost one can't be recovered"})
}

macro_rules! spec {
    ($id:literal, $label:literal, $schema:expr, $doc:literal, $run:ident) => {
        CommandSpec {
            id: $id,
            label: $label,
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: || schema($schema),
            params_doc: $doc,
            enabled: |c, v| $run(c, v).map(|_| ()),
            run: $run,
        }
    };
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "backup.create",
            "Back up",
            json!({"path": path_schema(), "passphrase": passphrase_schema(MIN_PASSPHRASE_CHARS), "unencrypted": {"type": "boolean", "default": false},
                "project": {"type": "boolean", "default": true}, "libraries": {"type": "boolean", "default": true},
                "overwrite": {"type": "boolean", "default": false}, "background": {"type": "boolean", "default": false}}),
            "{path, passphrase | unencrypted: true, project?, libraries?, overwrite?, background?} -> {bytes, project, libraries: {techniques, assets, elements, shaders, skills}, missing_media, skipped: [{library, reason}]} | {pending}. Writes the project as it is now, with its media, and the person's libraries to one file. Never holds API keys, accounts or settings. With `background` it is written on a worker: poll `export.status {id}`, stop it with `export.cancel {id}`. Desktop only. Human only.",
            create
        ),
        spec!(
            "backup.inspect",
            "Look into a backup",
            json!({"path": path_schema(), "passphrase": passphrase_schema(1)}),
            "{path, passphrase?} -> {encrypted, name, created_ms, bytes, projects: [name], libraries: [library]}; only {encrypted: true} for an encrypted backup without its passphrase. The listed contents are checked only by restoring. Read-only. Human only.",
            inspect
        ),
        spec!(
            "backup.restore",
            "Restore a backup",
            json!({"path": path_schema(), "passphrase": passphrase_schema(1),
                "folder": {"type": "string", "minLength": 1, "maxLength": crate::export::MAX_PATH_BYTES, "description": "Absolute path of the folder its projects go to; without it they stay in the backup"},
                "libraries": {"type": "boolean", "default": true}, "background": {"type": "boolean", "default": false}}),
            "{path, passphrase?, folder?, libraries?, background?} -> {bytes, projects: [file name], libraries: {library: {added, kept, renamed, missing, different?: [name]}}, failed: [{library, reason}], unknown} | {pending}. Reads and checks the whole backup first, then puts its projects into `folder` as new files and adds its library entries to those here. Replaces nothing: a taken file name gets a number, and an entry that is here stays as it is here. `different` names technique versions that have other contents here and weren't restored. Restored skills start disabled. API keys aren't in a backup; enter them again. With `background` poll `export.status {id}`. Desktop only. Human only.",
            restore
        ),
    ]
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests;
