//! What a command would do, decided without doing it (#114): the in-canvas agent asks before it
//! acts, so assist mode can show the user a plan and auto mode can keep runs within its budget.
//! [`crate::Session::impact`] runs the command's handler exactly as dispatch would (same
//! validation, same enabled check, same panic guard) and classifies the effect it describes;
//! nothing is applied, and no service, file or run is started.
//!
//! What it would change comes with it in words ([`Effects`]): the cards by name, the values they
//! would take, the files. The person agrees to that, so it is worked out from the document the
//! command would leave, never from what the caller says it is for.
use crate::asset_library::Request as AssetRequest;
use crate::commands::Effect;
use crate::element_library::Request as ElementRequest;
use crate::export::Exported;
use nodecraft_format::export::{ExportRecipe, PlannedEntry};
use nodecraft_types::{Currency, Error};
use std::collections::BTreeMap;

mod changes;
pub(crate) use changes::Namer;
mod since;
pub(crate) use since::Since;

/// The most lines [`Effects`] lists; what is left out is counted.
pub const MAX_LINES: usize = 12;
/// The most names one line lists.
const MAX_NAMES: usize = 8;
/// The most characters of one name, and of one value, in a line.
const MAX_NAME_CHARS: usize = 40;
const MAX_VALUE_CHARS: usize = 120;
/// The most characters of a file path in a line; its end is what tells it apart.
const MAX_PATH_CHARS: usize = 160;

/// The class of change a command would make, and what it would change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Impact {
    /// Reads only: the document and the session stay as they are.
    Read,
    /// Changes the document in one undoable step (or undoes or redoes one).
    Edit(Effects),
    /// Starts a run that may spend up to its accepted amounts.
    Run(RunImpact),
    /// Asks the host for something outside the document: a network fetch, a file, the
    /// performance recorder.
    Host(Effects),
}

/// What a run accepted: the most it may spend, and what it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunImpact {
    /// The ceiling per currency, in micro-units.
    pub ceiling: BTreeMap<Currency, u64>,
    /// The caller agreed although part of the price isn't known.
    pub partial: bool,
    /// How many jobs of unknown price the run may admit.
    pub unpriced_jobs: u64,
    /// How many requests it buys again that an earlier run may have been charged for without getting a
    /// result, and that can't be asked for any more.
    pub pays_again: u64,
    /// The cards it runs, and what it may pay for a second time.
    pub effects: Effects,
}

/// What a command would do, in words for a person to agree to. Two are equal only if the commands
/// would do the same, what the lines leave out included: agreeing to one never covers another
/// that merely reads alike.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Effects {
    /// What would be taken away comes first.
    pub lines: Vec<Line>,
    /// How many more lines there would be past [`MAX_LINES`].
    pub more: usize,
    /// Over everything the lines say, uncut, and which parts of the document they are about.
    print: Option<[u8; 32]>,
}

/// One line of [`Effects`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// It takes something away, or writes over it.
    pub removes: bool,
}

impl std::fmt::Debug for Effects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Effects").field("lines", &self.lines).field("more", &self.more).finish_non_exhaustive()
    }
}

/// Gathers [`Effects`]: each line with everything it stands for.
#[derive(Default)]
struct Gather {
    removes: Vec<Line>,
    others: Vec<Line>,
    left_out: usize,
    whole: blake3::Hasher,
}

impl Gather {
    /// Counts `part` towards what tells these effects from others.
    fn mark(&mut self, part: impl AsRef<[u8]>) {
        let part = part.as_ref();
        self.whole.update(&(part.len() as u64).to_le_bytes());
        self.whole.update(part);
    }

    fn line(&mut self, text: String, removes: bool) {
        self.mark(&text);
        let lines = if removes { &mut self.removes } else { &mut self.others };
        if lines.len() < MAX_LINES {
            lines.push(Line { text, removes });
        } else {
            self.left_out = self.left_out.saturating_add(1);
        }
    }

    fn done(self) -> Effects {
        let mut lines = self.removes;
        lines.extend(self.others);
        let more = self.left_out.saturating_add(lines.len().saturating_sub(MAX_LINES));
        lines.truncate(MAX_LINES);
        Effects { lines, more, print: Some(*self.whole.finalize().as_bytes()) }
    }
}

/// Text from the canvas can't break a line, turn the reading direction around or hide in one.
fn plain(c: char) -> char {
    let hidden = matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{e0000}'..='\u{e007f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    if c.is_control() || hidden { ' ' } else { c }
}

/// `text` on one line, at most `max` characters.
fn clip(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).map(plain).collect();
    if text.chars().nth(max).is_some() {
        // Cut between words, no space stands before the dots.
        out.truncate(out.trim_end().len());
        out.push('…');
    }
    out
}

/// A path, its start left out when it is long.
fn path(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    let count = text.chars().count();
    let tail: String = text.chars().skip(count.saturating_sub(MAX_PATH_CHARS)).map(plain).collect();
    if count > MAX_PATH_CHARS { format!("…{tail}") } else { tail }
}

fn quoted(name: &str) -> String {
    format!("“{}”", clip(name, MAX_NAME_CHARS).replace(['“', '”'], "\""))
}

/// `1 card`, `3 cards`.
fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// The names, the first few of them.
fn list(names: &[String]) -> String {
    let shown = names.iter().take(MAX_NAMES).map(String::as_str).collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(MAX_NAMES) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

impl Impact {
    /// The effect's class, with what its request says it is for. An edit's changes, and the cards
    /// a run is about, are the session's to say ([`crate::Session::impact`]).
    pub(crate) fn of(effect: &Effect, params: &serde_json::Value, names: &Namer<'_>) -> Result<Self, Error> {
        Ok(match effect {
            Effect::None { .. }
            | Effect::Elements { request: ElementRequest::List }
            | Effect::Assets { request: AssetRequest::List { .. } }
            | Effect::KeptCopy { request: crate::recovery_cmds::Request::List } => Self::Read,
            Effect::TemplateAdd { template } => {
                let mut said = Gather::default();
                said.mark(&template.entry.blake3);
                let cards = template.snapshot.project.canvases().values().map(|canvas| canvas.nodes().len()).fold(0, usize::saturating_add);
                said.line(format!("Adds the template {} ({})", quoted(crate::templates::shown_title(&template.entry.title)), count(cards, "card")), false);
                Self::Edit(said.done())
            }
            Effect::DocumentExtract { .. } => {
                let mut said = Gather::default();
                said.line("Copies part of a PDF into a new card".into(), false);
                about(&mut said, params, names);
                Self::Edit(said.done())
            }
            Effect::Version { request: crate::version_cmds::Request::Compare { .. } }
            | Effect::EarlierSave { request: crate::earlier_save_cmds::Request::List { .. } } => Self::Read,
            Effect::Version { request: crate::version_cmds::Request::Keep(_) | crate::version_cmds::Request::Restore { .. } }
            | Effect::Edit { .. }
            | Effect::Undo
            | Effect::Redo
            | Effect::Place { .. } => Self::Edit(Effects::default()),
            Effect::PreparedRun { prepared } => {
                let mut said = Gather::default();
                let steps: Vec<_> = prepared.quote().steps.iter().filter(|step| !step.runs_nothing()).map(|step| step.node).collect();
                for node in &steps {
                    said.mark(node.to_string());
                }
                let cards: Vec<String> = steps.iter().map(|node| names.card_in(prepared.canvas_id(), *node)).collect();
                if !cards.is_empty() {
                    said.line(format!("Runs {}: {}", count(cards.len(), "card"), list(&cards)), false);
                }
                let pays_again = prepared.pays_again();
                if pays_again > 0 {
                    let (they, were) = if pays_again == 1 { ("It", "was") } else { ("They", "were") };
                    let requests = count(usize::try_from(pays_again).unwrap_or(usize::MAX), "request");
                    said.line(
                        format!("Buys {requests} again that may already have been charged. {they} {were} sent in the last run and brought no result"),
                        false,
                    );
                    if prepared.account_unknown() > 0 {
                        said.line("It isn't known whether that was with the account whose key is in use now".to_owned(), false);
                    }
                }
                Self::Run(RunImpact {
                    ceiling: prepared.ceiling()?,
                    partial: prepared.partial(),
                    unpriced_jobs: prepared.unpriced_jobs(),
                    pays_again,
                    effects: said.done(),
                })
            }
            // A batch export is the same kind of host effect as `history.export`.
            Effect::New { .. }
            | Effect::Open { .. }
            | Effect::Version { .. }
            | Effect::EarlierSave { .. }
            | Effect::KeptCopy { .. }
            | Effect::Backup { .. }
            | Effect::CancelFile
            | Effect::CancelExport { .. }
            | Effect::Save { .. }
            | Effect::Service { .. }
            | Effect::Export { .. }
            | Effect::Copy { .. }
            | Effect::LocalExport { .. }
            | Effect::ResultsExport { .. }
            | Effect::ZipExport { .. }
            | Effect::Perf { .. }
            | Effect::RemoveUnusedMedia
            | Effect::Elements { .. }
            | Effect::Assets { .. } => Self::Host(asked(effect, params, names)),
        })
    }
}

/// What the report on this computer and the log tells its reader.
pub(crate) fn reading_diagnostics() -> Effects {
    let mut said = Gather::default();
    said.line("Tells the agent's model what computer this is, NodeCraft's latest warnings, and how the session before ended".into(), false);
    said.done()
}

/// What the host is asked for, in words.
fn asked(effect: &Effect, params: &serde_json::Value, names: &Namer<'_>) -> Effects {
    let mut said = Gather::default();
    let place = |location: &nodecraft_format::StorageLocation| match location {
        nodecraft_format::StorageLocation::Path(at) => path(at),
        nodecraft_format::StorageLocation::Key(key) => clip(key, MAX_PATH_CHARS),
    };
    match effect {
        Effect::New { discard_dirty } => {
            said.line("Starts a new project in place of this one".into(), false);
            if *discard_dirty {
                said.line("Throws away changes that aren't saved".into(), true);
            }
        }
        Effect::Open { location, discard_dirty, .. } => {
            said.line(format!("Opens {} in place of this project", place(location)), false);
            if *discard_dirty {
                said.line("Throws away changes that aren't saved".into(), true);
            }
        }
        Effect::Version { request: crate::version_cmds::Request::Open { version, discard_dirty, .. } } => {
            said.line(format!("Opens a copy of the version {} in place of this project", quoted(&version.name)), false);
            if *discard_dirty {
                said.line("Throws away changes that aren't saved".into(), true);
            }
        }
        Effect::EarlierSave { request: crate::earlier_save_cmds::Request::Open { discard_dirty, .. } } => {
            said.line("Opens a copy of an earlier save in place of this project".into(), false);
            if *discard_dirty {
                said.line("Throws away changes that aren't saved".into(), true);
            }
        }
        Effect::KeptCopy { request: crate::recovery_cmds::Request::Open { discard_dirty, .. } } => {
            said.line("Opens unsaved work from an earlier session in place of this project".into(), false);
            if *discard_dirty {
                said.line("Throws away changes that aren't saved".into(), true);
            }
        }
        Effect::KeptCopy { request: crate::recovery_cmds::Request::Delete { .. } } => {
            said.line("Deletes unsaved work from an earlier session for good".into(), true);
        }
        Effect::Backup { request: crate::backup::Request::Inspect { path: at, .. } } => said.line(format!("Reads what the backup {} holds", path(at)), false),
        Effect::Backup { request: crate::backup::Request::Restore { restore, .. } } => {
            if let Some(folder) = &restore.folder {
                said.line(format!("Puts the projects of the backup {} into {}", path(&restore.path), path(folder)), false);
            }
            if restore.libraries.is_some() {
                said.line(format!("Adds the libraries of the backup {} to yours", path(&restore.path)), false);
            }
        }
        Effect::EarlierSave { request: crate::earlier_save_cmds::Request::Forget { location } } => {
            said.line(format!("Deletes the earlier saves of {} for good", place(location)), true);
        }
        Effect::Save { location: Some(location), .. } => said.line(format!("Saves the project to {}", place(location)), false),
        Effect::Save { location: None, .. } => said.line("Saves the project to its file".into(), false),
        Effect::Export { what: Exported::Project(_), path: at, overwrite, .. } => {
            said.line(format!("Saves a copy of the project to {}", path(at)), false);
            if *overwrite {
                said.line("Replaces a file already there".into(), true);
            }
        }
        Effect::Export { what: Exported::Backup(what), path: at, overwrite, .. } => {
            let of = match (&what.project, &what.libraries) {
                (Some(_), Some(_)) => "the project and your libraries",
                (Some(_), None) => "the project",
                _ => "your libraries",
            };
            said.line(format!("Writes a backup of {of} to {}", path(at)), false);
            if what.passphrase.is_none() {
                said.line("Leaves it readable to anyone who has the file".into(), false);
            }
            if *overwrite {
                said.line("Replaces a file already there".into(), true);
            }
        }
        Effect::Export { what, path: at, overwrite, .. } => {
            said.line(format!("Writes the file {}", path(at)), false);
            if *overwrite {
                said.line("Replaces a file already there".into(), true);
            }
            let (picture, recipe) = match what {
                Exported::Asset(asset, recipe) => (asset.mime.essence().starts_with("image/"), recipe.as_ref()),
                what => (matches!(what, Exported::Slides(_)), None),
            };
            recipes(&mut said, recipe, picture && *overwrite);
            about(&mut said, params, names);
        }
        Effect::LocalExport { plan, .. } => {
            said.line(format!("Writes {} into {}", count(plan.entries.len(), "file"), path(&plan.destination)), false);
            if plan.collision == nodecraft_format::export::Collision::Overwrite {
                said.line("Replaces files already there".into(), true);
            }
            let (mut images, mut kept) = (false, Vec::new());
            for entry in &plan.entries {
                if let PlannedEntry::Ready { mime, recipe, .. } = entry {
                    images |= mime.starts_with("image/");
                    kept.extend(recipe.as_deref());
                }
            }
            recipes(&mut said, kept, images && plan.collision == nodecraft_format::export::Collision::Overwrite);
            about(&mut said, params, names);
        }
        Effect::ZipExport { archive, path: at, overwrite, .. } => {
            let files = count(archive.files(), "file");
            said.line(at.as_ref().map_or_else(|| format!("Makes a ZIP of {files}"), |at| format!("Writes {files} into the ZIP {}", path(at))), false);
            if *overwrite {
                said.line("Replaces a file already there".into(), true);
            }
            recipes(&mut said, archive.recipes(), false);
            about(&mut said, params, names);
        }
        Effect::ResultsExport { plan } => {
            recipes(&mut said, plan.recipes(), false);
            about(&mut said, params, names);
        }
        Effect::Elements { request } => match request {
            ElementRequest::Remove { name, .. } => said.line(format!("Removes {} from the Elements library", quoted(name)), true),
            ElementRequest::Save { replace: true, .. } | ElementRequest::Import { replace: true, .. } => {
                said.line("Replaces an Element of that name in the library".into(), true);
            }
            ElementRequest::Export { path: at, overwrite, .. } => {
                said.line(format!("Writes the file {}", path(at)), false);
                if *overwrite {
                    said.line("Replaces a file already there".into(), true);
                }
            }
            _ => {}
        },
        Effect::Assets { request: AssetRequest::Remove { hashes } } => said.line(format!("Removes {} from My library", count(hashes.len(), "file")), true),
        _ => about(&mut said, params, names),
    }
    // Whatever the lines above leave out still tells one request from another.
    said.mark(params.to_string());
    said.done()
}

/// What an export of images does about how they were made: a recipe tells whoever gets the image
/// what was asked for, and a replaced image's recipe file goes with it.
fn recipes<'a>(said: &mut Gather, recipes: impl IntoIterator<Item = &'a ExportRecipe>, replaces: bool) {
    let mut any = false;
    for recipe in recipes {
        if let ExportRecipe::Text(text) = recipe {
            any = true;
            said.mark(text);
        }
    }
    if any {
        said.line("Includes how the images were made: the model, the settings and the prompt".into(), false);
    }
    if replaces {
        said.line("Replaces or removes the recipe file of a replaced image, if there is one".into(), true);
    }
}

/// The cards `params` names, and its other plain values, for a request with no better words.
fn about(said: &mut Gather, params: &serde_json::Value, names: &Namer<'_>) {
    let Some(params) = params.as_object() else { return };
    let canvas = params.get("canvas").and_then(|id| id.as_str()).and_then(|id| id.parse().ok());
    for (key, value) in params {
        let values: Vec<&serde_json::Value> = match value {
            serde_json::Value::Array(values) => values.iter().collect(),
            value => vec![value],
        };
        let cards: Vec<String> =
            values.iter().filter_map(|value| value.as_str()).filter_map(|id| id.parse().ok()).filter_map(|id| names.known(canvas, id)).collect();
        if !cards.is_empty() {
            said.line(format!("For {}", list(&cards)), false);
            continue;
        }
        let text = match value {
            // An id says nothing to a person.
            serde_json::Value::String(text) if text.parse::<nodecraft_types::NodeId>().is_err() => clip(text, MAX_VALUE_CHARS),
            serde_json::Value::Bool(_) | serde_json::Value::Number(_) => value.to_string(),
            _ => continue,
        };
        said.line(format!("{}: {text}", clip(&key.replace('_', " "), MAX_NAME_CHARS)), false);
    }
}
