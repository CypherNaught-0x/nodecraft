//! Starting a new project in this window (`file.new`, #1226): what is asked before the open one goes,
//! and what is said about what still waits for it. The desktop and the browser ask in the same words;
//! only the desktop can offer to save on the way.
use super::*;
use crate::controls::{self, Look};
use crate::feedback::{Tone, remark};
use nodecraft_engine::run_host::LeftFor;

/// The project a new one is about to replace.
pub(super) struct Before {
    /// It has work no file holds.
    pub unsaved: bool,
    /// It has a file, so it can be opened again.
    pub saved: bool,
    pub left: LeftFor,
    /// It is shared live, and whether from this window.
    pub shared: Option<bool>,
}

/// What the person answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Save,
    /// Go on without this project's unsaved changes, if it has any.
    Go,
    Stay,
}

/// What waits for `project` once another is open, if anything does.
pub(super) fn waiting(left: LeftFor, project: &str) -> Option<String> {
    let count = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
    let parts: Vec<String> = [
        (left.jobs > 0).then(|| count(left.jobs, "job is still running", "jobs are still running")),
        (left.held > 0).then(|| count(left.held, "result is held", "results are held")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        return None;
    }
    let what = if left.jobs.saturating_add(left.held) == 1 { "the result on its card" } else { "the results on their cards" };
    Some(format!("{} for {project}. Open it again to put {what}.", parts.join(" and ")))
}

impl Before {
    pub(super) fn asks(&self) -> bool {
        self.unsaved || self.shared.is_some()
    }

    fn title(&self) -> &'static str {
        match self.shared {
            _ if self.unsaved => "Save changes before starting a new project?",
            Some(false) => "Leave the shared project?",
            Some(true) => "Stop sharing and start a new project?",
            // The sharing ended, or the changes were saved, while the question was up.
            None => "Start a new project?",
        }
    }

    /// `can_save`: saving is one of the answers. `edited`: it changed since this was first asked.
    fn words(&self, can_save: bool, edited: bool) -> String {
        let since = if edited { ", those made since this question opened included" } else { "" };
        match self.shared {
            _ if self.unsaved && can_save => format!("Save keeps the current project. Discard starts a new one without saving these changes{since}."),
            _ if self.unsaved => format!("Start a new project? This project's unsaved changes will be lost{since}."),
            Some(false) => "A new project takes its place in this window. The others keep working on it.".to_owned(),
            Some(true) => "A new project takes this one's place in this window. The others keep the project as it is now.".to_owned(),
            None => "A new project takes this one's place in this window. This one has no unsaved changes.".to_owned(),
        }
    }

    /// What waits for this project, and that it needs a file for that.
    fn waits(&self) -> Option<String> {
        let mut waiting = waiting(self.left, "this project")?;
        if !self.saved {
            waiting.push_str(" It has no file yet: save it, or it can't be opened again.");
        }
        Some(waiting)
    }

    /// What going on also means, when the words above don't say it.
    fn also(&self) -> Vec<String> {
        let mut also = Vec::new();
        match self.shared {
            Some(true) if self.unsaved => also.push("This project is shared live. A new one ends that; the others keep the project as it is now.".to_owned()),
            Some(false) if self.unsaved => also.push("This project is shared with you live. A new one leaves it; the others keep working on it.".to_owned()),
            _ => {}
        }
        also.extend(self.waits());
        also
    }
}

/// A project that another one is about to take the place of.
#[derive(Clone, Copy)]
pub(super) struct Leaving {
    project: nodecraft_types::ProjectId,
    /// It has a file, so it can be opened again.
    saved: bool,
}

impl NodeCraftApp {
    /// Whether a card, a sheet or the bulk panel holds an edit that isn't in the project yet.
    pub(super) fn fields_uncommitted(&self) -> bool {
        self.editors.values().any(EditorState::has_uncommitted) || self.bulk.has_uncommitted() || self.sheet_drafts_pending()
    }

    /// Whether another project can take this one's place without losing what is typed here and isn't in
    /// the project: a field's edit, or what is in a panel. Else a notice says what comes first. `doing` is
    /// what was asked for, as "opening a project".
    pub(super) fn ready_to_leave(&mut self, ctx: &egui::Context, doing: &str) -> bool {
        if self.fields_uncommitted() {
            self.notice = self.notices.warning(format!("Finish or discard the current field edits before {doing}."));
            return false;
        }
        self.panels_applied() && self.commit_mesh_views(ctx, true)
    }

    /// The open project as `file.new` would leave it, which has work no file holds if `unsaved`.
    pub(super) fn before_new(&self, unsaved: bool) -> Before {
        Before {
            unsaved,
            saved: self.session.file_status().location.is_some(),
            left: self.runs.as_ref().map(|runs| runs.left_for(self.session.document().id())).unwrap_or_default(),
            shared: self.shared_from_here(),
        }
    }

    pub(super) fn leaving(&self) -> Leaving {
        Leaving { project: self.session.document().id(), saved: self.session.file_status().location.is_some() }
    }

    /// Says in a question about opening another project what waits for this one. Its runs go on.
    pub(super) fn remark_waiting(&self, ui: &mut egui::Ui, t: &Tokens) {
        if let Some(waiting) = self.before_new(true).waits() {
            remark(ui, t, Tone::Warning, waiting);
        }
    }

    /// What waits for the project `left`, now that another is open in its place. The same one opened again
    /// gets its results as they come.
    pub(super) fn waits_for(&self, left: Leaving) -> Option<String> {
        if !left.saved || self.session.document().id() == left.project {
            return None;
        }
        waiting(self.runs.as_ref()?.left_for(left.project), "the project before")
    }

    /// Asks before a new project takes this one's place. Escape keeps this one; Enter answers nothing.
    pub(super) fn ask_before_new(&self, ctx: &egui::Context, before: &Before, can_save: bool, edited: bool) -> Option<Answer> {
        let t = *self.theme.tokens();
        let id = egui::Id::new("nodecraft.new_project.confirm");
        let keys = crate::floating::answer_keys(ctx, id, None, crate::floating::Keys::EscapeOnly);
        let mut answer = keys.escape.then_some(Answer::Stay);
        let title = if can_save || !before.unsaved { before.title() } else { "Unsaved changes" };
        crate::floating::ask(ctx, id, title, &t, |ui| {
            ui.label(egui::RichText::new(before.words(can_save, edited)).color(t.text));
            for also in before.also() {
                remark(ui, &t, Tone::Warning, also);
            }
            crate::floating::answers(ui, &t, |ui| {
                let mut choose = |clicked: bool, chosen: Answer| {
                    if clicked {
                        answer = Some(chosen);
                    }
                };
                if before.unsaved && can_save {
                    choose(controls::button("Save").look(Look::Primary).show(ui, &t).clicked(), Answer::Save);
                } else if before.unsaved {
                    choose(controls::button("Discard and start new").look(Look::DangerFinal).show(ui, &t).clicked(), Answer::Go);
                } else {
                    choose(controls::button("Start new project").look(Look::Primary).show(ui, &t).clicked(), Answer::Go);
                }
                choose(controls::button("Cancel").look(Look::Quiet).show(ui, &t).clicked(), Answer::Stay);
                if before.unsaved && can_save {
                    choose(crate::floating::apart(ui, &t, controls::button("Discard").look(Look::Danger)).clicked(), Answer::Go);
                }
            });
        });
        answer
    }

    /// Puts a new project in this one's place, which everything that had to be asked about has been.
    /// `discard`: its unsaved changes may go.
    pub(super) fn start_new_project(&mut self, discard: bool) -> bool {
        let (left, saved) = (self.before_new(false).left, self.session.file_status().location.is_some());
        if let Err(error) = self.session.dispatch("file.new", &json!({"discard_dirty": discard})) {
            self.notice = self.notices.error(error.message);
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.keep_copy = Default::default();
        }
        let shared = self.leave_sharing();
        self.kept_opened();
        let said: Vec<String> =
            shared.then(|| "Live sharing stopped.".to_owned()).into_iter().chain(waiting(left, "the project before").filter(|_| saved)).collect();
        self.notice = if said.is_empty() { None } else { self.notices.notify(NoticeKind::Info, format!("This is a new project. {}", said.join(" "))) };
        true
    }
}

#[cfg(test)]
mod tests;
