//! Backing up and restoring (rec-14): File > Copies and backups > Back up… asks what goes in and for a passphrase, then
//! where to save it, and is written like any export. Restore a backup… asks for the file,
//! its passphrase and a folder, and says what came of it.
//!
//! `backup.*` does the work, on the export worker. The passphrase is in these fields and in the
//! command that uses it, and nowhere else.
use super::export::Target;
use super::*;
use crate::controls::{self, Field, Look};
use crate::feedback::{Tone, inline_error, remark};
use crate::type_roles::Role;
use nodecraft_engine::backup::{LibrariesFolder, MAX_PASSPHRASE_BYTES, MIN_PASSPHRASE_CHARS, suggested_name};
use nodecraft_engine::export_job::{ExportResult, ExportWatch};
use serde_json::Value as Json;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll, Wake, Waker};

/// The libraries, as a backup names them and as people know them: one, and several.
const LIBRARIES: [(&str, &str, &str); 5] = [
    ("techniques", "technique", "techniques"),
    ("assets", "saved file", "saved files"),
    ("elements", "Element", "Elements"),
    ("shaders", "shader", "shaders"),
    ("skills", "skill", "skills"),
];

type Pick = Pin<Box<dyn Future<Output = Option<PathBuf>>>>;

#[derive(Default)]
pub(super) struct Backups {
    shown: Option<Shown>,
    /// The system's dialog for the backup to restore, or for the folder it goes to.
    picking: Option<(Picking, Pick)>,
    /// Tests answer that dialog with this path instead of opening one.
    #[cfg(test)]
    pub(super) answer: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picking {
    Backup,
    Folder,
}

enum Shown {
    Create(Create),
    Restore(Restore),
    /// Being restored, and what to go back to if it fails.
    Working(ExportWatch, Restore),
    Done(Done),
}

struct Create {
    project: bool,
    /// None where the libraries aren't kept on disk.
    libraries: Option<bool>,
    protect: bool,
    passphrase: String,
    again: String,
    /// The keyboard is on its way into the passphrase.
    new: bool,
}

struct Restore {
    path: PathBuf,
    encrypted: bool,
    passphrase: String,
    folder: PathBuf,
    libraries: Option<bool>,
    error: Option<String>,
    new: bool,
}

/// What a restore did, in words.
struct Done {
    folder: PathBuf,
    projects: Vec<String>,
    lines: Vec<String>,
    problems: Vec<String>,
}

struct Repaint(egui::Context);
impl Wake for Repaint {
    fn wake(self: Arc<Self>) {
        crate::wake::wake(&self.0);
    }
}

fn name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().chars().filter(|c| !c.is_control()).take(80).collect()).unwrap_or_default()
}

/// "2 techniques and 1 skill", of the libraries `count` has a number for.
fn counted(count: impl Fn(&str) -> u64) -> Option<String> {
    let counts = LIBRARIES.iter().filter_map(|(id, one, many)| match count(id) {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    });
    let mut parts: Vec<String> = counts.collect();
    let last = parts.pop()?;
    Some(if parts.is_empty() { last } else { format!("{} and {last}", parts.join(", ")) })
}

fn library_named(id: &str) -> &'static str {
    match id {
        "techniques" => "Techniques",
        "assets" => "My library",
        "elements" => "Elements",
        "shaders" => "Shaders",
        _ => "Skills",
    }
}

/// `text` as a sentence: engine messages start small and end without a full stop.
fn sentence(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).chain(['.']).collect()).unwrap_or_default()
}

/// What to add to "Backed up…" about what isn't in the backup; empty when all is.
pub(super) fn left_out(details: &serde_json::Map<String, Json>) -> String {
    let mut text = match details.get("missing_media").and_then(Json::as_u64).unwrap_or(0) {
        0 => String::new(),
        1 => " One library file is missing or damaged and isn't in the backup.".to_owned(),
        n => format!(" {n} library files are missing or damaged and aren't in the backup."),
    };
    for skipped in details.get("skipped").and_then(Json::as_array).into_iter().flatten() {
        let (library, reason) = (skipped["library"].as_str().unwrap_or_default(), skipped["reason"].as_str().unwrap_or_default());
        text.push_str(&format!(" {} couldn't be backed up: {}.", library_named(library), reason.trim_end_matches('.')));
    }
    text
}

/// How many entries a message names before it only counts them.
const MAX_NAMED: usize = 5;

impl Done {
    fn of(result: &serde_json::Map<String, Json>, folder: PathBuf) -> Self {
        let projects: Vec<String> =
            result.get("projects").and_then(Json::as_array).into_iter().flatten().filter_map(|name| name.as_str().map(str::to_owned)).collect();
        let libraries = result.get("libraries");
        let count = |what: &'static str| move |library: &str| libraries.and_then(|all| all[library][what].as_u64()).unwrap_or(0);
        let mut lines = Vec::new();
        for project in &projects {
            lines.push(format!("{project} is in {}.", name(&folder)));
        }
        if let Some(added) = counted(count("added")) {
            lines.push(format!("Added to your libraries: {added}."));
        }
        if let Some(kept) = counted(count("kept")) {
            lines.push(format!("You had these already, and yours stay as they are: {kept}."));
        }
        if let Some(renamed) = counted(count("renamed")) {
            lines.push(format!("Added with a number, because you use the name for another one: {renamed}."));
        }
        if count("added")("skills") > 0 {
            lines.push("Restored skills are switched off. Read them and turn on those you want.".into());
        }
        if lines.is_empty() {
            lines.push("The backup held nothing to restore.".into());
        }
        let mut problems = Vec::new();
        if let Some(missing) = counted(count("missing")) {
            problems.push(format!("The backup has these only in part, so they were left out: {missing}."));
        }
        for failed in result.get("failed").and_then(Json::as_array).into_iter().flatten() {
            let (library, reason) = (failed["library"].as_str().unwrap_or_default(), failed["reason"].as_str().unwrap_or_default());
            problems.push(format!("{} couldn't be restored: {}.", library_named(library), reason.trim_end_matches('.')));
        }
        if !problems.is_empty() {
            lines.push("Restoring the backup again adds only what is still missing.".into());
        }
        let different: Vec<&str> = libraries.and_then(|all| all["techniques"]["different"].as_array()).into_iter().flatten().filter_map(Json::as_str).collect();
        if !different.is_empty() {
            let shown = different.iter().take(MAX_NAMED).copied().collect::<Vec<_>>().join(", ");
            let more = different.len().saturating_sub(MAX_NAMED);
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            problems.push(format!(
                "Techniques that differ from the ones here with the same version number weren't restored, and yours stay as they are: {shown}{more}. To bring one over, add it to the library as a new version on the other computer, then back up again."
            ));
        }
        if result.get("unknown").and_then(Json::as_u64).unwrap_or(0) > 0 {
            problems.push("The backup holds something this version of NodeCraft doesn't know, which was left out.".into());
        }
        Self { folder, projects, lines, problems }
    }
}

impl NodeCraftApp {
    fn libraries_wanted(&mut self) -> Option<bool> {
        // Only the settings folder of this computer has libraries to take.
        self.store.as_ref().and_then(|store| store.dir()).map(|_| true)
    }

    /// Lets `backup.*` find the libraries, which are in the settings folder.
    pub(super) fn set_libraries_folder(&mut self, folder: Option<PathBuf>) {
        self.session.swap_resource(folder.map(LibrariesFolder));
    }

    pub(super) fn open_back_up(&mut self) {
        let project = self.session.access().copies().is_ok();
        let libraries = self.libraries_wanted();
        let new = Create { project, libraries, protect: true, passphrase: String::new(), again: String::new(), new: true };
        self.backups.shown = Some(Shown::Create(new));
    }

    /// Asks for the backup to restore.
    pub(super) fn open_restore_backup(&mut self) {
        self.pick_backup(Picking::Backup);
    }

    /// Whether a backup is being taken apart now.
    pub(super) fn restoring_backup(&self) -> bool {
        matches!(&self.backups.shown, Some(Shown::Working(watch, _)) if watch.status().result.is_none())
    }

    fn pick_backup(&mut self, what: Picking) {
        if self.backups.picking.is_some() {
            return;
        }
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.backup_pick(what))) {
            Ok(pick) => self.backups.picking = Some((what, pick)),
            Err(_) => self.notice = self.notices.error("The file picker failed; nothing was restored."),
        }
    }
    #[cfg(not(test))]
    fn backup_pick(&self, what: Picking) -> Pick {
        // Built on the UI thread: AppKit finds its window here.
        let dialog = rfd::AsyncFileDialog::new();
        if what == Picking::Folder {
            let future = dialog.set_title("Choose a folder for the restored project").pick_folder();
            return Box::pin(async move { future.await.map(|folder| folder.path().to_path_buf()) });
        }
        let future = dialog.set_title("Restore a backup").add_filter("NodeCraft backup", &[nodecraft_engine::backup::EXTENSION]).pick_file();
        Box::pin(async move { future.await.map(|file| file.path().to_path_buf()) })
    }
    #[cfg(test)]
    fn backup_pick(&self, _: Picking) -> Pick {
        Box::pin(std::future::ready(self.backups.answer.clone()))
    }

    fn poll_backup_pick(&mut self, ctx: &egui::Context) {
        let Some((what, mut pick)) = self.backups.picking.take() else { return };
        let waker = Waker::from(Arc::new(Repaint(ctx.clone())));
        let mut cx = TaskContext::from_waker(&waker);
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pick.as_mut().poll(&mut cx))) {
            Ok(Poll::Pending) => self.backups.picking = Some((what, pick)),
            Ok(Poll::Ready(None)) => {}
            Ok(Poll::Ready(Some(path))) if what == Picking::Backup => self.backup_chosen(path),
            Ok(Poll::Ready(Some(path))) => {
                if let Some(Shown::Restore(restore)) = &mut self.backups.shown {
                    restore.folder = path;
                }
            }
            Err(_) => self.notice = self.notices.error("The file picker failed; nothing was restored."),
        }
    }

    fn backup_chosen(&mut self, path: PathBuf) {
        // Its header says whether it is encrypted; an encrypted one tells nothing else yet.
        let held = match self.session.dispatch("backup.inspect", &json!({"path": path})) {
            Ok(held) => held,
            Err(error) => {
                self.notice = self.notices.error(format!("{} can't be restored: {}.", name(&path), error.message));
                return;
            }
        };
        // Beside the open project, else beside the backup.
        let own = match self.session.file_status().location {
            Some(nodecraft_format::StorageLocation::Path(own)) => own.parent().map(Path::to_owned),
            _ => None,
        };
        let folder = own.or_else(|| path.parent().map(Path::to_owned)).unwrap_or_default();
        let encrypted = held["encrypted"].as_bool().unwrap_or(false);
        let libraries = self.libraries_wanted();
        self.backups.shown = Some(Shown::Restore(Restore { path, encrypted, passphrase: String::new(), folder, libraries, error: None, new: true }));
    }

    /// The dialogs; whether one is open, which keeps the canvas from the frame's input.
    pub(super) fn backup_frame(&mut self, ctx: &egui::Context) -> bool {
        self.poll_backup_pick(ctx);
        let t = *self.theme.tokens();
        match self.backups.shown.take() {
            None => return self.backups.picking.is_some(),
            Some(Shown::Create(create)) => self.back_up_dialog(ctx, create, &t),
            Some(Shown::Restore(restore)) => self.restore_dialog(ctx, restore, &t),
            Some(Shown::Working(watch, restore)) => self.restoring_dialog(ctx, watch, restore, &t),
            Some(Shown::Done(done)) => self.restored_dialog(ctx, done, &t),
        }
        true
    }

    fn back_up_dialog(&mut self, ctx: &egui::Context, mut create: Create, t: &Tokens) {
        let id = egui::Id::new("nodecraft.backup.create");
        let fields = [id.with("passphrase"), id.with("again")];
        create.new = create.new && enter(ctx, fields[0]);
        let keys = crate::floating::answer_keys(ctx, id, in_use(ctx, &fields), crate::floating::Keys::EnterAndEscape);
        let no_copy = self.session.access().copies().err().map(|error| error.message);
        let (mut save, mut close) = (keys.enter, keys.escape);
        let mut why_not = None;
        crate::floating::ask(ctx, id, "Back up", t, |ui| {
            controls::note(ui, t, "One file to keep safe, or to take to another computer. Your API keys, accounts and settings are never in it.");
            let project = "This project, with its media";
            match no_copy.as_deref() {
                None => controls::checkbox(ui, t, project, &mut create.project),
                why_not => controls::pick(ui, t, project, &mut create.project, why_not),
            };
            if let Some(libraries) = &mut create.libraries {
                controls::checkbox(ui, t, "My libraries: techniques, saved files, Elements, shaders and skills", libraries);
            }
            controls::checkbox(ui, t, "Protect it with a passphrase", &mut create.protect);
            if create.protect {
                let hint = "At least 8 characters. Nobody can open the backup without it, and it can't be recovered if you lose it.";
                let short = create.passphrase.chars().count() < MIN_PASSPHRASE_CHARS;
                let differs = !create.passphrase.starts_with(create.again.as_str());
                let limit = Some(MAX_PASSPHRASE_BYTES / 4);
                Field { label: "Passphrase", hint: Some(hint), limit, secret: true, id: Some(fields[0]), ..Default::default() }.text(
                    ui,
                    t,
                    &mut create.passphrase,
                );
                let error = differs.then_some("The two passphrases aren't the same.");
                Field { label: "Passphrase again", error, limit, secret: true, id: Some(fields[1]), ..Default::default() }.text(ui, t, &mut create.again);
                why_not = if short {
                    Some("Enter a passphrase of at least 8 characters first")
                } else {
                    (create.again != create.passphrase).then_some("Enter the same passphrase in both fields first")
                };
            } else {
                remark(ui, t, Tone::Warning, "Anyone who has the file can read everything in it.");
            }
            if !create.project && create.libraries != Some(true) {
                why_not = Some("Choose what to back up first");
            }
            crate::floating::answers(ui, t, |ui| {
                save |= controls::button("Choose where to save…").look(Look::Primary).enabled(why_not).show(ui, t).clicked();
                close |= controls::button("Cancel").look(Look::Quiet).show(ui, t).clicked();
            });
        });
        if close {
            ctx.request_repaint();
        } else if save && why_not.is_none() {
            let mut params = json!({"project": create.project, "libraries": create.libraries == Some(true)});
            if create.protect {
                params["passphrase"] = json!(create.passphrase);
            } else {
                params["unencrypted"] = json!(true);
            }
            let title = match self.session.file_status().location {
                Some(nodecraft_format::StorageLocation::Path(own)) => own.file_stem().map(|stem| stem.to_string_lossy().into_owned()),
                _ => None,
            };
            let title = if create.project { title.unwrap_or_else(|| self.session.document().title().to_owned()) } else { "NodeCraft libraries".to_owned() };
            self.pick_export(Target::File("backup.create", params), &suggested_name(&title));
            ctx.request_repaint();
        } else {
            self.backups.shown = Some(Shown::Create(create));
        }
    }

    fn restore_dialog(&mut self, ctx: &egui::Context, mut restore: Restore, t: &Tokens) {
        let id = egui::Id::new("nodecraft.backup.restore");
        let field = id.with("passphrase");
        restore.new = restore.new && restore.encrypted && enter(ctx, field);
        let keys = crate::floating::answer_keys(ctx, id, in_use(ctx, &[field]), crate::floating::Keys::EnterAndEscape);
        let (mut start, mut close, mut choose) = (keys.enter, keys.escape, false);
        let why_not = (restore.encrypted && restore.passphrase.is_empty()).then_some("Enter the backup's passphrase first");
        crate::floating::ask(ctx, id, "Restore a backup", t, |ui| {
            controls::note(ui, t, &name(&restore.path));
            if restore.encrypted {
                let error = restore.error.as_deref();
                let limit = Some(MAX_PASSPHRASE_BYTES);
                Field { label: "Passphrase", error, limit, secret: true, id: Some(field), ..Default::default() }.text(ui, t, &mut restore.passphrase);
            } else {
                remark(
                    ui,
                    t,
                    Tone::Warning,
                    "This backup isn't protected by a passphrase, so anyone could have changed it. Restore it only if you know where it comes from.",
                );
                if let Some(error) = &restore.error {
                    inline_error(ui, t, error);
                }
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t.space_s;
                choose = controls::button("Change folder…").show(ui, t).clicked();
                let folder = egui::Label::new(Role::Body.text(format!("Its project goes to {}", name(&restore.folder)), t.text)).truncate();
                ui.add(folder).on_hover_text(restore.folder.to_string_lossy());
            });
            if let Some(libraries) = &mut restore.libraries {
                controls::checkbox(ui, t, "Add its library entries to mine", libraries);
            }
            controls::note(ui, t, "Nothing you have is replaced. API keys aren't in a backup, so enter yours again on a new computer.");
            crate::floating::answers(ui, t, |ui| {
                start |= controls::button("Restore").look(Look::Primary).enabled(why_not).show(ui, t).clicked();
                close |= controls::button("Cancel").look(Look::Quiet).show(ui, t).clicked();
            });
        });
        if close {
            self.backups.picking = None;
            ctx.request_repaint();
            return;
        }
        if choose {
            self.pick_backup(Picking::Folder);
        } else if start && why_not.is_none() && self.backups.picking.is_none() {
            match self.start_restore(&restore) {
                Ok(watch) => {
                    restore.error = None;
                    self.backups.shown = Some(Shown::Working(watch, restore));
                    ctx.request_repaint();
                    return;
                }
                Err(error) => restore.error = Some(sentence(&error.message)),
            }
        }
        self.backups.shown = Some(Shown::Restore(restore));
    }

    fn start_restore(&mut self, restore: &Restore) -> Result<ExportWatch, Error> {
        if let Some(runner) = &self.exports.runner {
            self.session.set_export_runner(Arc::clone(runner));
        }
        let mut params = json!({"path": restore.path, "folder": restore.folder, "libraries": restore.libraries == Some(true), "background": true});
        if restore.encrypted {
            params["passphrase"] = json!(restore.passphrase);
        }
        self.session.dispatch("backup.restore", &params)?;
        self.session.export_watch().ok_or_else(|| Error::new(ErrorKind::Internal, "the restore didn't start; try again"))
    }

    fn restoring_dialog(&mut self, ctx: &egui::Context, watch: ExportWatch, mut restore: Restore, t: &Tokens) {
        let status = watch.status();
        if let Some(result) = status.result {
            match result {
                ExportResult::Exported { details, .. } => {
                    self.session.reread_libraries();
                    self.library.browsers.saved_stamp = self.library.browsers.saved_stamp.wrapping_add(1);
                    self.backups.shown = Some(Shown::Done(Done::of(&details, restore.folder)));
                }
                ExportResult::Failed { error, .. } => {
                    restore.error = Some(sentence(&error.message));
                    restore.new = true;
                    self.backups.shown = Some(Shown::Restore(restore));
                }
                _ => self.notify(NoticeKind::Info, "Restoring was cancelled; nothing was changed."),
            }
            ctx.request_repaint();
            return;
        }
        let id = egui::Id::new("nodecraft.backup.restoring");
        crate::floating::answer_keys(ctx, id, None, crate::floating::Keys::EscapeOnly);
        let mut cancel = false;
        crate::floating::ask(ctx, id, "Restoring the backup", t, |ui| {
            let done =
                status.archive.filter(|progress| progress.total_bytes > 0).map_or(0.0, |progress| progress.copied_bytes as f32 / progress.total_bytes as f32);
            controls::busy(ui, t, if status.cancellable { "Unpacking and checking it…" } else { "Finishing…" });
            controls::progress(ui, t, done);
            crate::floating::answers(ui, t, |ui| {
                let why_not = (!status.cancellable).then_some("It is being finished and can't be cancelled any more");
                cancel = controls::button("Cancel").enabled(why_not).show(ui, t).clicked();
            });
        });
        if cancel && let Err(error) = self.session.dispatch("export.cancel", &json!({"id": status.id})) {
            self.notice = self.notices.error(error.message);
        }
        self.backups.shown = Some(Shown::Working(watch, restore));
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }

    fn restored_dialog(&mut self, ctx: &egui::Context, done: Done, t: &Tokens) {
        let id = egui::Id::new("nodecraft.backup.restored");
        let keys = crate::floating::answer_keys(ctx, id, None, crate::floating::Keys::EnterAndEscape);
        let single = match done.projects.as_slice() {
            [only] => Some(done.folder.join(only)),
            _ => None,
        };
        let (mut open, mut reveal) = (keys.enter && single.is_some(), false);
        let mut close = keys.escape || (keys.enter && single.is_none());
        crate::floating::ask(ctx, id, "Backup restored", t, |ui| {
            for line in &done.lines {
                ui.add(egui::Label::new(Role::Body.text(line, t.text)).wrap());
            }
            for problem in &done.problems {
                inline_error(ui, t, problem);
            }
            crate::floating::answers(ui, t, |ui| {
                if single.is_some() {
                    open |= controls::button("Open the project").look(Look::Primary).show(ui, t).clicked();
                    reveal = controls::button("Show in folder").show(ui, t).clicked();
                }
                let look = if single.is_some() { Look::Quiet } else { Look::Primary };
                close |= controls::button("Close").look(look).show(ui, t).clicked();
            });
        });
        if open && let Some(path) = single {
            self.open_another(path, ctx);
        } else if !close {
            if reveal
                && let Some(path) = single
                && let Err(error) = super::reveal::in_folder(&path)
            {
                self.notice = self.notices.error(format!("The folder couldn't be opened ({error})."));
            }
            self.backups.shown = Some(Shown::Done(done));
        }
        if open || close {
            ctx.request_repaint();
        }
    }
}

/// Puts the keyboard into `field`; whether it has yet to get there. A dialog's first frame only
/// measures it, and takes no focus.
fn enter(ctx: &egui::Context, field: egui::Id) -> bool {
    let there = ctx.memory(|memory| memory.has_focus(field));
    if !there {
        ctx.memory_mut(|memory| memory.request_focus(field));
        ctx.request_repaint();
    }
    !there
}

/// The one of `fields` the keyboard is in.
fn in_use(ctx: &egui::Context, fields: &[egui::Id]) -> Option<egui::Id> {
    ctx.memory(|memory| memory.focused()).filter(|focused| fields.contains(focused))
}

#[cfg(test)]
mod tests;
