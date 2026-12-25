//! UI-only location acquisition. Every file mutation still goes through Session dispatch.
use super::new_project::Answer;
use super::*;
use crate::controls::{self, Look};
use crate::palette::sentence;
use nodecraft_engine::settings::ProjectSettings;
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

type PickFuture = Pin<Box<dyn Future<Output = Result<Option<PathBuf>, String>>>>;
type Picker = Box<dyn FnMut(bool) -> Result<PickFuture, String>>;

#[derive(Clone)]
struct Stamp {
    session: Arc<()>,
    revision: u64,
    document: nodecraft_engine::session::DocumentLineage,
}
impl Stamp {
    fn capture(app: &NodeCraftApp) -> Self {
        Self { session: app.session.view_identity(), revision: app.session.revision(), document: app.session.document_lineage() }
    }
    /// Whether the project is still the one it was captured from, later edits (a colleague's, a
    /// finished run's) included. Enough for a save, which writes the project as it is then.
    fn same_document(&self, app: &NodeCraftApp) -> bool {
        Arc::ptr_eq(&self.session, &app.session.view_identity()) && app.session.is_current_document(&self.document)
    }
    fn matches(&self, app: &NodeCraftApp) -> bool {
        Arc::ptr_eq(&self.session, &app.session.view_identity())
            && self.revision == app.session.revision()
            && !app.editors.values().any(EditorState::has_uncommitted)
            && !app.bulk.has_uncommitted()
    }
}
/// What takes this project's place once its unsaved changes are saved or discarded.
#[derive(Clone)]
pub(super) enum Next {
    /// A new project ([`super::new_project`]).
    New,
    File(PathBuf),
    /// A kept state of a project, as an unsaved copy.
    Copy(super::versions::Kept),
}
impl Next {
    fn copy(&self) -> Option<&super::versions::Kept> {
        match self {
            Self::Copy(kept) => Some(kept),
            Self::New | Self::File(_) => None,
        }
    }
    /// What to do about a project that didn't open because this one changed meanwhile.
    fn again(&self) -> &'static str {
        match self {
            Self::New => "Start the new project again.",
            Self::File(_) | Self::Copy(_) => "Open the project again.",
        }
    }
}
impl From<PathBuf> for Next {
    fn from(path: PathBuf) -> Self {
        Self::File(path)
    }
}
enum Purpose {
    Open,
    Save { then_open: Option<Next> },
}
enum Phase {
    Picking {
        future: PickFuture,
        purpose: Purpose,
    },
    Confirm(Next),
    /// A save found that something else changed the project's file, and wrote nothing.
    Changed(Changed),
    Saving {
        then_open: Option<Next>,
        saved_path: Option<PathBuf>,
    },
    /// A background open of this file is running (#367); edits are refused until it settles.
    Opening {
        path: PathBuf,
        after: AfterOpen,
    },
    /// A copy of a kept state is opening in the background.
    Copying(super::versions::Kept),
    /// Recovery's "Recover" is restoring the offered work in the background (#367). The offer
    /// stays here, so a failure or cancellation asks the question again.
    Recovering(Box<super::recovery::RecoveryOffer>),
}
/// The question after a save that would have replaced someone else's version of the file.
struct Changed {
    /// The project's file.
    file: PathBuf,
    /// The location a Save As named, which was that same file.
    save_as: Option<PathBuf>,
    then_open: Option<Next>,
}
enum ChangedAnswer {
    SaveCopy,
    SaveAnyway,
    Reload,
    Cancel,
}
/// Why a background open didn't replace the project, so each purpose can say it in its own words.
pub(super) enum OpenFailed {
    /// The person (or an agent) cancelled it before it published.
    Cancelled,
    /// It failed with this message (an engine or admission error, one sentence or clause).
    Error(String),
    /// It finished without confirming the project opened.
    Unconfirmed,
    /// The host replaced the session, or the open ended without an outcome.
    Unfinished,
}
impl OpenFailed {
    pub(super) fn from_error(error: &Error) -> Self {
        // The engine's own wording for an open (or recovery) its cancel stopped before publishing.
        if error.kind == ErrorKind::Conflict && (error.message.starts_with("opening was cancelled") || error.message.starts_with("recovering was cancelled")) {
            Self::Cancelled
        } else {
            Self::Error(error.message.clone())
        }
    }
    /// The reason, with any advice it carries ("…; update NodeCraft"), as a clause to follow a
    /// colon: lower-case first letter, no closing full stop.
    pub(super) fn clause(&self) -> String {
        match self {
            Self::Cancelled => "it was cancelled".to_owned(),
            Self::Error(message) => {
                let message = message.trim().trim_end_matches('.');
                let mut chars = message.chars();
                chars.next().map(|first| first.to_lowercase().chain(chars).collect()).unwrap_or_default()
            }
            Self::Unconfirmed => "it didn't confirm it finished".to_owned(),
            Self::Unfinished => "it ended without a result".to_owned(),
        }
    }
}
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| "The project".to_owned(), |name| name.to_string_lossy().into_owned())
}
/// What a background open was started for, which decides what its outcome does (#367).
pub(super) enum AfterOpen {
    /// File > Open, a recent project, or the open after "Save changes before opening?".
    File,
    /// The project named on the command line, opened once the window shows its first frame.
    Startup,
    /// Recovery's "Start from last save". The selected copy is discarded only once the open
    /// has succeeded; a failure or cancellation offers it again.
    LastSave(Box<super::recovery::RecoveryOffer>),
}
struct Pending {
    stamp: Stamp,
    phase: Phase,
}
pub(super) struct FileDialogs {
    pending: Option<Pending>,
    pub(super) picker: Picker,
    pub(super) projects: ProjectSettings,
    observed: Option<String>,
    menu_open: bool,
    /// Whether the File menu was open as this frame began (#1123).
    menu_was_open: bool,
    // Completed-frame number: every pass of the choice/completion frame stays owned.
    owner_frame: Option<u64>,
    /// The frame in which something the window waited for finished: it gets none of that frame's input.
    completed_frame: Option<u64>,
    storage_problem: Option<(Arc<()>, String, bool)>,
    /// Frame time the running background save or open was first seen, for the progress window.
    progress_since: Option<f64>,
    /// The project to open at startup, started by the first frame (#367).
    pub(super) startup: Option<PathBuf>,
    /// The project that was open when the open that is running began.
    leaving: Option<super::new_project::Leaving>,
}
impl Default for FileDialogs {
    fn default() -> Self {
        #[cfg(not(test))]
        let picker: Picker = Box::new(native_picker);
        #[cfg(test)]
        let picker: Picker = Box::new(|_| Ok(Box::pin(std::future::ready(Ok(None)))));
        Self {
            pending: None,
            picker,
            projects: Default::default(),
            observed: None,
            menu_open: false,
            menu_was_open: false,
            owner_frame: None,
            completed_frame: None,
            storage_problem: None,
            progress_since: None,
            startup: None,
            leaving: None,
        }
    }
}
#[cfg_attr(test, allow(dead_code))]
fn native_picker(save: bool) -> Result<PickFuture, String> {
    // Construction is intentionally on the UI main thread: AppKit discovers its window here.
    let dialog = rfd::AsyncFileDialog::new();
    if save {
        // A save filter appends its extension to explicit other extensions on Windows.
        // Suggest the format through the filename instead, preserving the chosen path.
        let future = dialog.set_title("Save project as").set_file_name("Untitled.ncraft").save_file();
        Ok(Box::pin(async move { future.await.map(|file| selected_path(file.path())).transpose() }))
    } else {
        let future = dialog.add_filter("NodeCraft project", &["ncraft"]).add_filter("All files", &["*"]).set_title("Open project").pick_file();
        Ok(Box::pin(async move { future.await.map(|file| selected_path(file.path())).transpose() }))
    }
}
struct Repaint(egui::Context);
impl Wake for Repaint {
    fn wake(self: Arc<Self>) {
        crate::wake::wake(&self.0);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        crate::wake::wake(&self.0);
    }
}

fn selected_path(path: &Path) -> Result<PathBuf, String> {
    if !path.to_str().is_some_and(ProjectSettings::valid_path) {
        return Err("Choose an absolute UTF-8 project path of at most 4096 bytes without NUL.".into());
    }
    Ok(path.to_path_buf())
}
impl FileDialogs {
    /// No save, open or file pick is under way.
    pub(super) fn idle(&self) -> bool {
        self.pending.is_none()
    }
    /// Whether the File menu is open (#1123).
    pub(super) fn menu_open(&self) -> bool {
        self.menu_open
    }
    pub(super) fn owns_input(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn owns_navigation(&self, ctx: &egui::Context) -> bool {
        self.pending.is_some() || self.menu_open || self.owner_frame == Some(ctx.cumulative_frame_nr())
    }
    pub(super) fn blocks_model_picker(&self) -> bool {
        self.pending.is_some() || self.menu_open || self.owner_frame.is_some()
    }
    /// The kept state to open as a copy, now or once a question or a save before it is done.
    pub(super) fn next_copy(&self) -> Option<&super::versions::Kept> {
        let next = match &self.pending.as_ref()?.phase {
            Phase::Copying(kept) => return Some(kept),
            Phase::Confirm(next) => Some(next),
            Phase::Picking { purpose: Purpose::Save { then_open }, .. } | Phase::Saving { then_open, .. } => then_open.as_ref(),
            Phase::Changed(changed) => changed.then_open.as_ref(),
            Phase::Picking { purpose: Purpose::Open, .. } | Phase::Opening { .. } | Phase::Recovering(_) => None,
        };
        next.and_then(Next::copy)
    }
    fn own_frame(&mut self, ctx: &egui::Context) {
        self.owner_frame = Some(ctx.cumulative_frame_nr());
    }
    /// Something the window waited for finished. Its input is cleared when the frame is drawn
    /// ([`NodeCraftApp::poll_save`]), since the app's logic before that still reads events of its own.
    fn completed(&mut self, ctx: &egui::Context) {
        self.own_frame(ctx);
        self.completed_frame = self.owner_frame;
    }
    pub(super) fn completed_in(&self, ctx: &egui::Context) -> bool {
        self.completed_frame == Some(ctx.cumulative_frame_nr())
    }
}

fn admitted(path: &Path, save: bool) -> Result<&str, String> {
    let text = path
        .to_str()
        .filter(|text| ProjectSettings::valid_path(text))
        .ok_or_else(|| "Choose an absolute UTF-8 project path of at most 4096 bytes without NUL.".to_owned())?;
    nodecraft_format::StorageLocation::from_command(text.to_owned()).map_err(|e| e.message)?;
    match std::fs::symlink_metadata(path) {
        Ok(_) => {
            // Complete canonical aliases are supported by NativeStorage; dangling aliases and
            // nonregular sources/destinations never reach an open that could block on a pipe.
            let resolved = path.canonicalize().map_err(|_| "The selected path cannot be resolved; choose its actual target.".to_owned())?;
            if !std::fs::metadata(resolved).is_ok_and(|m| m.is_file()) {
                return Err("Choose an ordinary project file, not a folder or device.".into());
            }
        }
        Err(e) if save && e.kind() == std::io::ErrorKind::NotFound => {
            if !path.parent().is_some_and(|parent| parent.is_dir()) || path.file_name().is_none() {
                return Err("Choose a file in an existing writable folder.".into());
            }
        }
        Err(_) => return Err("The selected project cannot be found or inspected; choose another file.".into()),
    }
    Ok(text)
}
impl NodeCraftApp {
    pub(super) fn remember_storage_problem(&mut self, message: String, owner_busy: bool) -> String {
        let message: String = message.chars().take(4096).collect();
        self.files.storage_problem = Some((self.session.view_identity(), message.clone(), owner_busy));
        message
    }
    /// Whether startup failed because another desktop window owns the recovery journal.
    /// The desktop host may install the narrow owner-focus service for this case.
    pub fn storage_owner_blocked(&self) -> bool {
        !self.session.file_status().available
            && self.files.storage_problem.as_ref().is_some_and(|(identity, _, busy)| *busy && Arc::ptr_eq(identity, &self.session.view_identity()))
    }
    fn file_unavailable_message(&self) -> Option<String> {
        let status = self.session.file_status();
        if status.available {
            return None;
        }
        if let Some(why) = self.keep_copy.why_no_file() {
            return Some(why);
        }
        self.files
            .storage_problem
            .as_ref()
            .filter(|(identity, _, _)| Arc::ptr_eq(identity, &self.session.view_identity()))
            .map(|(_, message, _)| message.clone())
            .or_else(|| status.unavailable_reason.map(str::to_owned))
    }
    fn file_busy(&self, ctx: &egui::Context) -> bool {
        self.session.file_status().operation.is_some()
            || self.model_choice.is_some()
            || self.model_frame_owned
            || self.recovery.is_some()
            || self.files.menu_open
            || egui::Popup::is_any_open(ctx)
            || self.palette.is_some()
            || self.turn_into.is_some()
            || self.drag.is_some()
            || self.marquee.is_some()
            || self.wiring.is_some()
            || self.reordering.is_some()
            || self.comments.drag.is_some()
            || self.comments.gesture_cancelled
            || self.navigation.pointer_owned
            || self.navigation.drag.is_some()
            || ctx.input(|i| i.pointer.primary_down())
    }
    /// Starts a new project, an open, a save or a save as; whether it started (a save, or a picker or
    /// question opened). A busy
    /// file operation, unavailable storage or uncommitted edits refuse it.
    pub(super) fn begin_file(&mut self, id: &str, ctx: &egui::Context) -> bool {
        if self.files.pending.is_some() || self.file_busy(ctx) {
            return false;
        }
        if let Some(message) = self.file_unavailable_message() {
            self.notice = self.notices.error(message);
            self.files.menu_open = true;
            self.files.own_frame(ctx);
            ctx.request_repaint();
            return false;
        }
        if self.fields_uncommitted() {
            self.notice = self.notices.warning(if id == "file.new" {
                "Finish or discard the current field edits before starting a new project."
            } else {
                "Finish or discard the current field edits before saving or opening a project."
            });
            return false;
        }
        // A save goes ahead without them, and says so: a shader may not compile yet.
        if matches!(id, "file.new" | "file.open") && !self.panels_applied() {
            return false;
        }
        if !self.commit_mesh_views(ctx, true) {
            return false;
        }
        self.files.own_frame(ctx);
        self.notice = None;
        if id == "file.new" {
            ctx.request_repaint();
            return self.choose_new();
        }
        let status = self.session.file_status();
        if id == "file.save" && status.location.is_some() && !status.read_only {
            self.start_file_save(None, None, Stamp::capture(self), false);
            return true;
        }
        let purpose = if id == "file.open" { Purpose::Open } else { Purpose::Save { then_open: None } };
        let started = self.start_picker(Stamp::capture(self), purpose);
        ctx.request_repaint();
        started
    }
    fn start_picker(&mut self, stamp: Stamp, purpose: Purpose) -> bool {
        let save = matches!(purpose, Purpose::Save { .. });
        let future = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.files.picker)(save)));
        match future {
            Ok(Ok(future)) => {
                self.files.pending = Some(Pending { stamp, phase: Phase::Picking { future, purpose } });
                true
            }
            _ => {
                self.notice = self.notices.error("The native file picker could not be opened. Try again or use an explicit file command.");
                false
            }
        }
    }
    fn remember_project(&mut self, path: &Path) {
        let Some(text) = path.to_str().filter(|text| ProjectSettings::valid_path(text)) else {
            return;
        };
        self.files.observed = Some(text.to_owned());
        self.files.projects.remember(text);
        if let Some(store) = &mut self.store {
            let projects = self.files.projects.clone();
            store.update(|s| s.projects = projects);
            if store.is_read_only() || store.flush().is_err() {
                self.notice = self.notices.warning("The project operation succeeded, but recent projects could not be saved in settings.");
            }
            self.use_merged();
        }
    }
    /// Opens `path` on the save runner (#367), so a large project doesn't hold the window; the
    /// open settles in [`Self::file_save_completed`]. Without a runner it opens inline.
    fn open_selected(&mut self, path: PathBuf, discard: bool) {
        self.start_background_open(path, discard, AfterOpen::File);
    }
    /// The startup open (#367), started before anything else can reach the session: the host
    /// calls it first in its frame logic, ahead of the control channel, MCP and the agent, so a
    /// command sent meanwhile is refused as busy ("still opening") rather than applied to the
    /// starter project and then discarded. Should something have changed the starter project all
    /// the same, the file isn't opened over it. The progress window shows at once rather than
    /// after [`progress::SHOW_AFTER`], since the open is all this window is doing.
    pub fn begin_startup_open(&mut self) {
        let Some(path) = self.files.startup.take() else { return };
        if !self.session.untouched() {
            self.notice = self.notices.warning(format!(
                "{} wasn't opened at startup because this window's project already has changes. Save them, then use File > Open.",
                file_name(&path)
            ));
            return;
        }
        self.start_background_open(path, true, AfterOpen::Startup);
    }
    pub(super) fn start_background_open(&mut self, path: PathBuf, discard: bool, after: AfterOpen) {
        // The window's own open goes ahead while the recovery question waits (the project named at
        // startup does); once it runs, the session refuses everything else itself.
        self.session.hold_for_recovery(false);
        self.files.leaving = Some(self.leaving());
        let result = admitted(&path, false).and_then(|location| {
            self.session.dispatch("file.open", &json!({"location":location,"discard_dirty":discard,"background":true})).map_err(|e| e.message)
        });
        self.hold_while_asking();
        let flag = |value: &serde_json::Value, key: &str| value.get(key).and_then(serde_json::Value::as_bool) == Some(true);
        match result {
            Ok(result) if flag(&result, "opening") => {
                if matches!(after, AfterOpen::Startup) {
                    // Shown from the first frame on: the open is all this window is doing.
                    self.files.progress_since = Some(f64::NEG_INFINITY);
                }
                self.files.pending = Some(Pending { stamp: Stamp::capture(self), phase: Phase::Opening { path, after } });
            }
            // The runner refused the job and it ran inline.
            Ok(result) if flag(&result, "opened") => self.open_settled(path, after, Ok(()), true),
            Ok(_) => self.open_settled(path, after, Err(OpenFailed::Unconfirmed), true),
            Err(error) => self.open_settled(path, after, Err(OpenFailed::Error(error)), true),
        }
    }
    /// A background open's outcome, for what it was started for. `same_session` is false when
    /// the host replaced the session while it ran; nothing of the old one is touched then.
    fn open_settled(&mut self, path: PathBuf, after: AfterOpen, outcome: Result<(), OpenFailed>, same_session: bool) {
        match (after, outcome) {
            (AfterOpen::File | AfterOpen::Startup, Ok(())) => self.file_opened(path),
            (AfterOpen::File, Err(failed)) => {
                let (kind, text) = match failed {
                    OpenFailed::Cancelled => (NoticeKind::Info, format!("Opening {} was cancelled; the current project is unchanged.", file_name(&path))),
                    OpenFailed::Error(message) => (NoticeKind::Error, message),
                    OpenFailed::Unconfirmed => (NoticeKind::Error, "The project did not confirm it opened; the current project was kept.".into()),
                    OpenFailed::Unfinished => (NoticeKind::Error, "The project didn't finish opening. Open it again.".into()),
                };
                self.notify(kind, text);
            }
            (AfterOpen::Startup, Err(OpenFailed::Cancelled)) => {
                self.notice = Some(format!("Opening {} was cancelled; the new project is open instead.", file_name(&path)));
            }
            (AfterOpen::Startup, Err(failed)) => {
                self.notice = self.notices.error(format!(
                    "{} couldn't be opened: {}. The new project is open instead and can be saved.",
                    file_name(&path),
                    failed.clause()
                ));
            }
            (AfterOpen::LastSave(offer), Ok(())) => {
                self.file_opened(path);
                self.started_from_last_save(&offer);
            }
            (AfterOpen::LastSave(offer), Err(failed)) => self.last_save_not_opened(*offer, &failed, same_session),
        }
    }
    /// Whether a "Start from last save" open or a "Recover" is running: its question isn't
    /// answered yet.
    pub(super) fn last_save_opening(&self) -> bool {
        self.files.pending.as_ref().is_some_and(|pending| matches!(pending.phase, Phase::Opening { after: AfterOpen::LastSave(_), .. } | Phase::Recovering(_)))
    }
    /// "Recover" started restoring `offer` in the background; its outcome settles in
    /// [`Self::file_save_completed`].
    pub(super) fn recovering(&mut self, offer: super::recovery::RecoveryOffer) {
        self.files.pending = Some(Pending { stamp: Stamp::capture(self), phase: Phase::Recovering(Box::new(offer)) });
    }
    fn file_opened(&mut self, path: PathBuf) {
        self.after_file_open();
        self.remember_project(&path);
        if let Some(waiting) = self.waits_for_the_one_before() {
            self.notify(NoticeKind::Info, waiting);
        }
    }
    fn waits_for_the_one_before(&mut self) -> Option<String> {
        self.files.leaving.take().and_then(|left| self.waits_for(left))
    }
    /// Opens the project at `path`, one opened before or one a backup held, as choosing its file would.
    pub(super) fn open_another(&mut self, path: PathBuf, ctx: &egui::Context) {
        if self.ready_to_leave(ctx, "opening a project") {
            self.choose_open(path, Stamp::capture(self));
        } else {
            self.hold_open(super::held_open::Wanted::File(path));
        }
    }
    fn choose_open(&mut self, path: PathBuf, stamp: Stamp) {
        if let Err(error) = admitted(&path, false) {
            self.notice = self.notices.error(error);
            return;
        }
        self.choose_next(Next::File(path), stamp);
    }
    /// Whether this window has work a new project would lose. The starter project nobody touched is
    /// none, though no file holds it.
    fn unsaved_work(&self) -> bool {
        let status = self.session.file_status();
        status.dirty && !(status.location.is_none() && self.recovered.is_none() && self.session.untouched())
    }
    /// Starts a new project, or asks first; whether either happened.
    fn choose_new(&mut self) -> bool {
        if self.before_new(self.unsaved_work()).asks() {
            self.files.pending = Some(Pending { stamp: Stamp::capture(self), phase: Phase::Confirm(Next::New) });
            true
        } else {
            self.start_new_project(true)
        }
    }
    fn choose_next(&mut self, next: Next, stamp: Stamp) {
        if self.session.file_status().dirty {
            self.files.pending = Some(Pending { stamp, phase: Phase::Confirm(next) });
        } else {
            self.open_next(next, false);
        }
    }
    fn open_next(&mut self, next: Next, discard: bool) {
        match next {
            Next::New => {
                self.start_new_project(discard);
            }
            Next::File(path) => self.open_selected(path, discard),
            Next::Copy(kept) => self.start_copy(kept, discard),
        }
    }
    /// Opens a kept state as an unsaved copy in this window, asking about unsaved changes first,
    /// as File > Open does. The same things refuse it.
    pub(super) fn open_kept(&mut self, kept: super::versions::Kept, ctx: &egui::Context) {
        if self.files.pending.is_some() || self.file_busy(ctx) {
            return;
        }
        if let Some(message) = self.file_unavailable_message() {
            self.notice = self.notices.error(message);
            return;
        }
        if !self.ready_to_leave(ctx, "opening a copy") {
            self.hold_open(super::held_open::Wanted::Copy(kept));
            return;
        }
        self.files.own_frame(ctx);
        self.notice = None;
        // The starter project nobody touched is nothing to ask about.
        if self.session.file_status().location.is_none() && self.session.untouched() {
            self.start_copy(kept, true);
        } else {
            self.choose_next(Next::Copy(kept), Stamp::capture(self));
        }
        ctx.request_repaint();
    }
    /// Opens the copy on the save runner, as [`Self::start_background_open`] opens a file.
    fn start_copy(&mut self, kept: super::versions::Kept, discard: bool) {
        self.files.leaving = Some(self.leaving());
        let mut params = kept.params.clone();
        if let Some(params) = params.as_object_mut() {
            params.insert("discard_dirty".into(), discard.into());
            params.insert("background".into(), true.into());
        }
        let flag = |value: &serde_json::Value, key: &str| value.get(key).and_then(serde_json::Value::as_bool) == Some(true);
        match self.session.dispatch(kept.command, &params) {
            Ok(result) if flag(&result, "opening") => {
                self.files.pending = Some(Pending { stamp: Stamp::capture(self), phase: Phase::Copying(kept) });
            }
            Ok(result) if flag(&result, "opened") => self.copy_settled(&kept, Ok(())),
            Ok(_) => self.copy_settled(&kept, Err(OpenFailed::Unconfirmed)),
            Err(error) => self.copy_settled(&kept, Err(OpenFailed::from_error(&error))),
        }
    }
    fn copy_settled(&mut self, kept: &super::versions::Kept, outcome: Result<(), OpenFailed>) {
        let name = &kept.name;
        match outcome {
            Ok(()) => {
                self.kept_opened();
                let waiting = self.waits_for_the_one_before().map(|waiting| format!(" {waiting}")).unwrap_or_default();
                self.notify(NoticeKind::Success, format!("{} is open as an unsaved copy. Save it to keep it as a file of its own.{waiting}", sentence(name)));
            }
            Err(OpenFailed::Cancelled) => self.notify(NoticeKind::Info, format!("Opening {name} was cancelled; the current project is unchanged.")),
            Err(failed) => {
                self.notify(NoticeKind::Error, format!("{} couldn't be opened: {}. The current project is unchanged.", sentence(name), failed.clause()))
            }
        }
    }
    fn save_then_open(&mut self, next: impl Into<Next>, stamp: Stamp) {
        let status = self.session.file_status();
        let next = Some(next.into());
        if status.location.is_none() || status.read_only {
            self.start_picker(stamp, Purpose::Save { then_open: next });
        } else {
            self.start_file_save(None, next, stamp, false);
        }
    }
    /// Saves to `path`, or the project's own file. `overwrite` replaces that file even if something
    /// else changed it, once the person has said so.
    fn start_file_save(&mut self, path: Option<PathBuf>, then_open: Option<Next>, stamp: Stamp, overwrite: bool) {
        // This save adds an earlier save, and must not make room by dropping the one to open next.
        if let Some(Next::Copy(kept)) = &then_open
            && let Some(id) = kept.earlier_save()
            && let Err(error) = self.session.hold_earlier_save(id)
        {
            self.notice = self.notices.error(format!("{} couldn't be opened: {}. Nothing was saved.", sentence(&kept.name), error.message));
            return;
        }
        let result = match &path {
            Some(path) => admitted(path, true)
                .map_err(|message| Error::new(ErrorKind::InvalidInput, message))
                .and_then(|location| self.session.dispatch("file.save_as", &json!({"location":location,"background":true,"overwrite":overwrite}))),
            None => self.session.dispatch("file.save", &json!({"background":true,"overwrite":overwrite})),
        };
        match result {
            Ok(result) if result.get("saving").and_then(serde_json::Value::as_bool) == Some(true) => {
                self.files.pending = Some(Pending { stamp, phase: Phase::Saving { then_open, saved_path: path } });
            }
            Ok(result) if result.get("saved").and_then(serde_json::Value::as_bool) == Some(true) => {
                self.complete_file_save(stamp, then_open, path, Ok(()));
            }
            Ok(_) => self.notice = self.notices.error("The save did not confirm publication; the current project was kept."),
            Err(error) => self.complete_file_save(stamp, then_open, path, Err(error)),
        }
    }
    fn complete_file_save(&mut self, stamp: Stamp, then_open: Option<Next>, saved_path: Option<PathBuf>, result: Result<(), Error>) {
        let unchanged = stamp.matches(self);
        // Why it wasn't saved comes first, whatever else happened to the project.
        if let Err(error) = result {
            if nodecraft_format::is_changed_on_disk(&error)
                && let Some(nodecraft_format::StorageLocation::Path(file)) = self.session.file_status().location
            {
                // Asked even if the project was edited meanwhile: the save didn't happen either way.
                // What was to open next is dropped then, as after any save the project outran.
                let changed = Changed { file, save_as: saved_path, then_open: then_open.filter(|_| unchanged) };
                self.files.pending = Some(Pending { stamp: Stamp::capture(self), phase: Phase::Changed(changed) });
                return;
            }
            self.notice = self.notices.error(error.message);
            return;
        }
        // The file holds the project as it was when the save began. A change waits until a save has
        // finished, so whatever came since is simply unsaved again.
        if let Some(path) = saved_path {
            self.remember_project(&path);
        }
        let Some(next) = then_open else {
            self.say_unapplied_shader();
            return;
        };
        if !unchanged {
            self.notice = self.notices.warning(format!("The project was saved, then changed again. {}", next.again()));
            return;
        }
        let opening = next.copy().and_then(|kept| self.recovery_copy(kept));
        self.release_saved_work(opening.as_deref());
        self.open_next(next, false);
    }
    /// Remembers the file the project is in, however it got there: a save or an open asked for by
    /// command is in the recent list too. Presentation only, never deletion or save authority.
    fn remember_location(&mut self) {
        if let Some(nodecraft_format::StorageLocation::Path(path)) = self.session.file_status().location
            && path.to_str().is_some_and(|text| ProjectSettings::valid_path(text) && self.files.observed.as_deref() != Some(text))
        {
            self.remember_project(&path);
        }
    }
    pub(super) fn file_save_completed(&mut self, ctx: &egui::Context, result: Result<serde_json::Value, Error>) {
        let opened = result.as_ref().is_ok_and(|value| value.get("opened").and_then(serde_json::Value::as_bool) == Some(true));
        if let Some(Pending { phase: Phase::Recovering(offer), stamp }) = self.files.pending.take_if(|pending| matches!(pending.phase, Phase::Recovering(_))) {
            self.files.completed(ctx);
            let same_session = Arc::ptr_eq(&stamp.session, &self.session.view_identity());
            let recovered = result.as_ref().is_ok_and(|value| value.get("recovered").and_then(serde_json::Value::as_bool) == Some(true));
            match result {
                Ok(_) if recovered && same_session => self.recovered_work(*offer),
                Ok(_) if same_session => self.recovery_not_restored(*offer, &OpenFailed::Unconfirmed, true),
                Ok(_) => self.recovery_not_restored(*offer, &OpenFailed::Unfinished, false),
                Err(error) => self.recovery_not_restored(*offer, &OpenFailed::from_error(&error), same_session),
            }
            return;
        }
        if let Some(Pending { phase: Phase::Opening { path, after }, stamp }) =
            self.files.pending.take_if(|pending| matches!(pending.phase, Phase::Opening { .. }))
        {
            self.files.completed(ctx);
            // A replaced session's open never reaches this poll, so the identity check is
            // all that's left to make.
            let same_session = Arc::ptr_eq(&stamp.session, &self.session.view_identity());
            let outcome = match result {
                Ok(_) if opened && same_session => Ok(()),
                Ok(_) if same_session => Err(OpenFailed::Unconfirmed),
                Ok(_) => Err(OpenFailed::Unfinished),
                Err(error) => Err(OpenFailed::from_error(&error)),
            };
            self.open_settled(path, after, outcome, same_session);
            return;
        }
        if let Some(Pending { phase: Phase::Copying(kept), stamp }) = self.files.pending.take_if(|pending| matches!(pending.phase, Phase::Copying(_))) {
            self.files.completed(ctx);
            let same_session = Arc::ptr_eq(&stamp.session, &self.session.view_identity());
            let outcome = match result {
                Ok(_) if opened && same_session => Ok(()),
                Ok(_) if same_session => Err(OpenFailed::Unconfirmed),
                Ok(_) => Err(OpenFailed::Unfinished),
                Err(error) => Err(OpenFailed::from_error(&error)),
            };
            self.copy_settled(&kept, outcome);
            return;
        }
        if !self.files.pending.as_ref().is_some_and(|pending| matches!(pending.phase, Phase::Saving { .. })) {
            match result {
                // An open another surface started in the background: show its project too.
                // Its file is remembered now: a run's waiting result may change the project next.
                Ok(_) => {
                    if opened {
                        self.after_file_open();
                    }
                    self.remember_location();
                }
                // A save the control channel or an agent asked for: its caller got the engine's
                // advice for programs; the person at the window gets theirs.
                Err(error) if nodecraft_format::is_changed_on_disk(&error) => {
                    self.notice = self.notices.warning(
                        "The project wasn't saved: something else changed its file since NodeCraft last read or saved it. Use File > Save to choose which version to keep.",
                    );
                }
                Err(error) => self.notice = self.notices.error(error.message),
            }
            return;
        }
        self.files.completed(ctx);
        if let Some(Pending { stamp, phase: Phase::Saving { then_open, saved_path } }) = self.files.pending.take() {
            let result = result.and_then(|value| {
                if value.get("saved").and_then(serde_json::Value::as_bool) == Some(true) {
                    Ok(())
                } else {
                    Err(Error::new(ErrorKind::Internal, "The save did not confirm publication; the current project was kept."))
                }
            });
            self.complete_file_save(stamp, then_open, saved_path, result);
        }
    }
    /// Called before canvas input. A completion/choice keeps ownership for this entire frame.
    pub(super) fn file_dialog_frame(&mut self, ctx: &egui::Context) -> bool {
        // The public model-opening intent has no egui Context. Keep this marker only for
        // the current completed-frame epoch, including later passes after a File completion.
        if self.files.owner_frame != Some(ctx.cumulative_frame_nr()) {
            self.files.owner_frame = None;
        }
        if self.files.pending.is_some() || self.files.menu_open {
            self.files.own_frame(ctx);
        }
        // Successful startup/programmatic Open/SaveAs are visible through the adopted clean
        // location too.
        if !self.session.file_status().dirty {
            self.remember_location();
        }
        let Some(mut pending) = self.files.pending.take() else {
            if self.session.file_status().operation.is_some() {
                // A save or open started elsewhere (the control channel, say) owns the file too.
                self.file_progress(ctx);
                self.clear_file_input(ctx);
                return true;
            }
            self.files.progress_since = None;
            // A later egui pass in this same completed-frame epoch still owns input.
            return self.files.owns_navigation(ctx);
        };
        let mut progressed = false;
        match pending.phase {
            Phase::Picking { ref mut future, .. } => {
                let waker = Waker::from(Arc::new(Repaint(ctx.clone())));
                let mut cx = Context::from_waker(&waker);
                let poll = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| future.as_mut().poll(&mut cx)));
                let path = match poll {
                    Ok(Poll::Pending) => {
                        self.files.pending = Some(pending);
                        self.clear_file_input(ctx);
                        return true;
                    }
                    Ok(Poll::Ready(Ok(path))) => path,
                    Ok(Poll::Ready(Err(error))) => {
                        self.notice = self.notices.error(error);
                        self.clear_file_input(ctx);
                        return true;
                    }
                    Err(_) => {
                        self.notice = self.notices.error("The native file picker failed; no project was changed.");
                        self.clear_file_input(ctx);
                        return true;
                    }
                };
                progressed = true;
                if let Some(path) = path
                    && let Phase::Picking { purpose, .. } = pending.phase
                {
                    match purpose {
                        Purpose::Open if pending.stamp.matches(self) => self.choose_open(path, pending.stamp),
                        Purpose::Open => {
                            self.notice = self.notices.warning("The project changed while the file picker was open. Choose the file again.");
                        }
                        // The file gets the project as it is now, edits since the picker opened included.
                        Purpose::Save { then_open } if pending.stamp.same_document(self) => {
                            let stamp = Stamp::capture(self);
                            self.start_file_save(Some(path), then_open, stamp, false);
                        }
                        Purpose::Save { .. } => {
                            self.notice = self.notices.warning("Another project was opened while the file picker was open, so nothing was saved.");
                        }
                    }
                }
            }
            Phase::Saving { then_open, saved_path } => {
                let same_session = Arc::ptr_eq(&pending.stamp.session, &self.session.view_identity());
                if same_session && self.session.file_status().operation.is_some() {
                    // Its outcome is still to come, and says all there is to say, once.
                    self.files.pending = Some(Pending { stamp: pending.stamp, phase: Phase::Saving { then_open, saved_path } });
                    ctx.request_repaint_after(std::time::Duration::from_millis(16));
                } else {
                    // The host replaced the session, or the save ended without an outcome.
                    let again = then_open.as_ref().map_or("Open the project again.", Next::again);
                    self.notice = self.notices.warning(format!("The project changed while saving. {again}"));
                }
                self.file_progress(ctx);
            }
            Phase::Opening { path, after } => {
                let same_session = Arc::ptr_eq(&pending.stamp.session, &self.session.view_identity());
                if same_session && self.session.file_status().operation.is_some() {
                    self.files.pending = Some(Pending { stamp: pending.stamp, phase: Phase::Opening { path, after } });
                } else {
                    // The host replaced the session, or the open ended without an outcome.
                    self.open_settled(path, after, Err(OpenFailed::Unfinished), same_session);
                }
                self.file_progress(ctx);
            }
            Phase::Copying(kept) => {
                let same_session = Arc::ptr_eq(&pending.stamp.session, &self.session.view_identity());
                if same_session && self.session.file_status().operation.is_some() {
                    self.files.pending = Some(Pending { stamp: pending.stamp, phase: Phase::Copying(kept) });
                } else {
                    self.copy_settled(&kept, Err(OpenFailed::Unfinished));
                }
                self.file_progress(ctx);
            }
            Phase::Recovering(offer) => {
                let same_session = Arc::ptr_eq(&pending.stamp.session, &self.session.view_identity());
                if same_session && self.session.file_status().operation.is_some() {
                    self.files.pending = Some(Pending { stamp: pending.stamp, phase: Phase::Recovering(offer) });
                } else {
                    // The host replaced the session, or the recovery ended without an outcome.
                    self.recovery_not_restored(*offer, &OpenFailed::Unfinished, same_session);
                }
                self.file_progress(ctx);
            }
            Phase::Changed(changed) => {
                if !pending.stamp.same_document(self) {
                    self.notice = self.notices.warning("Another project was opened while NodeCraft asked how to save this one, so nothing was saved.");
                } else {
                    let edited = pending.stamp.revision != self.session.revision();
                    let answer = self.changed_question(ctx, &changed, edited);
                    // The answer is about the project as it is now, edits since the question included.
                    let stamp = Stamp::capture(self);
                    progressed = answer.is_some();
                    match answer {
                        Some(ChangedAnswer::SaveCopy) => {
                            self.start_picker(stamp, Purpose::Save { then_open: changed.then_open });
                        }
                        Some(ChangedAnswer::SaveAnyway) => self.start_file_save(changed.save_as, changed.then_open, stamp, true),
                        Some(ChangedAnswer::Reload) => {
                            if self.ready_to_leave(ctx, "opening a project") {
                                self.open_selected(changed.file, true);
                            }
                        }
                        Some(ChangedAnswer::Cancel) => {}
                        None => self.files.pending = Some(Pending { stamp: pending.stamp, phase: Phase::Changed(changed) }),
                    }
                }
            }
            Phase::Confirm(Next::New) if pending.stamp.same_document(self) => {
                // Asked again about the project as it is now: a colleague's edits and results that
                // come in don't take the question away.
                let edited = pending.stamp.revision != self.session.revision();
                let before = self.before_new(self.unsaved_work());
                let answer = self.ask_before_new(ctx, &before, true, edited);
                progressed = answer.is_some();
                match answer {
                    Some(Answer::Save) => self.save_then_open(Next::New, Stamp::capture(self)),
                    Some(Answer::Go) => self.open_next(Next::New, true),
                    Some(Answer::Stay) => {}
                    None => self.files.pending = Some(Pending { stamp: pending.stamp, phase: Phase::Confirm(Next::New) }),
                }
            }
            Phase::Confirm(next) => {
                if !pending.stamp.matches(self) {
                    self.notice = self.notices.warning(format!("The project changed while the confirmation was open. {}", next.again()));
                } else {
                    let mut choice = None;
                    let t = *self.theme.tokens();
                    let id = egui::Id::new("file_dirty_confirmation");
                    crate::floating::ask(ctx, id, "Save changes before opening?", &t, |ui| {
                        let opens = match &next {
                            Next::New => "a new project".to_owned(),
                            Next::File(_) => "the selected file".to_owned(),
                            Next::Copy(kept) => format!("{} as a copy", kept.name),
                        };
                        ui.label(format!("Save keeps the current project. Discard opens {opens} without saving these changes."));
                        self.remark_waiting(ui, &t);
                        crate::floating::answers(ui, &t, |ui| {
                            if controls::button("Save").look(Look::Primary).show(ui, &t).clicked() {
                                choice = Some(0);
                            }
                            if controls::button("Cancel").look(Look::Quiet).show(ui, &t).clicked() {
                                choice = Some(2);
                            }
                            if crate::floating::apart(ui, &t, controls::button("Discard").look(Look::Danger)).clicked() {
                                choice = Some(1);
                            }
                        });
                    });
                    progressed = choice.is_some();
                    match choice {
                        Some(0) => self.save_then_open(next, pending.stamp),
                        Some(1) => self.open_next(next, true),
                        Some(_) => {}
                        None => self.files.pending = Some(Pending { stamp: pending.stamp, phase: Phase::Confirm(next) }),
                    }
                }
            }
        }
        if progressed && self.files.pending.is_some() {
            ctx.request_repaint();
        }
        self.clear_file_input(ctx);
        true
    }
    /// What to do about a project file that something else changed. Enter keeps both versions,
    /// the only answer that loses nothing; Escape leaves everything as it is. `edited` while the
    /// project has changed since the question was first asked.
    fn changed_question(&self, ctx: &egui::Context, changed: &Changed, edited: bool) -> Option<ChangedAnswer> {
        let t = *self.theme.tokens();
        let id = egui::Id::new("nodecraft.file_changed");
        let name = file_name(&changed.file);
        let title = format!("{name} changed on disk");
        let keys = crate::floating::answer_keys(ctx, id, None, crate::floating::Keys::EnterAndEscape);
        let mut answer = keys.enter.then_some(ChangedAnswer::SaveCopy).or(keys.escape.then_some(ChangedAnswer::Cancel));
        crate::floating::ask(ctx, id, &title, &t, |ui| {
            let when =
                super::when::written(&changed.file).and_then(super::when::date).map(|date| format!(" It was last written on {date}.")).unwrap_or_default();
            ui.label(
                egui::RichText::new(format!(
                    "Another program, a synced folder or another computer changed this file after NodeCraft last read or saved it.{when} Nothing was saved."
                ))
                .color(t.text),
            );
            let since = if edited { ", those made since this question opened included" } else { "" };
            ui.label(
                egui::RichText::new(format!(
                    "Save a copy keeps both versions. Save anyway replaces {name} with this window's project. Reload opens {name} and discards this window's unsaved changes{since}."
                ))
                .color(t.text_muted),
            );
            crate::floating::answers(ui, &t, |ui| {
                if controls::button("Save a copy…").look(Look::Primary).show(ui, &t).clicked() {
                    answer = Some(ChangedAnswer::SaveCopy);
                }
                if controls::button("Cancel").look(Look::Quiet).show(ui, &t).clicked() {
                    answer = Some(ChangedAnswer::Cancel);
                }
                // Two answers lose something. Reload, which loses the work in this window, stands
                // apart; Save anyway replaces the other version, and Cancel keeps it from the main answer.
                if controls::button("Save anyway").show(ui, &t).clicked() {
                    answer = Some(ChangedAnswer::SaveAnyway);
                }
                if crate::floating::apart(ui, &t, controls::button("Reload").look(Look::Danger)).clicked() {
                    answer = Some(ChangedAnswer::Reload);
                }
            });
        });
        answer
    }
    pub(super) fn clear_file_input(&self, ctx: &egui::Context) {
        super::shell::project_menu::clear_menu_input(ctx);
    }
    /// The project bar's click (#1123): opens the project menu, or closes it when it was open as this
    /// frame began (the click that reaches the bar also closed it as a click outside).
    pub(super) fn toggle_file_menu(&mut self, ctx: &egui::Context) {
        self.files.menu_open = !self.files.menu_was_open;
        self.files.own_frame(ctx);
        ctx.request_repaint();
    }
    /// The project menu (#1123), drawn before the canvas reads input so it owns the frame's keys
    /// and pointer while open. Its entries run the same flows the shortcuts and the palette do;
    /// an entry that can't run now stays listed, disabled, and says why on hover.
    pub(super) fn file_menu(&mut self, ui: &egui::Ui, t: &Tokens) -> bool {
        use super::shell::entries::Group;
        use super::shell::project_menu::{menu_item as item, storage_item, storage_matters};
        use crate::icons::Icon;
        if self.recovery.is_some() || self.files.pending.is_some() {
            self.files.menu_was_open = false;
            return self.files.pending.is_some();
        }
        let was_open = super::shell::project_menu::begin_file_menu(ui.ctx(), &mut self.files.menu_open, &mut self.files.menu_was_open);
        if was_open {
            self.files.own_frame(ui.ctx());
        }
        let mut action = None;
        let mut recent = None;
        let mut remove = None;
        let mut clear = false;
        let mut import_folder = false;
        let mut save_results = false;
        let mut save_copy = false;
        let mut focus_owner = false;
        let mut shared = super::shell::project_menu::Chosen::default();
        let mut log_folder = false;
        if self.files.menu_open {
            let log_blocked = self.log_folder_blocked();
            let unavailable = self.file_unavailable_message();
            let read_only = self.read_only_words();
            let owner_busy = self.storage_owner_blocked();
            let focus_enabled = owner_busy && self.session.enabled("file.focus_owner", &json!({})).is_ok();
            let importing = self.folder_import_busy();
            let paths = self.files.projects.recent();
            let copies = self.session.access().copies();
            let shortcut = |id: &str| self.session.registry().specs().find(|spec| spec.id == id).and_then(|spec| spec.shortcut);
            let entries = [
                ("file.new", "New project", shortcut("file.new"), Some(Icon::File)),
                ("file.open", "Open…", shortcut("file.open"), Some(Icon::Open)),
                ("file.save", "Save", shortcut("file.save"), Some(Icon::Save)),
                ("file.save_as", "Save as…", shortcut("file.save_as"), None),
            ];
            let anchor = self.shell_frame().project;
            let controls = self.shell_entries(ui.ctx());
            let mut open = true;
            super::shell::project_menu::file_popup(ui.ctx(), anchor, &mut open, t, |ui| {
                if let Some(message) = &unavailable {
                    ui.menu_problem(message);
                    if owner_busy {
                        let why = "Switch to the other NodeCraft window with your window switcher. Its File menu can open or save projects.";
                        focus_owner = item(ui, None, "Focus the other window", None, (!focus_enabled).then_some(why), t).clicked();
                    }
                    ui.separator();
                }
                if let Some(why) = &read_only {
                    ui.menu_warning(why);
                    ui.separator();
                }
                let blocked = unavailable.as_deref();
                let (first, rest) = entries.split_at(2);
                for (id, label, key, icon) in first {
                    if item(ui, *icon, label, *key, blocked, t).clicked() {
                        action = Some(*id);
                    }
                }
                // Up to 16 projects and Clear: the menu scrolls in a short window.
                ui.submenu(Icon::Clock, "Open recent", t.file_menu_width, |ui| {
                    if paths.is_empty() {
                        ui.menu_note("No recent projects");
                    }
                    for path in &paths {
                        let name = Path::new(path)
                            .file_name()
                            .map(|x| x.to_string_lossy().chars().filter(|c| !c.is_control()).take(80).collect::<String>())
                            .unwrap_or_default();
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = t.space_xs;
                            // A long name gives way to its Remove button.
                            let room = egui::vec2(ui.available_width() - t.card_row_height - t.space_xs, t.control_height);
                            let row = controls::MenuRow { icon: Some(Icon::File), name: &name, why_not: blocked, ..Default::default() };
                            if ui.allocate_ui(room, |ui| row.show(ui, t)).inner.clicked() {
                                recent = Some(PathBuf::from(path));
                            }
                            let forget = controls::icon_button(ui, t, Icon::Close, "Remove", None, controls::Size::Panel, false);
                            if forget.on_hover_text("Forget this project; the file stays where it is").clicked() {
                                remove = Some(path.clone());
                            }
                        });
                    }
                    ui.separator();
                    clear = ui
                        .menu_row(Icon::Trash, "Clear recent projects", paths.is_empty().then_some("There are no recent projects to clear"))
                        .on_hover_text("Forget every project in this list; the files stay where they are")
                        .clicked();
                });
                ui.separator();
                for (id, label, key, icon) in rest {
                    if item(ui, *icon, label, *key, blocked, t).clicked() {
                        action = Some(*id);
                    }
                }
                let mut entry = self.entry_rows(ui, &controls, Group::File, t);
                let mut storage = false;
                // What is needed rarely has a menu of its own, so that all of this fits a window 720 high.
                ui.submenu(Icon::Copy, super::shell::project_menu::COPIES, t.file_menu_width, |ui| {
                    let refused = copies.as_ref().err().map(|error| error.message.as_str());
                    save_copy = item(ui, Some(Icon::Copy), "Save a copy…", None, refused, t).clicked();
                    save_results = super::shell::project_menu::results_item(ui, t).clicked();
                    import_folder = item(ui, Some(Icon::Plus), "Import folder…", None, importing.then_some("A folder is being imported"), t)
                        .on_hover_text("Add a folder's files as one Folder card")
                        .clicked();
                    storage = !storage_matters(&controls) && storage_item(ui, &controls, t).clicked();
                    ui.separator();
                    entry = entry.or(self.entry_rows(ui, &controls, Group::Copies, t));
                });
                shared = self.shared_rows(ui, &controls, t, |ui| {
                    log_folder = item(ui, Some(Icon::Open), "Open log folder", None, log_blocked.as_deref(), t).clicked();
                });
                shared.entry = shared.entry.or(entry);
                shared.storage |= storage;
            });
            if !open {
                self.files.menu_open = false;
            }
        }
        if focus_owner {
            match self.session.dispatch("file.focus_owner", &json!({})) {
                Ok(_) => self.notify(NoticeKind::Info, "Asking the window that owns project storage to come forward…"),
                Err(error) => self.notice = self.notices.error(error.message),
            }
        }
        let chosen = action.is_some() || recent.is_some() || import_folder || save_results || save_copy || shared.any() || log_folder;
        let owns = was_open || self.files.menu_open || chosen;
        if chosen || focus_owner {
            self.files.menu_open = false;
        }
        if save_copy {
            self.start_save_copy();
        }
        self.open_chosen(shared, ui.ctx());
        if log_folder {
            self.open_log_folder();
        }
        if save_results {
            self.start_results_save(None);
        }
        if import_folder {
            self.pick_folder(super::folder_import::Target::Middle);
        }
        if let Some(id) = action {
            self.begin_file(id, ui.ctx());
        }
        if let Some(path) = recent
            && self.files.pending.is_none()
            && !self.file_busy(ui.ctx())
        {
            self.open_another(path, ui.ctx());
        }
        if clear || remove.is_some() {
            if clear {
                self.files.projects.recent.clear();
            } else if let Some(path) = remove {
                self.files.projects.forget(&path);
            }
            if let Some(store) = &mut self.store {
                let projects = self.files.projects.clone();
                store.update(|s| s.projects = projects);
                if store.is_read_only() || store.flush().is_err() {
                    self.notice = self.notices.warning("Recent projects could not be saved in settings.");
                }
                self.use_merged();
            }
        }
        owns
    }
}

mod picked;
pub(in crate::app) mod progress;
#[cfg(test)]
mod tests;
