//! One background file at a time, including numbered Export All continuations; a deck's slides
//! are one job that writes them all.
use super::{MAX_NUMBERS, NodeCraftApp, empty_boxes, font_notice, gap_notice, numbered};
use crate::app::notices::NoticeKind;
use crate::type_roles::Role;
use nodecraft_engine::export_job::{ExportPhase, ExportProgress, ExportResult, ExportWatch};
use nodecraft_types::ProjectId;
use serde_json::{Value as Json, json};
use std::{collections::VecDeque, path::PathBuf, sync::Arc};

struct Item {
    command: &'static str,
    params: Json,
    base: String,
    attempts: usize,
}
struct Current {
    id: u64,
    watch: ExportWatch,
    item: Item,
    name: String,
}
pub(super) struct Work {
    session: Arc<()>,
    project: ProjectId,
    folder: Option<PathBuf>,
    /// One job writes every file: how many there are and were written is in its status.
    together: bool,
    files: VecDeque<Item>,
    current: Option<Current>,
    next: usize,
    total: usize,
    written: usize,
    failed: Option<String>,
    /// What became of the recipes, when the person asked for them.
    recipes: crate::app::recipe::Tally,
    single_name: String,
    cancel_requested: bool,
    /// It is a backup (`backup.create`): what is said of it beyond its name.
    backup: Option<String>,
    /// It is a copy of the project, as of this revision (`file.save_copy`).
    copy_of: Option<u64>,
    /// Sources drawn as empty boxes, text layers drawn with another font, and those with
    /// characters no font has, in the files written (`deck.export`).
    boxes: usize,
    fonts: usize,
    gaps: usize,
}
pub(super) fn short_name(path: &std::path::Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().chars().take(80).collect()).unwrap_or_default()
}
impl Work {
    pub(super) fn file(app: &NodeCraftApp, command: &'static str, params: Json, path: PathBuf) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let backup = (command == "backup.create").then(|| if params["project"] == json!(true) { app.copy_lacks() } else { String::new() });
        #[cfg(target_arch = "wasm32")]
        let backup = None;
        Self {
            session: app.session.view_identity(),
            project: app.session.document().id(),
            folder: None,
            together: false,
            files: VecDeque::from([Item { command, params, base: short_name(&path), attempts: 0 }]),
            current: None,
            next: 1,
            total: 1,
            written: 0,
            failed: None,
            recipes: Default::default(),
            single_name: short_name(&path),
            cancel_requested: false,
            backup,
            copy_of: (command == "file.save_copy").then(|| app.session.revision()),
            boxes: 0,
            fonts: 0,
            gaps: 0,
        }
    }
    pub(super) fn folder(app: &NodeCraftApp, command: &'static str, files: Vec<(Json, String)>, folder: PathBuf) -> Self {
        Self {
            session: app.session.view_identity(),
            project: app.session.document().id(),
            folder: Some(folder),
            together: false,
            total: files.len(),
            files: files.into_iter().map(|(params, base)| Item { command, params, base, attempts: 0 }).collect(),
            current: None,
            next: 1,
            written: 0,
            failed: None,
            recipes: Default::default(),
            single_name: String::new(),
            cancel_requested: false,
            backup: None,
            copy_of: None,
            boxes: 0,
            fonts: 0,
            gaps: 0,
        }
    }
    /// A deck's slides as images in `folder`, which `params` name.
    pub(super) fn slides(app: &NodeCraftApp, params: Json, folder: PathBuf) -> Self {
        let into = short_name(&folder);
        Self { folder: Some(folder), together: true, ..Self::file(app, "deck.export_images", params, into.into()) }
    }
    fn failed(&mut self, name: &str, message: String) {
        self.failed.get_or_insert_with(|| if self.folder.is_some() && !self.together { format!("{name}: {message}") } else { message });
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn watch(&self) -> Option<ExportWatch> {
        self.current.as_ref().map(|current| current.watch.clone())
    }
    fn retry(&mut self, item: Item) {
        if self.cancel_requested {
            return;
        }
        if item.attempts < MAX_NUMBERS {
            self.files.push_front(item);
        } else {
            self.failed(&item.base, "no free number left for it".into());
        }
    }
    fn cancel(&mut self) {
        self.cancel_requested = true;
        self.files.clear();
    }
    fn settle(&mut self, current: Current, outcome: Option<ExportResult>) -> bool {
        if self.together
            && let Some(progress) = current.watch.status().progress
        {
            self.count(&progress, outcome.as_ref());
        }
        self.settle_outcome(current.item, &current.name, outcome)
    }
    /// Takes the counts of the one job that writes every file. A finished one lists its files; one
    /// that was cancelled or broke off only counts them.
    fn count(&mut self, progress: &ExportProgress, outcome: Option<&ExportResult>) {
        self.total = progress.total as usize;
        if !matches!(outcome, Some(ExportResult::Exported { .. })) {
            self.written = progress.written as usize;
            self.recipes.left(progress.recipes_left as usize);
        }
    }
    fn settle_outcome(&mut self, item: Item, name: &str, outcome: Option<ExportResult>) -> bool {
        match outcome {
            Some(ExportResult::Exported { details, .. }) => {
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(backup) = &mut self.backup {
                    backup.push_str(&crate::app::backup::left_out(&details));
                }
                self.recipes.add_entry(&details);
                self.recipes.add_entries(details.get("files"));
                let files = details.get("files").and_then(Json::as_array).map_or(1, Vec::len);
                self.written = self.written.saturating_add(files);
                if let Some(slide) = details.get("failed").and_then(|failed| failed.get(0)) {
                    let number = slide.get("number").and_then(Json::as_u64).unwrap_or(0);
                    let message = slide.get("message").and_then(Json::as_str).unwrap_or("it couldn't be exported");
                    self.failed("", format!("slide {number}: {message}"));
                }
                let listed = |field: &str| details.get(field).and_then(Json::as_array).map_or(0, Vec::len);
                self.boxes = self.boxes.saturating_add(listed("missing"));
                self.fonts = self.fonts.saturating_add(listed("font_fallbacks"));
                self.gaps = self.gaps.saturating_add(listed("missing_characters"));
            }
            Some(ExportResult::Cancelled) => self.cancel(),
            _ if self.cancel_requested => {}
            Some(ExportResult::Failed { name_taken: true, .. }) if self.folder.is_some() && !self.together => self.retry(item),
            Some(ExportResult::Failed { error, .. }) => self.failed(name, error.message),
            _ => self.failed(name, "The export result is no longer available; export again.".into()),
        }
        self.cancel_requested
    }
    /// The kind of [`Work::notice`]: a cancel is information, a failure before any file was
    /// written an error, a failure after some a warning, and the rest a success.
    fn notice_kind(&self) -> NoticeKind {
        match &self.failed {
            _ if self.cancel_requested => NoticeKind::Info,
            // A single file can still be written after `failed` says the project changed.
            Some(_) if self.written == 0 => NoticeKind::Error,
            Some(_) => NoticeKind::Warning,
            None if self.recipes.failed() || self.backup.as_ref().is_some_and(|left_out| !left_out.is_empty()) => NoticeKind::Warning,
            None => NoticeKind::Success,
        }
    }
    fn notice(&self) -> String {
        if self.cancel_requested && self.backup.is_some() {
            return "Backing up was cancelled; no file was written.".into();
        }
        if self.cancel_requested {
            return if self.folder.is_none() || (self.together && self.written == 0) {
                "Export cancelled; no file was written.".into()
            } else {
                let recipes = self.recipes.sentence(false);
                format!("Export cancelled after {} of {} files; completed files were kept.{recipes}", self.written, self.total)
            };
        }
        let text = match &self.failed {
            Some(why) if self.folder.is_none() || (self.together && self.written == 0) => why.clone(),
            Some(why) => format!("Exported {} of {} files; {why}", self.written, self.total),
            None if let Some(left_out) = &self.backup => format!("Backed up as {}.{left_out}", self.single_name),
            None if self.copy_of.is_some() => format!("Saved a copy as {}.", self.single_name),
            None if self.folder.is_none() => format!("Exported {}.", self.single_name),
            None => format!("Exported {} files.", self.written),
        };
        // What became of the files that were written holds whatever stopped the rest.
        let more = [self.recipes.sentence(self.folder.is_none()), empty_boxes(self.boxes), font_notice(self.fonts), gap_notice(self.gaps)].concat();
        let end = if more.is_empty() || text.ends_with(['.', '!', '?', '\u{2026}']) { "" } else { "." };
        format!("{text}{end}{more}")
    }
}
impl NodeCraftApp {
    pub(super) fn poll_export_work(&mut self, ctx: &egui::Context) {
        let Some(mut work) = self.exports.work.take() else { return };
        if !Arc::ptr_eq(&work.session, &self.session.view_identity()) {
            // Retain the old receipt until cleanup, including when Quit arrives in the new
            // Session. Numeric ids may collide; never cancel a new Session's different job.
            work.files.clear();
            work.failed.get_or_insert("Another project opened; no remaining files were started.".into());
        }
        let project_changed = work.project != self.session.document().id();
        if project_changed {
            work.files.clear();
            work.failed.get_or_insert("The project changed; no remaining files were started.".into());
            if let Some(current) = &work.current
                && self.session.export_watch().is_some_and(|watch| watch.same_job(&current.watch))
            {
                let _ = self.session.dispatch("export.cancel", &json!({"id":current.id}));
            }
        }
        if let Some(current) = work.current.take() {
            let status = Some(current.watch.status());
            if self.exports.pointer_owned || status.as_ref().is_some_and(|status| status.result.is_none()) {
                work.current = Some(current);
                self.exports.work = Some(work);
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return;
            }
            if work.settle(current, status.and_then(|status| status.result)) {
                self.notify(work.notice_kind(), work.notice());
                return;
            }
        }
        if project_changed {
            // A racing occupied-name result must not requeue work from the old project.
            work.files.clear();
        }
        let Some(mut item) = work.files.pop_front() else {
            let (kind, notice) = (work.notice_kind(), work.notice());
            #[cfg(not(target_arch = "wasm32"))]
            let notice = match work.copy_of.filter(|_| kind == NoticeKind::Success) {
                Some(revision) => {
                    let lacks = self.copy_lacks();
                    self.copy_kept(ctx, revision);
                    notice + &lacks
                }
                None => notice,
            };
            self.notify(kind, notice);
            return;
        };
        let name = if let Some(folder) = work.folder.as_ref().filter(|_| !work.together) {
            let name = numbered(&item.base, work.next);
            work.next = work.next.saturating_add(1);
            item.attempts = item.attempts.saturating_add(1);
            item.params["path"] = json!(folder.join(&name));
            name
        } else {
            item.base.clone()
        };
        item.params["background"] = json!(true);
        if let Some(runner) = &self.exports.runner {
            self.session.set_export_runner(Arc::clone(runner));
        }
        match self.session.dispatch(item.command, &item.params) {
            Ok(reply) => {
                work.copy_of = work.copy_of.map(|_| self.session.revision());
                if let Some(id) = reply.get("pending").and_then(Json::as_u64) {
                    if let Some(watch) = self.session.export_watch().filter(|watch| watch.status().id == id) {
                        work.current = Some(Current { id, watch, item, name });
                    } else {
                        work.failed(&name, "The export worker receipt is unavailable.".into());
                    }
                } else {
                    work.failed(&name, "The export worker did not return a receipt.".into());
                }
            }
            Err(error) => work.failed(&name, error.message),
        }
        self.exports.work = Some(work);
        ctx.request_repaint();
    }

    /// A small non-modal progress area owns only its pointer gestures; the rest of the canvas
    /// stays available while authentication, copying and filesystem sync happen on the worker.
    pub(in crate::app) fn export_overlay(&mut self, ctx: &egui::Context) -> bool {
        if !ctx.input(|i| i.pointer.primary_down() || i.pointer.any_released()) {
            self.exports.pointer_owned = false;
        }
        let Some(work) = &self.exports.work else {
            self.exports.rect = egui::Rect::NOTHING;
            return self.exports.pointer_owned;
        };
        let Some(current) = &work.current else { return self.exports.pointer_owned };
        let status = current.watch.status();
        let same_job = self.session.export_watch().is_some_and(|watch| watch.same_job(&current.watch));
        let t = self.theme.tokens();
        let other_owner = crate::canvas::text_input_focused(ctx)
            || egui::Popup::is_any_open(ctx)
            || self.keys.open
            || self.palette.is_some()
            || self.turn_into.is_some()
            || self.drag.is_some()
            || self.wiring.is_some()
            || self.reordering.is_some()
            || self.marquee.is_some()
            || self.navigation.pointer_owned
            || self.comments.drag.is_some()
            || self.comments.gesture_cancelled
            || self.drop_pointer_owned();
        let mut cancel = false;
        let (anchor, offset) = if self.deck_editor.is_some() {
            // The slide editor's lists and buttons fill its top; below the slide there is room.
            (egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -t.card_padding))
        } else if self.timeline_editor.is_some() {
            // This editor owns the top-left title and list, and its tracks the bottom. Keep the shared
            // non-modal export controls in its otherwise blank center below the toolbar.
            (egui::Align2::CENTER_TOP, egui::vec2(0.0, t.toolbar_height + t.card_padding))
        } else {
            (egui::Align2::LEFT_TOP, egui::vec2(t.card_padding, t.card_padding))
        };
        let shown = egui::Area::new(egui::Id::new("background_export")).order(egui::Order::Foreground).anchor(anchor, offset).show(ctx, |ui| {
            crate::theme::bar_frame(t).show(ui, |ui| {
                // As wide whatever it says: where it is anchored follows from how wide it was.
                ui.set_width(t.card_width.min((ctx.content_rect().width() - t.navigation_margin * 4.0).max(t.control_height)));
                ui.spacing_mut().item_spacing.y = t.space_xs;
                let quiet = |ui: &mut egui::Ui, words: String| ui.add(egui::Label::new(Role::Hint.text(words, t.text_muted)).wrap());
                let what = if work.backup.is_some() { "backup" } else { "export" };
                let phase = match status.phase {
                    _ if !same_job && status.result.is_none() => "Cancelling previous export…",
                    phase if !status.cancellable && phase != ExportPhase::Finishing && phase != ExportPhase::Completed => &format!("Cancelling {what}…"),
                    ExportPhase::Queued => &format!("Preparing {what}…"),
                    ExportPhase::Checking if work.backup.is_some() => "Reading your project and libraries…",
                    ExportPhase::Checking => "Checking result bytes…",
                    ExportPhase::Drawing => "Drawing slides…",
                    ExportPhase::Writing => &format!("Writing {what}…"),
                    ExportPhase::Finishing => &format!("Finishing {what}…"),
                    ExportPhase::Completed => "Export finished",
                };
                ui.label(Role::Name.text(phase, t.text));
                quiet(
                    ui,
                    if work.together {
                        format!("Images into {}", current.name)
                    } else {
                        format!("{} ({} of {})", current.name, work.written.saturating_add(1), work.total)
                    },
                );
                if let (ExportPhase::Drawing, Some(progress)) = (status.phase, &status.progress)
                    && progress.total > 1
                {
                    quiet(ui, format!("Slide {} of {}", progress.completed.saturating_add(1).min(progress.total), progress.total));
                }
                if let Some(progress) = &status.archive {
                    quiet(
                        ui,
                        format!(
                            "{}: {} of {} · {} of {} bytes copied",
                            if work.backup.is_some() { "Files" } else { "Media" },
                            progress.completed_media,
                            progress.total_media,
                            progress.copied_bytes,
                            progress.total_bytes
                        ),
                    );
                }
                ui.add_space(t.space_xs);
                let why_not = match (status.cancellable, same_job) {
                    (_, false) => Some("The previous project is releasing its export files."),
                    (false, true) => Some("The export is finishing or has completed; it can no longer be cancelled."),
                    (true, true) => other_owner.then_some("Finish the current text edit, menu or canvas gesture before cancelling."),
                };
                let button = crate::controls::button(format!("Cancel {what}")).size(crate::controls::Size::Card).enabled(why_not).show(ui, t);
                cancel = button.clicked()
                    && ui.input(|i| {
                        i.events.iter().all(|event| {
                            !matches!(event,
                    egui::Event::PointerButton {pos,button:egui::PointerButton::Primary,pressed:false,..} if !button.rect.contains(*pos))
                        })
                    });
                if status.phase == ExportPhase::Finishing {
                    quiet(ui, "Finishing cannot be cancelled.".to_owned());
                }
            });
        });
        self.exports.rect = shown.response.rect;
        if !other_owner && ctx.input(|i| i.events.iter().any(|event| matches!(event,egui::Event::PointerButton {pos,button:egui::PointerButton::Primary,pressed:true,..} if self.exports.rect.contains(*pos)))) {
            self.exports.pointer_owned=true;
        }
        let id = current.id;
        if cancel {
            match self.session.dispatch("export.cancel", &json!({"id":id})) {
                Ok(_) => {
                    let backup = self.exports.work.as_ref().is_some_and(|work| work.backup.is_some());
                    if let Some(work) = &mut self.exports.work {
                        work.cancel();
                    }
                    self.notice = Some(if backup { "Cancelling backup…" } else { "Cancelling export…" }.into());
                }
                Err(error) => self.notice = self.notices.error(error.message),
            }
        }
        self.exports.pointer_owned
            || (!other_owner && ctx.input(|i| !i.pointer.primary_down() && i.pointer.hover_pos().is_some_and(|pos| self.exports.rect.contains(pos))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> Item {
        Item { command: "history.export", params: json!({}), base: "result.txt".into(), attempts: 1 }
    }

    fn work() -> Work {
        Work {
            session: Arc::new(()),
            project: ProjectId::from_bytes([1; 16]),
            folder: Some(PathBuf::from("public-export")),
            together: false,
            files: VecDeque::from([item()]),
            current: None,
            next: 2,
            total: 3,
            written: 1,
            failed: None,
            recipes: Default::default(),
            single_name: String::new(),
            cancel_requested: false,
            backup: None,
            copy_of: None,
            boxes: 0,
            fonts: 0,
            gaps: 0,
        }
    }

    /// Files a job left behind are named in the notice, whether it was cancelled or broke off.
    #[test]
    fn a_job_that_did_not_finish_still_says_how_many_files_it_wrote() {
        let broke = || ExportResult::Failed { error: nodecraft_types::Error::new(nodecraft_types::ErrorKind::Internal, "It stopped."), name_taken: false };
        for (outcome, written, says) in [
            (ExportResult::Cancelled, 2, "Export cancelled after 2 of 3 files; completed files were kept."),
            (ExportResult::Cancelled, 0, "Export cancelled; no file was written."),
            (broke(), 2, "Exported 2 of 3 files; It stopped."),
            (broke(), 0, "It stopped."),
        ] {
            let mut work = Work { together: true, total: 1, written: 0, files: VecDeque::new(), ..work() };
            work.count(&ExportProgress { completed: written, total: 3, written, failed: 0, recipes_left: 0 }, Some(&outcome));
            work.settle_outcome(item(), "", Some(outcome));
            assert_eq!(work.notice(), says);
        }
    }

    /// What happened to the recipes of the files that were written is said although others weren't.
    #[test]
    fn a_partly_done_or_cancelled_export_still_says_what_became_of_the_recipes() {
        let left = " 1 recipe file with a new image\u{2019}s name was already there. It may describe another image.";
        let written = || ExportResult::Exported { bytes: 1, details: json!({"old_recipe": "left"}).as_object().cloned().unwrap() };
        let full =
            || ExportResult::Failed { error: nodecraft_types::Error::new(nodecraft_types::ErrorKind::Internal, "not enough disk space"), name_taken: false };
        // One file after another.
        let mut one = Work { written: 0, ..work() };
        one.settle_outcome(item(), "result-1.txt", Some(written()));
        one.settle_outcome(item(), "result-2.txt", Some(full()));
        assert_eq!(one.notice(), format!("Exported 1 of 3 files; result-2.txt: not enough disk space.{left}"));
        let mut stopped = Work { written: 0, ..work() };
        stopped.settle_outcome(item(), "result-1.txt", Some(written()));
        stopped.cancel();
        assert_eq!(stopped.notice(), format!("Export cancelled after 1 of 3 files; completed files were kept.{left}"));

        // A deck's images, one job: its files say it, and its count when it was cancelled.
        let deck = || Work { together: true, total: 1, written: 0, files: VecDeque::new(), ..work() };
        let details = json!({"files": [{"slide": "a", "file": "Talk-1.png", "old_recipe": "left"}, {"slide": "b", "file": "Talk-2.png"}]});
        let mut done = deck();
        done.settle_outcome(item(), "", Some(ExportResult::Exported { bytes: 2, details: details.as_object().cloned().unwrap() }));
        assert_eq!((done.notice(), done.notice_kind()), (format!("Exported 2 files.{left}"), NoticeKind::Warning));
        let mut stopped = deck();
        stopped.count(&ExportProgress { completed: 2, total: 3, written: 2, failed: 0, recipes_left: 1 }, Some(&ExportResult::Cancelled));
        stopped.settle_outcome(item(), "", Some(ExportResult::Cancelled));
        assert_eq!(stopped.notice(), format!("Export cancelled after 2 of 3 files; completed files were kept.{left}"));
    }

    #[test]
    fn accepted_batch_cancel_never_retries_a_racing_name_conflict() {
        let mut work = work();
        work.cancel();
        assert!(work.settle_outcome(
            item(),
            "result-1.txt",
            Some(ExportResult::Failed { error: nodecraft_types::Error::new(nodecraft_types::ErrorKind::Conflict, "name taken"), name_taken: true })
        ));
        assert!(work.files.is_empty(), "cancellation must not restart the numbered queue");
        assert_eq!(work.next, 2);
        assert_eq!(work.written, 1);
        assert_eq!(work.notice(), "Export cancelled after 1 of 3 files; completed files were kept.");
    }
}
