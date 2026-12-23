//! Keeping a copy of a project joined from someone else (`file.save_copy`).
//!
//! A joined window holds the project in memory only: once the sharing ends or the window closes it
//! would be gone. So when either happens to someone who may edit the project, the window asks
//! whether to keep a copy, unless one was saved since the last change. The File menu saves one at
//! any time, from any window.
use super::export::Target;
use super::*;
use crate::controls::{self, Look};

#[derive(Default)]
pub(super) struct KeepCopy {
    /// This window took up a project someone else shared.
    joined: bool,
    /// The revision last saved as a copy.
    kept: Option<u64>,
    /// The files of the project that hadn't come when the sharing ended.
    missing: usize,
    ask: Option<Ask>,
    /// Closes the window once the copy being saved is there.
    then_close: bool,
    /// The person chose to close without a copy, or has one.
    leave: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    /// The sharing ended.
    Ended,
    /// The window is about to close.
    Closing,
}

const TITLE: &str = "Keep a copy of this project?";

impl KeepCopy {
    /// Said instead of why a joined window has no project file.
    pub(super) fn why_no_file(&self) -> Option<String> {
        self.joined.then(|| "This window holds a project someone shared, in memory only. Save a copy to keep it as a file of your own.".into())
    }

    pub(super) fn joined(&mut self) {
        *self = Self { joined: true, ..Self::default() };
    }
}

impl NodeCraftApp {
    /// Whether closing this window would lose a project its person may keep.
    fn copy_wanted(&self) -> bool {
        self.keep_copy.joined
            && !self.session.file_status().available
            && self.session.access().copies().is_ok()
            && self.keep_copy.kept != Some(self.session.revision())
            && self.session.document().canvases().values().any(|canvas| !canvas.nodes().is_empty())
    }

    /// The sharing this window had joined ended, with `missing` files still to come.
    pub(super) fn sharing_left(&mut self, missing: usize) {
        self.keep_copy.missing = missing;
        if self.copy_wanted() {
            self.keep_copy.ask = Some(Ask::Ended);
        }
    }

    /// Asks where to save a copy of the project.
    pub(super) fn start_save_copy(&mut self) {
        self.keep_copy.then_close = false;
        self.pick_copy();
    }

    fn pick_copy(&mut self) {
        if let Err(error) = self.session.access().copies() {
            self.notice = self.notices.error(error.message);
            return;
        }
        let name = file_name(self.session.document().title());
        self.pick_export(Target::File("file.save_copy", json!({})), &name);
    }

    /// The copy of `revision` is there; the words to say so with, after its name.
    pub(super) fn copy_kept(&mut self, ctx: &egui::Context, revision: u64) {
        self.keep_copy.kept = Some(revision);
        self.keep_copy.ask = None;
        if std::mem::take(&mut self.keep_copy.then_close) {
            self.keep_copy.leave = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// What to add about files and shader changes a copy saved now goes without; empty when it has
    /// everything.
    pub(super) fn copy_lacks(&self) -> String {
        let mut lacks = match self.sharing_missing().unwrap_or(self.keep_copy.missing) {
            0 => String::new(),
            1 => " One file hadn't arrived; the cards that use it aren't in the copy.".into(),
            n => format!(" {n} files hadn't arrived; the cards that use them aren't in the copy."),
        };
        if self.unapplied_shader().is_some() {
            lacks.push_str(" The unapplied changes to a custom shader aren't in the copy.");
        }
        lacks
    }

    /// Runs in logic, before craft-quit can end the app: holds a close that would lose the
    /// project until the person has answered.
    pub(super) fn keep_copy_close_request(&mut self, ctx: &egui::Context) {
        if ctx.viewport_id() != egui::ViewportId::ROOT || !ctx.input(|input| input.viewport().close_requested()) {
            return;
        }
        if self.keep_copy.leave || !self.copy_wanted() {
            return;
        }
        self.keep_copy.ask = Some(Ask::Closing);
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        // A native Quit can arrive while hidden; make the question reachable.
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.request_repaint();
    }

    /// The question; whether it is open, which keeps the canvas from the frame's input.
    pub(super) fn keep_copy_question(&mut self, ctx: &egui::Context) -> bool {
        let Some(ask) = self.keep_copy.ask else { return false };
        let t = *self.theme.tokens();
        let id = egui::Id::new("nodecraft.keep_copy");
        let keys = crate::floating::answer_keys(ctx, id, None, crate::floating::Keys::EnterAndEscape);
        let (mut save, mut stay, mut leave) = (keys.enter, keys.escape, false);
        let lacks = self.copy_lacks();
        crate::floating::ask(ctx, id, TITLE, &t, |ui| {
            ui.label(match ask {
                Ask::Ended => "The project isn't shared here any more. It is in this window only, and goes when you close it.",
                Ask::Closing => "This project is in this window only, and goes when you close it. Others who have it keep theirs.",
            });
            if !lacks.is_empty() {
                crate::feedback::remark(ui, &t, crate::feedback::Tone::Warning, lacks.trim_start());
            }
            crate::floating::answers(ui, &t, |ui| {
                save |= controls::button("Save a copy…").look(Look::Primary).show(ui, &t).clicked();
                match ask {
                    Ask::Ended => stay |= controls::button("Not now").look(Look::Quiet).show(ui, &t).clicked(),
                    Ask::Closing => {
                        stay |= controls::button("Cancel").look(Look::Quiet).show(ui, &t).clicked();
                        leave = crate::floating::apart(ui, &t, controls::button("Close without a copy").look(Look::Danger)).clicked();
                    }
                }
            });
        });
        if save || stay || leave {
            self.keep_copy.ask = None;
            ctx.request_repaint();
        }
        if leave {
            self.keep_copy.leave = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if save {
            self.keep_copy.then_close = ask == Ask::Closing;
            self.pick_copy();
        }
        true
    }
}

/// A file name for a project called `title`: its letters, digits, spaces and dashes.
fn file_name(title: &str) -> String {
    let plain: String = title.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { ' ' }).take(80).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}.ncraft", if plain.is_empty() { "Shared project" } else { &plain })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_copy_is_named_after_the_project_without_what_a_file_cant_be_called() {
        for (title, name) in
            [("Sea / storm: 2", "Sea storm 2.ncraft"), ("../..", "Shared project.ncraft"), ("", "Shared project.ncraft"), ("Möwen", "Möwen.ncraft")]
        {
            assert_eq!(super::file_name(title), name);
        }
    }
}
