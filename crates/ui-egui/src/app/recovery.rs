//! Offering unsaved work back after an unclean exit (#408). At startup a journal holding work
//! is kept aside (`keep_aside`, off the UI thread, #1053); here the person decides: **Recover** adopts the
//! replayed project at the file its session had open (restored in the background and
//! checkpointed, unsaved; a failure or cancellation asks again, #367), **Start
//! from last save** opens that file as last saved in the background (#367), then drops only the
//! selected copy, and only once the open has succeeded. Nothing is lost silently: the
//! kept copy stays on disk until the recovered work is saved (so quitting first, or crashing
//! again, offers it again next time), a damaged journal offers what could be replayed and says
//! so, and one that can't be read is left where it is, with its name.
use super::{NodeCraftApp, NoticeKind, storage};
use crate::theme::Tokens;
use nodecraft_format::{Snapshot, StorageLocation};
use std::path::{Path, PathBuf};

/// What a kept journal held.
pub struct Found {
    pub snapshot: Snapshot,
    pub title: String,
    /// Edits replayed after its checkpoint.
    pub changes: u64,
    /// Replay stopped before an incomplete or damaged record.
    pub damaged: bool,
}

/// The question put to the person at startup.
pub struct RecoveryOffer {
    /// The kept copy of the journal.
    pub kept: PathBuf,
    /// The project file its session had open, if it had one.
    pub location: Option<PathBuf>,
    /// What it held, or why it can't be replayed.
    pub found: Result<Found, String>,
    /// The live document over which this question was attached.
    offered_over: Option<nodecraft_engine::session::DocumentLineage>,
}

impl RecoveryOffer {
    /// Reads and replays the kept journal at `kept`.
    pub fn read(kept: PathBuf) -> Self {
        let replayed = storage::replay_kept(&kept);
        Self::from_replay(kept, replayed)
    }

    /// The question about `kept`, from a replay already made of the same bytes (#1053: the
    /// startup keep-aside replays the live journal to decide whether to keep it, and the copy
    /// it keeps is byte for byte that journal, so it isn't replayed again).
    pub(super) fn from_replay(kept: PathBuf, replayed: Result<nodecraft_format::journal::Recovered, nodecraft_types::Error>) -> Self {
        let found = replayed.map_err(|error| error.message).map(|recovered| Found {
            title: recovered.snapshot.project.title().to_owned(),
            changes: recovered.applied,
            damaged: recovered.damage.is_some() || recovered.truncated_tail,
            snapshot: recovered.snapshot,
        });
        Self { location: storage::recorded_location(&kept), kept, found, offered_over: None }
    }

    /// The question about an earlier copy that still replays (work recovered and never saved),
    /// newest slot first, stopping at `cancel` (#1053: off the UI thread, so a long run of
    /// damaged copies never holds the window). Each replay copies its checkpoint into the
    /// private workspace, so each is charged against `probe` first (#367), as the live
    /// journal's is. `Err` when cancelled, or when a copy's replay wouldn't fit: the scan stops
    /// there, and the copies stay to be offered another time.
    pub(super) fn earlier(
        recovery: &Path,
        cancel: &nodecraft_format::asset_source::TransferCancel,
        probe: &dyn Fn() -> nodecraft_format::space::SpaceProbe,
    ) -> Result<Option<Self>, nodecraft_types::Error> {
        let mut copies = storage::kept_journals(recovery);
        while let Some(candidate) = copies.pop() {
            cancel.check()?;
            if let Ok(bytes) = std::fs::metadata(&candidate).map(|metadata| metadata.len())
                && bytes > 0
            {
                nodecraft_format::space::SpaceInventory::replay_journal(bytes)?.check(&probe())?;
            }
            let replayed = storage::replay_kept_with(&candidate, cancel);
            if let Err(error) = &replayed
                && nodecraft_format::asset_source::TransferCancel::is_cancellation(error)
            {
                return Err(error.clone());
            }
            if replayed.is_ok() {
                return Ok(Some(Self::from_replay(candidate, replayed)));
            }
        }
        Ok(None)
    }

    /// The question to ask at startup, if any: about `kept` (the journal this launch kept
    /// aside), or else an earlier copy that still replays (work recovered and never
    /// saved). Copies that can't be replayed were shown once and are left for the person.
    pub fn at_startup(recovery: &Path, kept: Option<PathBuf>) -> Option<Self> {
        let mut copies = storage::kept_journals(recovery);
        let offer = match kept {
            Some(kept) => {
                copies.retain(|copy| *copy != kept);
                Self::read(kept)
            }
            None => loop {
                let candidate = copies.pop()?;
                let offer = Self::read(candidate);
                if offer.found.is_ok() {
                    break offer;
                }
            },
        };
        Some(offer)
    }

    fn kept_name(&self) -> String {
        self.kept.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    /// Resolve only the copy explicitly offered. Other snapshots are not proven ancestors.
    fn remove_selected(&self) -> std::io::Result<()> {
        match std::fs::remove_file(&self.kept) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        if let Err(error) = std::fs::remove_file(storage::location_file(&self.kept))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("recovery: a removed copy's location record couldn't be removed: {error}");
        }
        Ok(())
    }
}

/// A recovered copy is released only by an actual save of this adopted document.
pub(super) struct RecoveredWork {
    offer: RecoveryOffer,
    lineage: nodecraft_engine::session::DocumentLineage,
}

/// The person's choice.
enum Choice {
    Recover,
    StartFromLastSave,
    /// Close the notice about a journal that can't be replayed; the file stays.
    Keep,
}

fn flag(value: &serde_json::Value, key: &str) -> bool {
    value.get(key).and_then(serde_json::Value::as_bool) == Some(true)
}

fn quoted(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        return "an untitled project".to_owned();
    }
    // A title from an untrusted file stays one readable line.
    let short: String = title.chars().filter(|c| !c.is_control()).take(80).collect();
    if short.chars().count() < title.chars().count() { format!("“{short}…”") } else { format!("“{short}”") }
}

impl NodeCraftApp {
    /// At startup, with storage over `journal`: asks about unsaved work (`kept`, this launch's
    /// copy of it, or work recovered earlier and never saved) and records the open file.
    pub(super) fn attach_recovery(&mut self, journal: PathBuf, kept: Option<PathBuf>) {
        if self.session.file_status().available {
            self.recovery = RecoveryOffer::at_startup(&journal, kept);
            if let Some(offer) = &mut self.recovery {
                offer.offered_over = Some(self.session.document_lineage());
            }
            self.recovery_journal = Some(journal);
        }
    }

    /// [`Self::attach_recovery`] with the question the startup keep-aside already worked out
    /// off the UI thread (#1053).
    pub(super) fn attach_recovery_offer(&mut self, journal: PathBuf, offer: Option<RecoveryOffer>) {
        if self.session.file_status().available {
            self.recovery = offer;
            if let Some(offer) = &mut self.recovery {
                offer.offered_over = Some(self.session.document_lineage());
            }
            self.recovery_journal = Some(journal);
        }
    }

    /// The startup question, while one is pending. It's modal: the canvas waits for the answer,
    /// and no key or drop reaches it meanwhile.
    pub(super) fn recovery_dialog(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(offer) = &self.recovery else {
            return;
        };
        // A background open (at startup, say) owns the window until it settles; its progress
        // window takes the input meanwhile, and the question is asked once it has finished.
        if self.session.file_status().operation.is_some() {
            return;
        }
        let mut choice = None;
        egui::Modal::new(egui::Id::new("recovery_offer")).show(ctx, |ui| {
            ui.set_max_width(t.dialog_width);
            ui.heading("Recover unsaved work?");
            match &offer.found {
                Ok(found) => {
                    let file = offer.location.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
                    let title = file.clone().unwrap_or_else(|| quoted(&found.title));
                    let what = match found.changes {
                        0 => format!("Unsaved work on {title} can be recovered."),
                        1 => format!("1 unsaved change to {title} can be recovered."),
                        n => format!("{n} unsaved changes to {title} can be recovered."),
                    };
                    ui.label(format!("NodeCraft didn't close cleanly last time. {what}"));
                    if found.damaged {
                        ui.label(egui::RichText::new("Recovery stopped at an incomplete or damaged record. Only complete changes before that point are included.").color(t.danger));
                    }
                    let explain = match &file {
                        Some(file) => format!("Recover opens that work unsaved, as {file}. Start from last save opens {file} as last saved and discards it."),
                        None => "Recover opens that work as an untitled, unsaved project. Start from last save discards it.".to_owned(),
                    };
                    ui.label(egui::RichText::new(explain).color(t.text_muted));
                    ui.horizontal(|ui| {
                        if ui.button("Recover").clicked() {
                            choice = Some(Choice::Recover);
                        }
                        if ui.button("Start from last save").clicked() {
                            choice = Some(Choice::StartFromLastSave);
                        }
                    });
                }
                Err(why) => {
                    ui.label(format!("NodeCraft didn't close cleanly last time, but its record of unsaved work can't be replayed ({why})."));
                    ui.label(
                        egui::RichText::new(format!(
                            "It was kept as {} in the recovery folder, beside NodeCraft's settings, and won't be offered again. Delete it once you no longer need it.",
                            offer.kept_name()
                        ))
                        .color(t.text_muted),
                    );
                    if ui.button("Continue").clicked() {
                        choice = Some(Choice::Keep);
                    }
                }
            }
        });
        if let Some(choice) = choice {
            self.decide_recovery(choice);
        }
        {
            // Keys, text, scrolling and drops this frame were the modal's; none may edit the
            // document behind it (a paste would land, unseen, in the work about to be replaced).
            ctx.input_mut(|i| {
                i.events.clear();
                i.raw.events.clear();
                i.raw.dropped_files.clear();
                i.keys_down.clear();
                i.modifiers = egui::Modifiers::NONE;
                i.smooth_scroll_delta = egui::Vec2::ZERO;
            });
        }
    }

    fn decide_recovery(&mut self, choice: Choice) {
        let Some(offer) = self.recovery.take() else {
            return;
        };
        let name = offer.kept_name();
        let replaced_unsaved =
            offer.offered_over.as_ref().is_some_and(|lineage| !self.session.is_current_document(lineage)) && self.session.file_status().dirty;
        if matches!(choice, Choice::Recover | Choice::StartFromLastSave) && (self.session.can_undo() || self.session.can_redo() || replaced_unsaved) {
            self.notice =
                Some(format!("The current project has unsaved work. The recovery copy was kept as {name}; save the current work before recovering it."));
            return;
        }

        match (choice, &offer.found) {
            // Restored on the save runner (#367): the media copies and the checkpoint never hold
            // the window. The copy stays until the recovered work is saved (`track_recovery`).
            (Choice::Recover, Ok(found)) => match self.session.recover_in_background(found.snapshot.clone(), offer.location.clone().map(StorageLocation::Path))
            {
                Ok(result) if flag(&result, "recovering") => self.recovering(offer),
                Ok(result) if flag(&result, "recovered") => self.recovered_work(offer),
                Ok(_) => self.recovery_not_restored(offer, &super::file_dialogs::OpenFailed::Unconfirmed, true),
                Err(error) => self.recovery_not_restored(offer, &super::file_dialogs::OpenFailed::from_error(&error), true),
            },
            (Choice::StartFromLastSave, _) => match offer.location.clone() {
                // The copy stays until the open has succeeded (`started_from_last_save`).
                Some(file) => self.start_background_open(file, true, super::file_dialogs::AfterOpen::LastSave(Box::new(offer))),
                None => self.started_from_last_save(&offer),
            },
            (Choice::Recover | Choice::Keep, _) => {
                log::warn!("recovery: kept {name}, which can't be replayed");
            }
        }
    }

    /// "Recover" has replaced the document with the offered work: the copy is kept until that
    /// work is saved.
    pub(super) fn recovered_work(&mut self, offer: RecoveryOffer) {
        let name = offer.kept_name();
        let (changes, title) = match &offer.found {
            Ok(found) => (found.changes, quoted(&found.title)),
            Err(_) => (0, quoted("")),
        };
        log::info!("recovery: recovered {changes} changes from {name}");
        self.after_document_replaced();
        let title = offer.location.as_ref().and_then(|p| p.file_name()).map_or(title, |n| n.to_string_lossy().into_owned());
        self.notice = self.notices.success(if offer.location.is_some() {
            format!("Recovered {title}. Save to keep it; until then a copy stays in the recovery folder.")
        } else {
            format!("Recovered {title} as an untitled project. Until it's saved, a copy stays in the recovery folder.")
        });
        // Kept until the recovered work is saved (`track_recovery`).
        self.recovered = Some(RecoveredWork { offer, lineage: self.session.document_lineage() });
    }

    /// "Recover" didn't restore the work (it failed, was cancelled, or ended without an
    /// outcome): the copy is untouched, the current project stays, and in this session the
    /// question is asked again so either choice is still one click away.
    pub(super) fn recovery_not_restored(&mut self, offer: RecoveryOffer, failed: &super::file_dialogs::OpenFailed, same_session: bool) {
        let name = offer.kept_name();
        log::warn!("recovery: the work wasn't recovered; kept {name}");
        let (kind, text) = match failed {
            super::file_dialogs::OpenFailed::Cancelled => {
                (NoticeKind::Info, format!("Recovering was cancelled. The unsaved work was kept as {name} in the recovery folder."))
            }
            failed => (NoticeKind::Error, format!("That work couldn't be recovered: {}. It was kept as {name} in the recovery folder.", failed.clause())),
        };
        self.notify(kind, text);
        if same_session && self.recovery.is_none() {
            self.recovery = Some(offer);
        }
    }

    /// "Start from last save" has replaced the document with that file, or there was no file:
    /// only now is the selected copy discarded.
    pub(super) fn started_from_last_save(&mut self, offer: &RecoveryOffer) {
        let name = offer.kept_name();
        self.notice = match offer.remove_selected() {
            Ok(()) if offer.location.is_some() => self.notices.success("Started from the last save; the selected unsaved recovery copy was discarded."),
            Ok(()) => self.notices.success("The selected unsaved recovery copy was discarded."),
            Err(error) => {
                self.notices.warning(format!("Started from the last save, but the recovery copy couldn't be removed ({error}); it remains as {name}."))
            }
        };
    }

    /// The last save didn't open (it failed, was cancelled, or the open ended without an
    /// outcome): the copy is untouched, and the question is asked again in this session.
    pub(super) fn last_save_not_opened(&mut self, offer: RecoveryOffer, failed: &super::file_dialogs::OpenFailed, same_session: bool) {
        let name = offer.kept_name();
        log::warn!("recovery: the last save didn't open; kept {name}");
        let (kind, text) = match failed {
            super::file_dialogs::OpenFailed::Cancelled => {
                (NoticeKind::Info, format!("Opening the last save was cancelled. Unsaved work was kept as {name} in the recovery folder."))
            }
            failed => {
                (NoticeKind::Error, format!("The last save couldn't be opened: {}. Unsaved work was kept as {name} in the recovery folder.", failed.clause()))
            }
        };
        self.notify(kind, text);
        if same_session && self.recovery.is_none() {
            self.recovery = Some(offer);
        }
    }

    /// Whether the startup question is still being decided: asked, or its "Start from last
    /// save" open still running (whose failure asks it again), or not yet worked out while the
    /// earlier journal is kept aside (#1053).
    pub(super) fn recovery_deciding(&self) -> bool {
        self.recovery.is_some() || self.last_save_opening() || self.keeping_aside()
    }

    /// Every frame: keeps the record of which file this session has open beside its journal
    /// (so a crash recovers to it), and once recovered work is saved, drops its kept copy.
    pub(super) fn track_recovery(&mut self) {
        let Some(journal) = &self.recovery_journal else {
            return;
        };
        let status = self.session.file_status();
        let location = match &status.location {
            Some(StorageLocation::Path(path)) => Some(path.clone()),
            _ => None,
        };
        if self.recorded_location.as_ref() != Some(&location) {
            if let Err(error) = storage::record_location(journal, location.as_deref()) {
                log::warn!("recovery: the open project file wasn't recorded: {error}");
            }
            self.recorded_location = Some(location);
        }
        let Some(recovered) = &self.recovered else {
            return;
        };
        if !self.session.is_current_document(&recovered.lineage) {
            // A replacement is not a save of the work promised protection by this copy.
            self.recovered = None;
        } else if self.session.has_saved_document(&recovered.lineage)
            && let Some(recovered) = self.recovered.take()
            && let Err(error) = recovered.offer.remove_selected()
        {
            let name = recovered.offer.kept_name();
            log::warn!("recovery: saved work's safety copy couldn't be removed: {error}");
            self.notice = self.notices.warning(format!("The work was saved, but its recovery copy remains as {name}."));
        }
    }

    /// The document was replaced wholesale: show its first canvas, with nothing selected. (At
    /// startup the rest of the view state is still at rest.)
    fn after_document_replaced(&mut self) {
        if let Some(first) = super::sheet_view::home_canvas(self.session.document()) {
            self.canvas = first;
        }
        self.selection.clear();
        self.editors.clear();
        self.centred = false;
    }
}

#[cfg(test)]
mod tests;
