//! `file.save_copy`: writes the project, with its media, to a new project file. The session goes
//! on as it is: it keeps its own file, if it has one, and its unsaved changes. A window that
//! joined someone else's project holds it in memory only, so this is how a person keeps it.
//!
//! The command never opens a dialog; frontends ask where first. Whoever joined through a share
//! link that only lets them view or discuss the project may not, also once the sharing has ended.
use crate::commands::{CommandSpec, Context, Effect, params};
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveCopy {
    path: PathBuf,
    /// Replace a file already at `path`; without it the command refuses to.
    #[serde(default)]
    overwrite: bool,
    /// The UI opts in; headless callers get the result by default.
    #[serde(default)]
    background: bool,
}

fn enabled(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    let p: SaveCopy = params(value)?;
    c.access.copies()?;
    crate::export::check(&p.path)?;
    if matches!(&c.file.location, Some(nodecraft_format::StorageLocation::Path(own)) if same_file(own, &p.path)) {
        return Err(Error::new(ErrorKind::Conflict, "that is this project's own file; save the project, or name another file for the copy"));
    }
    Ok(())
}

/// Whether `a` and `b` name one file, also through a link or a folder spelled another way.
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if let (Ok(a), Ok(b)) = (a.canonicalize(), b.canonicalize()) {
        return a == b;
    }
    a == b
}

fn run(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    enabled(c, value)?;
    let p: SaveCopy = params(value)?;
    Ok(Effect::Export { what: crate::export::Exported::Project(Box::new(c.document.clone())), path: p.path, overwrite: p.overwrite, background: p.background })
}

fn schema() -> Json {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": ["path"], "properties": {
        "path": {"type": "string", "minLength": 1, "maxLength": crate::export::MAX_PATH_BYTES, "description": "Absolute path of the new project file, such as /home/ana/sea.ncraft"},
        "overwrite": {"type": "boolean", "description": "Replace a file already there"},
        "background": {"type": "boolean", "description": "Write it on a worker and return {pending}; export.status tells how it goes"}
    }})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "file.save_copy",
        label: "Save a copy",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{path, overwrite?, background?} -> {bytes} | {pending}. Writes the project with its media to a new project file at the absolute `path`; the session keeps its own file and its unsaved changes. Never replaces a file unless `overwrite` is true, and never the project's own. Works in a window that joined a shared project, which has no file of its own; refused when the share link it joined through doesn't let it edit. With `background` the file is written on a worker: poll `export.status {id}`, stop it with `export.cancel {id}`. Desktop only. Human only.",
        enabled,
        run,
    }]
}
