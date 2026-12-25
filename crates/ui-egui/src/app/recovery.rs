//! Offering unsaved work back after an unclean exit (#408). At startup a journal holding work
//! is kept aside (`keep_aside`, off the UI thread, #1053); here the person decides, seeing when
//! each version was last written. **Recover** adopts the replayed project, unsaved, restored in
//! the background and checkpointed (a failure or cancellation asks again, #367): at the file its
//! session had open while that file is still what the work was made from, and untitled when
//! something has changed it since, so a save can't put older work over newer. **Start from last
//! save** opens that file as last saved in the background (#367), then drops only the selected
//! copy, and only once the open has succeeded; for work that was never saved it is **Discard
//! these changes**. Nothing is lost silently: the kept copy stays on disk until the recovered
//! work is saved (so quitting first, or crashing again, offers it again next time), and then
//! goes together with the copies that work was itself recovered from (`origin`). A damaged
//! journal offers what could be replayed and says so. One whose replay ended at a change this
//! version can't read is offered as partial, and its copy stays even once the work is saved, for a
//! version that can; one that can't be read at all is left where it is, with its name. Neither is
//! asked about again by this version.
//!
//! While the question is open the session is held ([`Session::hold_for_recovery`]): nothing else
//! may change the document its answer could replace.
//!
//! [`Session::hold_for_recovery`]: nodecraft_engine::Session::hold_for_recovery
use super::{NodeCraftApp, NoticeKind, storage};
use crate::controls::{self, Look};
use crate::theme::Tokens;
use nodecraft_format::{FileBaseline, FileChange, Snapshot, StorageLocation, asset_source::TransferCancel, journal::RecoveryDamageReason};
use nodecraft_types::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, SystemTime};

pub(super) mod origin;
pub(super) mod window;

/// What a kept journal held.
pub struct Found {
    pub snapshot: Snapshot,
    pub title: String,
    /// Edits replayed after its checkpoint.
    pub changes: u64,
    /// Replay stopped before an incomplete or damaged record.
    pub damaged: bool,
    /// Replay stopped at a whole change this version can't read, so the copy holds more than this.
    pub partial: bool,
}

/// The project file recovered work belongs to, as it is now.
struct SavedFile {
    /// Compared with the file the work was made from.
    change: FileChange,
    written: Option<SystemTime>,
    /// Its metadata when it was compared, to notice a change between the question and the answer.
    seen: FileBaseline,
    /// What the work's session last read or saved there, where it recorded that.
    baseline: Option<FileBaseline>,
}
impl SavedFile {
    /// Reads the file only when its metadata differs from what the session recorded, so this runs
    /// where the replay does. A check that can't finish counts as a change: the work is then
    /// recovered untitled, which replaces nothing.
    fn look(file: &Path, recorded: Option<FileBaseline>, worked: Option<SystemTime>, earlier: bool, cancel: &TransferCancel) -> Self {
        let seen = FileBaseline::of_metadata(file);
        let written = super::when::written(file);
        let change = match &recorded {
            Some(baseline) => baseline.check(file, cancel).unwrap_or(FileChange::Changed),
            None if seen.check_metadata(file) == FileChange::Missing => FileChange::Missing,
            // A copy from before baselines were recorded: the dates are all there is, and one of
            // the last session's own can only be older than its work if nothing else wrote it.
            None if !earlier && matches!((written, worked), (Some(file), Some(work)) if file <= work) => FileChange::Unchanged,
            None => FileChange::Changed,
        };
        Self { change, written, seen, baseline: recorded }
    }
}

/// Looks at the file of the work asked about again while the question is open: its drive may be
/// connected or disconnected, or something may replace it. On its own thread, since a file that
/// moved is read again and a share that doesn't answer mustn't hold the window. Ends when dropped.
struct Watch {
    found: Receiver<SavedFile>,
    _stop: Sender<()>,
    cancel: TransferCancel,
}
impl Watch {
    /// Between two looks at the metadata, which is all an unchanged file costs. A test that is
    /// about following the file starts its own, so the others don't depend on timing.
    const EVERY: Duration = if cfg!(test) { Duration::from_secs(3600) } else { Duration::from_secs(2) };

    fn start(file: PathBuf, saved: &SavedFile, worked: Option<SystemTime>, earlier: bool, every: Duration, ctx: egui::Context) -> Self {
        let (stop, stopped) = channel();
        let (send, found) = channel();
        let cancel = TransferCancel::default();
        let cancelled = cancel.clone();
        let recorded = saved.baseline.clone();
        // What the question says now; a missing file has no metadata.
        let mut last = if saved.change == FileChange::Missing { FileBaseline::default() } else { saved.seen.clone() };
        let spawned = std::thread::Builder::new().name("nodecraft-recovery-file".into()).spawn(move || {
            while stopped.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                if last.still(&file) {
                    continue;
                }
                let now = SavedFile::look(&file, recorded.clone(), worked, earlier, &cancelled);
                last = now.seen.clone();
                if cancelled.check().is_err() || send.send(now).is_err() {
                    return;
                }
                crate::wake::wake(&ctx);
            }
        });
        if let Err(error) = spawned {
            log::warn!("recovery: the project's file isn't watched while the question is open: {error}");
        }
        Self { found, _stop: stop, cancel }
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// The question put to the person at startup.
pub struct RecoveryOffer {
    /// The kept copy of the journal.
    pub kept: PathBuf,
    /// The project file its session had open, if it had one.
    pub location: Option<PathBuf>,
    /// What it held, or why it can't be replayed.
    pub found: Result<Found, String>,
    /// The replay proved the copy can't be read, rather than failing to try.
    unreadable: bool,
    /// When its last edit was recorded.
    worked: Option<SystemTime>,
    /// Kept by a launch before this one, not the session that ended last.
    earlier: bool,
    /// The file at `location`; none for a project never saved.
    saved: Option<SavedFile>,
    /// Keeps `saved` current while the question is open.
    watch: Option<Watch>,
    /// The record of its file is another journal's (writing this one's failed), so which file the
    /// work belongs to isn't known.
    file_unknown: bool,
    /// Its file was tried and didn't open, so going back to it may never work.
    last_save_failed: bool,
    /// Older copies whose work this one holds.
    from: Vec<origin::KeptCopy>,
    /// How many other copies are kept.
    others: usize,
    /// The live document over which this question was attached.
    offered_over: Option<nodecraft_engine::session::DocumentLineage>,
}

impl RecoveryOffer {
    /// Reads and replays the kept journal at `kept`.
    pub fn read(kept: PathBuf) -> Self {
        let replayed = storage::replay_kept(&kept);
        Self::from_replay(kept, replayed, false, &TransferCancel::default())
    }

    /// The question about `kept`, from a replay already made of the same bytes (#1053: the
    /// startup keep-aside replays the live journal to decide whether to keep it, and the copy
    /// it keeps is byte for byte that journal, so it isn't replayed again).
    pub(super) fn from_replay(
        kept: PathBuf,
        replayed: Result<nodecraft_format::journal::Recovered, nodecraft_types::Error>,
        earlier: bool,
        cancel: &TransferCancel,
    ) -> Self {
        let unreadable = replayed.as_ref().is_err_and(unreadable);
        let checkpoint = replayed.as_ref().ok().map(|recovered| recovered.checkpoint);
        let found = replayed.map_err(|error| error.message).map(|recovered| Found {
            title: recovered.snapshot.project.title().to_owned(),
            changes: recovered.changes,
            damaged: recovered.damage.is_some() || recovered.truncated_tail,
            partial: recovered.damage.is_some_and(|damage| damage.reason == RecoveryDamageReason::UnreadableChange),
            snapshot: recovered.snapshot,
        });
        let worked = super::when::written(&kept);
        let (origin, file_unknown) = origin::belonging(&kept, checkpoint);
        let origin::Origin { file: location, baseline, from, .. } = origin;
        let saved = location.as_ref().map(|location| SavedFile::look(location, baseline, worked, earlier, cancel));
        Self {
            kept,
            location,
            found,
            unreadable,
            worked,
            earlier,
            saved,
            watch: None,
            file_unknown,
            last_save_failed: false,
            from,
            others: 0,
            offered_over: None,
        }
    }

    /// The question about an earlier copy that still replays (work recovered and never saved),
    /// newest slot first, stopping at `cancel` (#1053: off the UI thread, so a long run of
    /// damaged copies never holds the window). A copy that proves unreadable is marked, so the
    /// next launch doesn't try it again. Each replay copies its checkpoint into the
    /// private workspace, so each is charged against `probe` first (#367), as the live
    /// journal's is. `Err` when cancelled, or when a copy's replay wouldn't fit: the scan stops
    /// there, and the copies stay to be offered another time.
    pub(super) fn earlier(
        recovery: &Path,
        cancel: &TransferCancel,
        probe: &dyn Fn() -> nodecraft_format::space::SpaceProbe,
    ) -> Result<Option<Self>, nodecraft_types::Error> {
        let mut copies = origin::offerable(recovery);
        while let Some(candidate) = copies.pop() {
            cancel.check()?;
            if let Ok(bytes) = std::fs::metadata(&candidate).map(|metadata| metadata.len())
                && bytes > 0
            {
                nodecraft_format::space::SpaceInventory::replay_journal(bytes)?.check(&probe())?;
            }
            let replayed = storage::replay_kept_with(&candidate, cancel);
            match &replayed {
                Ok(_) => return Ok(Some(Self::from_replay(candidate, replayed, true, cancel))),
                Err(error) if TransferCancel::is_cancellation(error) => return Err(error.clone()),
                Err(error) if unreadable(error) => origin::mark_unreadable(&candidate),
                // It may work another time (in use, a folder that can't be written): it stays.
                Err(error) => log::warn!("recovery: a kept copy couldn't be looked at: {}", error.message),
            }
        }
        Ok(None)
    }

    /// The question to ask at startup, if any: about `kept` (the journal this launch kept
    /// aside), or else an earlier copy that still replays (work recovered and never
    /// saved). Copies that can't be replayed were shown once and are left for the person.
    pub fn at_startup(recovery: &Path, kept: Option<PathBuf>) -> Option<Self> {
        match kept {
            Some(kept) => Some(Self::read(kept)),
            None => Self::earlier(recovery, &TransferCancel::default(), &nodecraft_format::space::SpaceProbe::default).ok().flatten(),
        }
    }

    /// Where Recover puts the work: at its file, with what a save compares that file with, or
    /// nowhere (untitled) when it never had one or something has changed the file since.
    fn origin(&self) -> Option<(StorageLocation, Option<FileBaseline>)> {
        let (location, saved) = (self.location.as_ref()?, self.saved.as_ref()?);
        // One without a usable modification time was compared by content; it is that file still.
        let same = saved.seen.check_metadata(location) != FileChange::Changed || (saved.change == FileChange::Unchanged && saved.seen.still(location));
        if saved.change == FileChange::Changed || !same {
            return None;
        }
        let baseline = saved.baseline.clone().unwrap_or_else(|| saved.seen.clone());
        Some((StorageLocation::Path(location.clone()), Some(baseline)))
    }

    /// Takes in what became of the file since the question was last drawn.
    fn look_again(&mut self, every: Duration, ctx: &egui::Context) {
        let (Ok(_), Some(location), Some(saved)) = (&self.found, &self.location, &mut self.saved) else { return };
        let watch = self.watch.get_or_insert_with(|| Watch::start(location.clone(), saved, self.worked, self.earlier, every, ctx.clone()));
        if let Some(now) = watch.found.try_iter().last() {
            *saved = now;
        }
    }

    /// Whether there is a saved version to go back to now.
    fn has_last_save(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| saved.change != FileChange::Missing)
    }

    fn file_name(&self) -> Option<String> {
        self.location.as_ref()?.file_name().map(|name| name.to_string_lossy().into_owned())
    }

    fn kept_name(&self) -> String {
        self.kept.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    /// Counts the copies this question isn't about.
    fn count_others(&mut self) {
        let of = self.kept.file_name().and_then(|name| name.to_str()).and_then(|name| name.rsplit_once(".unrecovered-"));
        let journal = of.map(|(journal, _)| self.kept.with_file_name(journal));
        self.others = journal.map_or(0, |journal| storage::kept_journals(&journal).iter().filter(|copy| **copy != self.kept).count());
    }

    /// Resolve only the copy explicitly offered: discarding it says nothing about the others.
    fn remove_selected(&self) -> std::io::Result<()> {
        nodecraft_format::kept_copies::remove(&self.kept)
    }

    /// Lets go of the media it replayed, which keep the copy in use: nothing opens it meanwhile.
    fn let_go(&mut self) {
        if let Ok(found) = &mut self.found {
            found.snapshot.assets = Default::default();
        }
    }

    /// Whether the copy holds changes this version couldn't read.
    fn partial(&self) -> bool {
        self.found.as_ref().is_ok_and(|found| found.partial)
    }
}

/// Whether a failed replay proves the copy itself can't be read, by this version at least.
/// Everything else (a cancel, a full drive, a file that can't be opened) may go better next time.
fn unreadable(error: &nodecraft_types::Error) -> bool {
    matches!(error.kind, ErrorKind::InvalidInput | ErrorKind::Unsupported)
}

/// Removes a copy whose work is saved, or, when only a part of it could be read, keeps it without
/// asking about it again until an update may read the rest.
fn release(kept: &Path, partial: bool) -> std::io::Result<()> {
    if partial {
        origin::mark_unreadable(kept);
        return Ok(());
    }
    nodecraft_format::kept_copies::remove(kept)
}

/// A recovered copy is released only by an actual save of this adopted document.
pub(super) struct RecoveredWork {
    /// The offered copy.
    kept: PathBuf,
    lineage: nodecraft_engine::session::DocumentLineage,
    /// The offered copy and those it came from: what this session's journal now holds too.
    from: Vec<origin::KeptCopy>,
}
impl RecoveredWork {
    /// Now that the work is saved, removes the copies it came from, all but the one at `opening`,
    /// which is about to be read. Other snapshots are not proven ancestors and stay, and so does a
    /// partial copy, which holds more than was saved. The last failure, if any.
    fn release(&mut self, opening: Option<&Path>) -> std::io::Result<()> {
        let mut released = Ok(());
        let kept = &self.kept;
        self.from.retain(|copy| {
            let Some(path) = copy.find(kept) else { return false };
            if Some(path.as_path()) == opening {
                return true;
            }
            log::info!("recovery: {} holds nothing more this version can read", path.display());
            if let Err(error) = release(&path, copy.is_partial()) {
                released = Err(error);
            }
            false
        });
        released
    }
}

/// The person's choice.
enum Choice {
    Recover,
    StartFromLastSave,
    /// Drop the work without opening anything: there is no last save, or it doesn't open.
    Discard,
    /// Close the notice about a journal that can't be replayed; the file stays.
    Keep,
    /// Delete a copy that can't be replayed.
    Delete,
}

fn flag(value: &serde_json::Value, key: &str) -> bool {
    value.get(key).and_then(serde_json::Value::as_bool) == Some(true)
}

fn quoted(title: &str) -> String {
    let short = plain(title);
    if short.is_empty() { "an untitled project".to_owned() } else { format!("“{short}”") }
}

/// [`quoted`] as a heading.
fn untitled(title: &str) -> String {
    let short = plain(title);
    if short.is_empty() { "Untitled project".to_owned() } else { short }
}

/// A name from an untrusted file as one short readable line.
fn plain(name: &str) -> String {
    let mut readable = name.trim().chars().filter(|c| !c.is_control());
    let mut short: String = readable.by_ref().take(80).collect();
    if readable.next().is_some() {
        short.push('…');
    }
    short
}

/// The way to the other copies, for a question about one of them; an answer beside the main one.
fn others(ui: &mut egui::Ui, offer: &RecoveryOffer, t: &Tokens) -> bool {
    let label = match offer.others {
        0 => return false,
        1 => "See 1 other copy…".to_owned(),
        n => format!("See {n} other copies…"),
    };
    controls::button(&label).look(Look::Quiet).show(ui, t).clicked()
}

/// The question's text and answers for work that replayed; the answer clicked, if any.
fn offer_found(ui: &mut egui::Ui, offer: &RecoveryOffer, found: &Found, see_others: &mut bool, t: &Tokens) -> Option<Choice> {
    let file = offer.file_name();
    let title = file.clone().unwrap_or_else(|| quoted(&found.title));
    let what = match found.changes {
        0 => format!("Unsaved work on {title} can be recovered."),
        1 => format!("1 unsaved change to {title} can be recovered."),
        n => format!("{n} unsaved changes to {title} can be recovered."),
    };
    let since = if offer.earlier { "An older recovery copy is still here." } else { "NodeCraft ended with unsaved work last time." };
    ui.label(format!("{since} {what}"));
    if found.partial {
        crate::feedback::inline_error(ui, t, PARTIAL);
    } else if found.damaged {
        let text = "Recovery stopped at an incomplete or damaged record. Only complete changes before that point are included.";
        crate::feedback::inline_error(ui, t, text);
    }
    let date = |at: Option<SystemTime>| at.and_then(super::when::date).unwrap_or_else(|| "at an unknown time".to_owned());
    let change = offer.saved.as_ref().map(|saved| saved.change);
    ui.add_space(t.control_gap);
    ui.label(format!("Unsaved work: last changed {}", date(offer.worked)));
    match (&file, &offer.saved) {
        (Some(file), Some(saved)) => match saved.change {
            FileChange::Unchanged => {
                ui.label(format!("{file}: last saved {}", date(saved.written)));
            }
            FileChange::Changed => {
                let text = format!("{file}: last saved {}, and it isn't the version this work was made from", date(saved.written));
                crate::feedback::inline_error(ui, t, &text);
            }
            FileChange::Missing => {
                let text = format!("{file}: not there now. If it's on a drive or server that is disconnected, connect it and this question updates.");
                crate::feedback::inline_error(ui, t, &text);
            }
        },
        _ if offer.file_unknown => {
            ui.label("Saved version: unknown, NodeCraft couldn't record which file this work belongs to");
        }
        _ => {
            ui.label("Saved version: none, this project was never saved to a file");
        }
    }
    ui.add_space(t.control_gap);
    let (last_save, discard) = (offer.has_last_save(), !offer.has_last_save() || offer.last_save_failed);
    let mut explain = match (&file, change) {
        (Some(file), Some(FileChange::Changed)) => format!(
            "Recover opens the unsaved work as an untitled project, so saving it can't replace {file}. Start from last save opens {file} and discards the unsaved work."
        ),
        (Some(file), Some(FileChange::Missing)) => format!(
            "Recover opens the unsaved work as {file}, unsaved, and saving it writes the file again. Discard these changes deletes them for good and opens nothing."
        ),
        (Some(file), _) => {
            format!("Recover opens the unsaved work as {file}, unsaved. Start from last save opens {file} as last saved and discards the unsaved work.")
        }
        (None, _) if offer.file_unknown => "Recover opens that work as an untitled, unsaved project. Discard these changes deletes them for good.".to_owned(),
        (None, _) => {
            "Recover opens that work as an untitled, unsaved project. Discard these changes deletes them for good: there is no saved version to go back to."
                .to_owned()
        }
    };
    if last_save && discard {
        explain.push_str(" Discard these changes deletes them for good and opens nothing.");
    }
    ui.label(egui::RichText::new(explain).color(t.text_muted));
    let wait = too_soon(ui, Shown::Work { last_save, discard, change });
    let mut choice = None;
    crate::floating::answers(ui, t, |ui| {
        if controls::button("Recover").look(Look::Primary).show(ui, t).clicked() {
            choice = Some(Choice::Recover);
        }
        *see_others = others(ui, offer, t);
        // Without a file there is nothing to go back to, now or while the question is open.
        if offer.saved.is_none() && crate::floating::apart(ui, t, controls::button(DISCARD).look(Look::Danger).enabled(wait)).clicked() {
            choice = Some(Choice::Discard);
        }
    });
    if offer.saved.is_some() {
        choice = lose_the_work(ui, last_save, discard, wait, t).or(choice);
    }
    choice
}

/// What a partial offer says.
const PARTIAL: &str =
    "Only a part of this work can be recovered. A change in it can't be read by this version of NodeCraft, and nothing from that change on is included.";

const DISCARD: &str = "Discard these changes";

/// The answers that lose the work when it belongs to a file, on a line of their own below Recover.
///
/// They change while the question is open, when the file comes or goes, and deleting the work must
/// never appear under a pointer that was about to press another answer. So each has a place of its
/// own: going back to the last save at the left, under what the row is for, discarding to the right of
/// that place even while it is empty, and Recover further right than both, on the line above. A window too narrow for that has them on two lines,
/// where one can take the other's place; there only `wait` ([`too_soon`]) keeps them apart.
fn lose_the_work(ui: &mut egui::Ui, last_save: bool, discard: bool, wait: Option<&'static str>, t: &Tokens) -> Option<Choice> {
    let answer = |text: &'static str| controls::button(text).look(Look::Danger).enabled(wait);
    let (go_back, delete) = (answer("Start from last save"), answer(DISCARD));
    let place = go_back.width(ui, t);
    let beside = place + t.space_s + delete.width(ui, t) <= ui.available_width();
    if !(last_save || discard) {
        return None;
    }
    let mut choice = None;
    let add = |ui: &mut egui::Ui| {
        if last_save {
            if go_back.show(ui, t).clicked() {
                choice = Some(Choice::StartFromLastSave);
            }
        } else if beside {
            ui.allocate_space(egui::vec2(place, t.control_height));
        }
        if discard && delete.show(ui, t).clicked() {
            choice = Some(Choice::Discard);
        }
    };
    ui.add_space(t.space_s);
    ui.label(crate::type_roles::Role::Hint.text("Or lose the unsaved work:", t.text_muted));
    if beside {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_s;
            add(ui);
        });
    } else {
        add(ui);
    }
    choice
}

/// Keys, text, scrolling and drops this frame were the question's; none may edit the document behind
/// it (a paste would land, unseen, in the work about to be replaced).
fn swallow_input(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        i.events.clear();
        i.raw.events.clear();
        i.raw.dropped_files.clear();
        i.keys_down.clear();
        i.modifiers = egui::Modifiers::NONE;
        i.smooth_scroll_delta = egui::Vec2::ZERO;
    });
}

/// What decides which answers the question has, and where they stand.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Work {
        last_save: bool,
        discard: bool,
        change: Option<FileChange>,
    },
    /// A copy that can't be replayed.
    Unreadable,
}

/// What the question showed, since when, and the last pass it did.
type Answers = (Shown, f64, u64);

/// Where the question remembers what it showed.
fn answers_id() -> egui::Id {
    egui::Id::new("nodecraft.recovery.answers")
}

/// Why no answer that loses the work can be pressed yet: the question has to stand there unchanged for a
/// second first. This is the one rule for all of them, however the question came about: opened,
/// asked again after an answer failed or was cancelled, or changed because the file came or went. A
/// click meant for what was there before, or the second half of a double-click, then loses nothing.
/// Recover never waits.
fn too_soon(ui: &egui::Ui, shown: Shown) -> Option<&'static str> {
    const SETTLE: f64 = 1.0;
    let id = answers_id();
    let (pass, now) = (ui.ctx().cumulative_pass_nr(), ui.input(|i| i.time));
    // Last shown before the previous pass, it was away in between.
    let last = ui.data(|data| data.get_temp::<Answers>(id)).filter(|(before, _, at)| *before == shown && at.saturating_add(1) >= pass);
    let since = last.map_or(now, |(_, since, _)| since);
    ui.data_mut(|data| data.insert_temp::<Answers>(id, (shown, since, pass)));
    let left = SETTLE - (now - since);
    if left <= 0.0 {
        return None;
    }
    ui.ctx().request_repaint_after(Duration::try_from_secs_f64(left).unwrap_or_default());
    Some("This question has just appeared or changed. Read it first")
}

impl NodeCraftApp {
    /// At startup, with storage over `journal`: asks about unsaved work (`kept`, this launch's
    /// copy of it, or work recovered earlier and never saved) and records the open file. While the
    /// keep-aside runs the question is its to bring: looking at the copies here as well would hold
    /// their locks, so that it found them in use and nothing was asked.
    pub(super) fn attach_recovery(&mut self, journal: PathBuf, kept: Option<PathBuf>) {
        if self.keeping_aside() {
            return;
        }
        let offer = RecoveryOffer::at_startup(&journal, kept);
        self.attach_recovery_offer(journal, offer);
    }

    /// [`Self::attach_recovery`] with the question the startup keep-aside already worked out
    /// off the UI thread (#1053).
    pub(super) fn attach_recovery_offer(&mut self, journal: PathBuf, offer: Option<RecoveryOffer>) {
        if self.session.file_status().available {
            self.recovery = offer;
            if let Some(offer) = &mut self.recovery {
                offer.count_others();
                offer.offered_over = Some(self.session.document_lineage());
            }
            self.recovery_window.journal = Some(journal.clone());
            self.recovery_journal = Some(journal);
            self.hold_while_asking();
        }
    }

    /// Holds the session exactly while the question waits for its answer, so no other surface
    /// (the control channel, MCP, an agent) changes, runs, saves or replaces the document behind it.
    pub(super) fn hold_while_asking(&mut self) {
        self.session.hold_for_recovery(self.recovery.is_some());
    }

    /// Asks again about `offer`, whose answer didn't work out.
    fn ask_again(&mut self, mut offer: RecoveryOffer) {
        // Its file may be what went away: then there is no last save to offer.
        if let (Some(location), Some(saved)) = (&offer.location, &mut offer.saved)
            && saved.seen.check_metadata(location) == FileChange::Missing
        {
            saved.change = FileChange::Missing;
        }
        if self.recovery.is_none() {
            offer.count_others();
            self.recovery = Some(offer);
            self.hold_while_asking();
        }
    }

    /// The startup question, while one is pending. It's modal: the canvas waits for the answer,
    /// and no key or drop reaches it meanwhile.
    pub(super) fn recovery_dialog(&mut self, ctx: &egui::Context, t: &Tokens) {
        // The other copies, looked at from the File menu or in place of the question.
        if self.recovery_window_shown(ctx, t) {
            self.hold_while_asking();
            swallow_input(ctx);
            return;
        }
        if self.recovery.is_none() {
            return;
        }
        // Whatever the host did to the session since, the question still holds it.
        self.session.hold_for_recovery(true);
        // A background open (at startup, say) owns the window until it settles; its progress
        // window takes the input meanwhile, and the question is asked once it has finished.
        if self.session.file_status().operation.is_some() {
            return;
        }
        let Some(offer) = &mut self.recovery else { return };
        offer.look_again(Watch::EVERY, ctx);
        let offer = &*offer;
        let id = egui::Id::new("nodecraft.recovery");
        // Enter recovers, which loses nothing; nothing here is Escape's to cancel, and it doesn't
        // reach the canvas either.
        let keys = crate::floating::answer_keys(ctx, id, None, crate::floating::Keys::EnterAndEscape);
        let mut choice = keys.enter.then_some(if offer.found.is_ok() { Choice::Recover } else { Choice::Keep });
        let (mut reveal, mut see_others) = (false, false);
        const TITLE: &str = "Recover unsaved work?";
        crate::floating::ask(ctx, id, TITLE, t, |ui| match &offer.found {
            Ok(found) => {
                choice = offer_found(ui, offer, found, &mut see_others, t).or(choice.take());
            }
            Err(why) => {
                ui.label(format!("NodeCraft ended with unsaved work last time, but its record of that work can't be replayed ({why})."));
                let what_next = if offer.unreadable {
                    "Continue leaves it there; NodeCraft doesn't ask about it again, but tries it once more after an update. Delete removes it for good."
                } else {
                    "Continue leaves it there, and NodeCraft tries it again next time."
                };
                ui.label(egui::RichText::new(format!("It was kept as {} in the recovery folder. {what_next}", offer.kept_name())).color(t.text_muted));
                let wait = too_soon(ui, Shown::Unreadable);
                crate::floating::answers(ui, t, |ui| {
                    if controls::button("Continue").look(Look::Primary).show(ui, t).clicked() {
                        choice = Some(Choice::Keep);
                    }
                    reveal = controls::button("Show in folder").show(ui, t).clicked();
                    see_others = others(ui, offer, t);
                    if offer.unreadable && crate::floating::apart(ui, t, controls::button("Delete").look(Look::Danger).enabled(wait)).clicked() {
                        choice = Some(Choice::Delete);
                    }
                });
            }
        });
        if reveal && let Err(error) = super::reveal::in_folder(&offer.kept) {
            self.notice = self.notices.error(format!("The recovery folder couldn't be opened ({error})."));
        }
        if see_others && choice.is_none() {
            self.open_recovery_window(ctx);
        }
        if let Some(choice) = choice {
            // Asked again after this, even in the next pass, it is a new question.
            ctx.data_mut(|data| data.remove::<Answers>(answers_id()));
            self.decide_recovery(choice);
        }
        swallow_input(ctx);
    }

    fn decide_recovery(&mut self, choice: Choice) {
        let Some(mut offer) = self.recovery.take() else {
            return;
        };
        // Asked again, it is watched again.
        offer.watch = None;
        // The answer itself may change the document now.
        self.hold_while_asking();
        let name = offer.kept_name();
        let replaced_unsaved =
            offer.offered_over.as_ref().is_some_and(|lineage| !self.session.is_current_document(lineage)) && self.session.file_status().dirty;
        if matches!(choice, Choice::Recover | Choice::StartFromLastSave) && (!self.session.untouched() || replaced_unsaved) {
            self.notice =
                Some(format!("The current project has unsaved work. The recovery copy was kept as {name}; save the current work before recovering it."));
            return;
        }

        match (choice, &offer.found) {
            // Restored on the save runner (#367): the media copies and the checkpoint never hold
            // the window. The copy stays until the recovered work is saved (`track_recovery`).
            (Choice::Recover, Ok(found)) => match self.session.recover_from(found.snapshot.clone(), offer.origin()) {
                Ok(result) if flag(&result, "recovering") => self.recovering(offer),
                Ok(result) if flag(&result, "recovered") => self.recovered_work(offer),
                Ok(_) => self.recovery_not_restored(offer, &super::file_dialogs::OpenFailed::Unconfirmed, true),
                Err(error) => self.recovery_not_restored(offer, &super::file_dialogs::OpenFailed::from_error(&error), true),
            },
            (Choice::StartFromLastSave, _) => match offer.location.clone() {
                // The copy stays until the open has succeeded (`started_from_last_save`).
                Some(file) => self.start_background_open(file, true, super::file_dialogs::AfterOpen::LastSave(Box::new(offer))),
                None => self.discarded(&offer),
            },
            (Choice::Discard, _) => self.discarded(&offer),
            (Choice::Delete, _) => {
                self.notice = match offer.remove_selected() {
                    Ok(()) => self.notices.success(format!("Deleted {name}.")),
                    Err(error) => self.notices.error(format!("{name} couldn't be deleted ({error}); it remains in the recovery folder.")),
                };
            }
            (Choice::Recover | Choice::Keep, _) => {
                log::warn!("recovery: kept {name}, which can't be replayed");
                if offer.unreadable {
                    origin::mark_unreadable(&offer.kept);
                }
            }
        }
    }

    /// "Recover" has replaced the document with the offered work: the copy is kept until that
    /// work is saved.
    pub(super) fn recovered_work(&mut self, mut offer: RecoveryOffer) {
        // The session has its own copies of the media.
        offer.let_go();
        let name = offer.kept_name();
        let (changes, title) = match &offer.found {
            Ok(found) => (found.changes, quoted(&found.title)),
            Err(_) => (0, quoted("")),
        };
        log::info!("recovery: recovered {changes} changes from {name}");
        self.after_document_replaced();
        let title = offer.file_name().unwrap_or(title);
        let at_file = self.session.file_status().location.is_some();
        self.notice = self.notices.success(match (at_file, offer.location.is_some()) {
            _ if offer.partial() => format!(
                "Recovered a part of {title}. Save to keep it. The copy named {name} stays in the recovery folder even then, because a later version of NodeCraft may read the rest."
            ),
            (true, _) => format!("Recovered {title}. Save to keep it; until then a copy stays in the recovery folder."),
            (false, true) => format!(
                "Recovered the unsaved work on {title} as an untitled project: {title} has changed since, and saving this work can't replace it. Until it's saved, a copy stays in the recovery folder."
            ),
            (false, false) => format!("Recovered {title} as an untitled project. Until it's saved, a copy stays in the recovery folder."),
        });
        // Kept until the recovered work is saved (`track_recovery`).
        let partial = offer.partial();
        let this = origin::KeptCopy::of(&offer.kept).map(|copy| copy.partial(partial));
        let from = this.into_iter().chain(offer.from.iter().cloned()).take(storage::MAX_KEPT as usize).collect();
        self.recovered = Some(RecoveredWork { kept: offer.kept, lineage: self.session.document_lineage(), from });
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
        if same_session {
            self.ask_again(offer);
        }
    }

    /// "Discard these changes": the selected copy goes, and nothing opens.
    fn discarded(&mut self, offer: &RecoveryOffer) {
        self.notice = match offer.remove_selected() {
            Ok(()) => self.notices.success("The selected unsaved recovery copy was discarded."),
            Err(error) => self.notices.warning(format!("The recovery copy couldn't be removed ({error}); it remains as {}.", offer.kept_name())),
        };
    }

    /// "Start from last save" has replaced the document with that file: only now is the selected
    /// copy discarded.
    pub(super) fn started_from_last_save(&mut self, offer: &RecoveryOffer) {
        let name = offer.kept_name();
        self.notice = match offer.remove_selected() {
            Ok(()) => self.notices.success("Started from the last save; the selected unsaved recovery copy was discarded."),
            Err(error) => {
                self.notices.warning(format!("Started from the last save, but the recovery copy couldn't be removed ({error}); it remains as {name}."))
            }
        };
    }

    /// The last save didn't open (it failed, was cancelled, or the open ended without an
    /// outcome): the copy is untouched, and the question is asked again in this session.
    pub(super) fn last_save_not_opened(&mut self, mut offer: RecoveryOffer, failed: &super::file_dialogs::OpenFailed, same_session: bool) {
        let name = offer.kept_name();
        log::warn!("recovery: the last save didn't open; kept {name}");
        offer.last_save_failed |= !matches!(failed, super::file_dialogs::OpenFailed::Cancelled);
        let (kind, text) = match failed {
            super::file_dialogs::OpenFailed::Cancelled => {
                (NoticeKind::Info, format!("Opening the last save was cancelled. Unsaved work was kept as {name} in the recovery folder."))
            }
            failed => {
                (NoticeKind::Error, format!("The last save couldn't be opened: {}. Unsaved work was kept as {name} in the recovery folder.", failed.clause()))
            }
        };
        self.notify(kind, text);
        if same_session {
            self.ask_again(offer);
        }
    }

    /// Whether the startup question is still being decided: asked, or its "Start from last
    /// save" open still running (whose failure asks it again), or not yet worked out while the
    /// earlier journal is kept aside (#1053).
    pub(super) fn recovery_deciding(&self) -> bool {
        self.recovery.is_some() || self.recovery_window.decides() || self.last_save_opening() || self.keeping_aside()
    }

    /// The recovery copy that `next` opens, if it is one.
    pub(super) fn recovery_copy(&self, next: &super::versions::Kept) -> Option<PathBuf> {
        let id = next.recovery_copy()?;
        nodecraft_format::kept_copies::find(self.recovery_journal.as_ref()?, id).ok()
    }

    /// Drops the copies recovered work came from once that work is saved, and only then. The one at
    /// `opening` waits: it goes after all if it doesn't open, and stays when it does.
    ///
    /// A save on the way to opening something else calls this before the open starts, which may
    /// replace the document at once: nothing can tell afterwards that it was saved.
    pub(super) fn release_saved_work(&mut self, opening: Option<&Path>) {
        let Some(recovered) = self.recovered.as_mut().filter(|recovered| self.session.has_saved_document(&recovered.lineage)) else { return };
        let released = recovered.release(opening);
        let name = recovered.kept.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        if recovered.from.is_empty() {
            self.recovered = None;
        }
        if let Err(error) = released {
            log::warn!("recovery: saved work's safety copy couldn't be removed: {error}");
            self.notice = self.notices.warning(format!("The work was saved, but a recovery copy remains beside {name} in the recovery folder."));
        }
    }

    /// Every frame: keeps the record of which file this session has open, what that file held, and
    /// which kept copies its work came from beside its journal (so a crash recovers to it), and
    /// once recovered work is saved, drops the copies it holds.
    pub(super) fn track_recovery(&mut self, ctx: &egui::Context) {
        if self.recovery_journal.is_none() {
            return;
        }
        if self.recovered.as_ref().is_some_and(|recovered| !self.session.is_current_document(&recovered.lineage)) {
            // A replacement is not a save of the work promised protection by this copy.
            self.recovered = None;
        }
        let opening = self.files.next_copy().and_then(|next| self.recovery_copy(next));
        self.release_saved_work(opening.as_deref());
        let Some(journal) = &self.recovery_journal else { return };
        let location = self.session.file_status().location;
        let file = match &location {
            // Records hold text; commands name no other files.
            Some(StorageLocation::Path(path)) => Some(path.as_path()).filter(|path| path.to_str().is_some()),
            _ => None,
        };
        let from = self.recovered.as_ref().map(|recovered| recovered.from.as_slice()).unwrap_or_default();
        let (checkpoint, baseline) = (self.session.recovery_checkpoint(), self.session.file_baseline());
        if let Some(wait) = self.recorded_origin.keep(journal, checkpoint, file, baseline, from, std::time::Instant::now()) {
            ctx.request_repaint_after(wait);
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
        self.details.replaced();
        self.centred = false;
        self.forget_places();
    }
}

#[cfg(test)]
mod tests;
