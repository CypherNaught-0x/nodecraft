use super::*;
use crate::app::web_files::{
    Detached, Named, WebFiles,
    tests::{Fake, Script},
};
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};

/// The site's storage, shared by every tab of the origin.
#[derive(Default)]
struct Disk {
    slots: BTreeMap<String, Stored>,
    /// Which tab holds each slot's lock.
    locks: BTreeMap<String, u32>,
    /// Answers for the next writes; none is a success.
    failures: VecDeque<String>,
    /// No Web Locks in this browser.
    no_locks: bool,
    inventories: usize,
    removals: Vec<Vec<String>>,
}

/// One tab's view of the [`Disk`]; its locks go when it does.
struct FakeShelf {
    disk: Rc<RefCell<Disk>>,
    tab: u32,
}

impl Drop for FakeShelf {
    fn drop(&mut self) {
        self.disk.borrow_mut().locks.retain(|_, tab| *tab != self.tab);
    }
}

fn ready<T: 'static>(answer: Result<T, String>) -> PickFuture<T> {
    Box::pin(std::future::ready(answer))
}

impl Shelf for FakeShelf {
    fn slots(&mut self) -> PickFuture<Inventory> {
        let mut disk = self.disk.borrow_mut();
        disk.inventories += 1;
        ready(Ok(disk
            .slots
            .iter()
            .map(|(slot, stored)| {
                let bytes = stored.frames.iter().fold(stored.checkpoint.as_ref().map_or(0, Vec::len), |sum, (_, frame)| sum.saturating_add(frame.len()));
                (
                    slot.clone(),
                    Slot {
                        bytes: bytes.saturating_add(usize::from(stored.held)) as u64,
                        hold_bytes: stored.held.then_some(1),
                        dirty: stored.held || !stored.frames.is_empty(),
                        checkpoint: stored.checkpoint.is_some(),
                    },
                )
            })
            .collect()))
    }
    fn read(&mut self, slot: &str) -> PickFuture<Stored> {
        ready(Ok(self.disk.borrow().slots.get(slot).cloned().unwrap_or_default()))
    }
    fn write(&mut self, writes: Vec<Write>) -> PickFuture<()> {
        let mut disk = self.disk.borrow_mut();
        if let Some(why) = disk.failures.pop_front() {
            return ready(Err(why));
        }
        let removed: Vec<_> = writes.iter().filter_map(|write| if let Write::Remove { slot } = write { Some(slot.clone()) } else { None }).collect();
        if !removed.is_empty() {
            disk.removals.push(removed);
        }
        for write in writes {
            match write {
                Write::Checkpoint { slot, bytes } => {
                    disk.slots.insert(slot, Stored { checkpoint: Some(bytes), ..Stored::default() });
                }
                Write::Frame { slot, seq, bytes } => disk.slots.entry(slot).or_default().frames.push((seq, bytes)),
                Write::Hold { slot } => disk.slots.entry(slot).or_default().held = true,
                Write::Release { slot } => disk.slots.entry(slot).or_default().held = false,
                Write::Remove { slot } => {
                    disk.slots.remove(&slot);
                }
            }
        }
        ready(Ok(()))
    }
    fn claim(&mut self, slot: &str) -> PickFuture<bool> {
        let mut disk = self.disk.borrow_mut();
        if disk.no_locks {
            return ready(Err("this browser can't tell its tabs apart (no Web Locks)".into()));
        }
        if disk.locks.contains_key(slot) {
            return ready(Ok(false));
        }
        disk.locks.insert(slot.to_owned(), self.tab);
        ready(Ok(true))
    }
    fn release(&mut self, slot: &str) {
        let mut disk = self.disk.borrow_mut();
        if disk.locks.get(slot) == Some(&self.tab) {
            disk.locks.remove(slot);
        }
    }
}

/// A tab opening on `disk`; later tabs' slots sort after earlier ones'.
fn tab(disk: &Rc<RefCell<Disk>>, n: u32) -> NodeCraftApp {
    tab_with_budget(disk, n, MAX_RECOVERY_BYTES)
}

/// A tab whose browser writes files as `script` says.
fn tab_with_files(disk: &Rc<RefCell<Disk>>, n: u32, script: &Rc<RefCell<Script>>) -> NodeCraftApp {
    tab_over(disk, n, MAX_RECOVERY_BYTES, Box::new(Fake(Rc::clone(script))))
}

fn tab_with_budget(disk: &Rc<RefCell<Disk>>, n: u32, budget: usize) -> NodeCraftApp {
    tab_over(disk, n, budget, Box::new(Detached))
}

fn tab_over(disk: &Rc<RefCell<Disk>>, n: u32, budget: usize, port: Box<dyn crate::app::web_files::Port>) -> NodeCraftApp {
    let shelf = FakeShelf { disk: Rc::clone(disk), tab: n };
    let recovery = if budget == MAX_RECOVERY_BYTES {
        WebRecovery::new(Box::new(shelf), format!("{n:013x}-00000000"))
    } else {
        WebRecovery::with_budget(Box::new(shelf), format!("{n:013x}-00000000"), budget)
    };
    NodeCraftApp::with_web_files(nodecraft_engine::commands::Services::default(), WebFiles::new(port), Some(recovery)).unwrap()
}

fn slot(n: u32) -> String {
    format!("{n:013x}-00000000")
}

fn frame(app: &mut NodeCraftApp, ctx: &egui::Context) {
    frame_at(app, ctx, 0.0);
}

/// A frame `time` seconds into the page's life.
fn frame_at(app: &mut NodeCraftApp, ctx: &egui::Context, time: f64) {
    let input = egui::RawInput { time: Some(time), ..egui::RawInput::default() };
    let mut output = ctx.run_ui(input, |ui| app.web_recovery_frame(ui.ctx()));
    output.textures_delta.clear();
}

fn add_text(app: &mut NodeCraftApp, n: u8) {
    // Clear of the starter project's own ids.
    let node = nodecraft_graph::Node::new(nodecraft_types::NodeId::from_bytes([0x40 + n; 16]), "source.text");
    app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": node})).unwrap();
}

fn offer(app: &NodeCraftApp) -> Option<&Offer> {
    app.web_recovery.as_ref().and_then(|recovery| recovery.offer.as_ref())
}

/// A tab that made two edits, then went without closing.
fn crashed_tab(disk: &Rc<RefCell<Disk>>, ctx: &egui::Context) -> nodecraft_graph::Project {
    let mut app = tab(disk, 1);
    frame(&mut app, ctx);
    add_text(&mut app, 1);
    frame(&mut app, ctx);
    add_text(&mut app, 2);
    frame(&mut app, ctx);
    app.session.document().clone()
}

#[test]
fn a_reload_offers_the_work_and_recover_restores_it() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let edited = crashed_tab(&disk, &ctx);
    assert_eq!(disk.borrow().slots[&slot(1)].frames.len(), 2, "each edit reached the site's storage");

    let mut app = tab(&disk, 2);
    assert!(app.web_recovery_owns_input(), "nothing edits until the scan is done");
    frame(&mut app, &ctx);
    let found = offer(&app).unwrap().found.as_ref().unwrap();
    assert_eq!((found.changes, found.damaged), (2, false));
    assert!(app.web_recovery_owns_input(), "the question owns input");
    assert!(!app.web_unsaved(), "the starter project isn't work yet");

    app.decide_web_recovery(Choice::Recover);
    assert_eq!(app.session.document(), &edited);
    assert!(!app.web_recovery_owns_input());
    assert!(app.notice.as_deref().unwrap().starts_with("Recovered"));
    assert!(app.web_unsaved(), "the recovered work is unsaved, so leaving asks");
    frame(&mut app, &ctx);
    {
        let disk = disk.borrow();
        assert!(!disk.slots.contains_key(&slot(1)), "the old slot went with the recovery");
        let own = &disk.slots[&slot(2)];
        assert!(own.held && own.frames.is_empty(), "the recovered work is kept in this tab's slot");
    }

    // This tab goes too, before saving: the work is offered again, though no edit followed.
    drop(app);
    let mut app = tab(&disk, 3);
    frame(&mut app, &ctx);
    let found = offer(&app).unwrap().found.as_ref().unwrap();
    assert_eq!(found.changes, 0);
    app.decide_web_recovery(Choice::Recover);
    assert_eq!(app.session.document(), &edited);
}

#[test]
fn discard_removes_the_work() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let _ = crashed_tab(&disk, &ctx);
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    let starter = app.session.document().clone();
    app.decide_web_recovery(Choice::Discard);
    frame(&mut app, &ctx);
    assert_eq!(app.session.document(), &starter);
    assert!(!disk.borrow().slots.contains_key(&slot(1)));
    drop(app);
    let mut app = tab(&disk, 3);
    frame(&mut app, &ctx);
    assert!(offer(&app).is_none());
}

#[test]
fn another_open_tab_keeps_its_work() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let mut first = tab(&disk, 1);
    frame(&mut first, &ctx);
    add_text(&mut first, 1);
    frame(&mut first, &ctx);

    let mut second = tab(&disk, 2);
    frame(&mut second, &ctx);
    assert!(offer(&second).is_none(), "the first tab is still open");
    assert!(!second.web_recovery_owns_input());
    assert_eq!(disk.borrow().slots[&slot(1)].frames.len(), 1, "and its slot is left alone");
}

#[test]
fn slots_without_work_are_removed() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let mut first = tab(&disk, 1);
    frame(&mut first, &ctx);
    drop(first);
    assert!(disk.borrow().slots.contains_key(&slot(1)));
    let mut second = tab(&disk, 2);
    frame(&mut second, &ctx);
    assert!(offer(&second).is_none(), "an untouched starter project isn't offered");
    assert!(!disk.borrow().slots.contains_key(&slot(1)));
}

#[test]
fn a_clean_close_removes_the_slot() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let mut app = tab(&disk, 1);
    frame(&mut app, &ctx);
    app.web_journal(Journal::discard);
    frame(&mut app, &ctx);
    assert!(disk.borrow().slots.is_empty());
}

#[test]
fn a_failed_write_is_said_once_and_leaves_an_older_consistent_state() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let mut app = tab(&disk, 1);
    frame(&mut app, &ctx);
    add_text(&mut app, 1);
    frame(&mut app, &ctx);
    disk.borrow_mut().failures.push_back("this site's browser storage is full".into());
    add_text(&mut app, 2);
    frame(&mut app, &ctx);
    let notice = app.notice.take().unwrap();
    assert!(notice.contains("this site's browser storage is full") && notice.contains("keeps trying"), "{notice}");
    // Later frames would follow a gap: they wait for the slot to be written whole.
    add_text(&mut app, 3);
    frame(&mut app, &ctx);
    assert_eq!(app.notice, None, "said once");
    assert_eq!(disk.borrow().slots[&slot(1)].frames.len(), 1);

    // The next checkpoint (here: a save's) starts the slot over, and frames follow it.
    app.session.dispatch("file.save_as", &json!({"location": "1/forest.ncraft"})).unwrap();
    add_text(&mut app, 4);
    frame(&mut app, &ctx);
    assert_eq!(disk.borrow().slots[&slot(1)].frames.len(), 1);

    disk.borrow_mut().failures.push_back("this site's browser storage is full".into());
    add_text(&mut app, 5);
    frame(&mut app, &ctx);
    assert!(app.notice.is_some(), "a new failure, after writes landed again, is said again");
}

#[test]
fn the_cap_is_the_desktop_journal_cap() {
    let mut journal = Journal::new(slot(1));
    assert!(journal.checkpoint(&vec![0; MAX_JOURNAL_BYTES + 1]).is_err());
    journal.checkpoint(&[0; 8]).unwrap();
    assert!(journal.append(&vec![0; MAX_JOURNAL_BYTES - 8 + 1]).is_err());
    journal.append(&[0; 8]).unwrap();
    assert_eq!(journal.take().len(), 2);
}

#[test]
fn a_failure_drops_what_was_queued_but_keeps_its_removals() {
    let mut journal = Journal::new(slot(1));
    journal.checkpoint(b"fresh").unwrap();
    journal.append(b"after").unwrap();
    journal.remove(slot(8));
    journal.failed(vec![slot(9)]);
    journal.append(b"next").unwrap();
    assert!(journal.take().is_empty(), "frames would follow a gap");
    journal.rebuild().unwrap();
    let writes = journal.take();
    let [Write::Checkpoint { slot: own, bytes }, Write::Remove { slot: first }, Write::Remove { slot: second }] = writes.as_slice() else {
        panic!("{writes:?}");
    };
    assert_eq!((own, bytes.as_slice()), (&slot(1), b"freshafternext".as_slice()), "the slot again, whole");
    assert_eq!((first, second), (&slot(8), &slot(9)));
    journal.rebuild().unwrap();
    assert!(journal.take().is_empty(), "once written whole, nothing more to rebuild");
}

#[test]
fn a_failed_write_is_tried_again_whole_and_then_recovers() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let edited = {
        let mut app = tab(&disk, 1);
        frame(&mut app, &ctx);
        add_text(&mut app, 1);
        frame(&mut app, &ctx);
        disk.borrow_mut().failures.push_back("this site's browser storage is full".into());
        add_text(&mut app, 2);
        frame_at(&mut app, &ctx, 1.0);
        add_text(&mut app, 3);
        frame_at(&mut app, &ctx, 5.0);
        assert_eq!(disk.borrow().slots[&slot(1)].frames.len(), 1, "too soon to try again");
        frame_at(&mut app, &ctx, 1.0 + RETRY_SECS);
        add_text(&mut app, 4);
        frame_at(&mut app, &ctx, 2.0 + RETRY_SECS);
        assert_eq!(disk.borrow().slots[&slot(1)].frames.len(), 1, "written whole, and frames follow it again");
        app.session.document().clone()
    };
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    assert!(!offer(&app).unwrap().found.as_ref().unwrap().damaged);
    app.decide_web_recovery(Choice::Recover);
    assert_eq!(app.session.document(), &edited, "every edit, the failed ones included");
}

#[test]
fn a_removal_that_failed_is_tried_again() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let _ = crashed_tab(&disk, &ctx);
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    disk.borrow_mut().failures.push_back("the browser couldn't write to this site's storage".into());
    app.decide_web_recovery(Choice::Discard);
    frame_at(&mut app, &ctx, 1.0);
    assert!(disk.borrow().slots.contains_key(&slot(1)), "the removal failed");
    frame_at(&mut app, &ctx, 1.0 + RETRY_SECS);
    assert!(!disk.borrow().slots.contains_key(&slot(1)), "and was tried again");
}

#[test]
fn input_is_recoverys_while_it_asks() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let _ = crashed_tab(&disk, &ctx);
    let mut app = tab(&disk, 2);
    let key = egui::Event::Key { key: egui::Key::Delete, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    let input = egui::RawInput { events: vec![key, egui::Event::Text("x".into())], ..egui::RawInput::default() };
    let mut left = None;
    let mut output = ctx.run_ui(input, |ui| {
        app.web_recovery_frame(ui.ctx());
        left = Some(ui.ctx().input(|i| i.events.len()));
    });
    output.textures_delta.clear();
    assert_eq!(left, Some(0), "nothing reaches the canvas behind the question");
}

#[test]
fn a_slot_cut_by_the_cap_is_damaged() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let _ = crashed_tab(&disk, &ctx);
    if let Some(stored) = disk.borrow_mut().slots.get_mut(&slot(1)) {
        stored.truncated = true;
    }
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    let found = offer(&app).unwrap().found.as_ref().unwrap();
    assert_eq!((found.changes, found.damaged), (2, true));
}

#[test]
fn a_damaged_slot_offers_what_replays() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let _ = crashed_tab(&disk, &ctx);
    if let Some((_, last)) = disk.borrow_mut().slots.get_mut(&slot(1)).and_then(|stored| stored.frames.last_mut()) {
        last.truncate(last.len() / 2);
    }
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    let found = offer(&app).unwrap().found.as_ref().unwrap();
    assert_eq!((found.changes, found.damaged), (1, true));
}

#[test]
fn a_slot_with_an_unreadable_change_offers_the_part_before_it_and_is_kept() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let _ = crashed_tab(&disk, &ctx);
    let json = br#"{"from":"a newer version"}"#;
    let mut payload = (json.len() as u64).to_le_bytes().to_vec();
    payload.extend_from_slice(json);
    payload.extend_from_slice(&0u64.to_le_bytes());
    let mut bytes = (payload.len() as u64).to_le_bytes().to_vec();
    bytes.extend_from_slice(blake3::hash(&payload).as_bytes());
    bytes.extend_from_slice(&payload);
    if let Some((_, last)) = disk.borrow_mut().slots.get_mut(&slot(1)).and_then(|stored| stored.frames.last_mut()) {
        *last = bytes;
    }
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    let found = offer(&app).unwrap().found.as_ref().unwrap();
    assert_eq!((found.changes, found.damaged, found.partial), (1, true, true));
    app.decide_web_recovery(Choice::Recover);
    for _ in 0..4 {
        frame(&mut app, &ctx);
    }
    assert!(app.notice.as_ref().is_some_and(|notice| notice.contains("Recovered a part of")));
    assert!(disk.borrow().slots.contains_key(&slot(1)), "the rest stays in the browser");
    assert!(disk.borrow().slots.contains_key(&slot(2)), "and the recovered part is in this tab's slot");
}

/// A copy of a kept version may be the only place that state is in: leaving asks, and a tab that goes
/// all the same leaves it to be offered.
#[test]
fn an_opened_copy_is_unsaved_work_and_is_offered_after_a_reload() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let mut app = tab(&disk, 1);
    frame(&mut app, &ctx);
    add_text(&mut app, 1);
    let id = nodecraft_types::VersionId::from_bytes([9; 16]);
    app.session.dispatch("version.save", &json!({"id": id, "name": "First cut", "at_ms": 1u64})).unwrap();
    add_text(&mut app, 2);
    let kept = crate::app::versions::Kept { command: "version.open", params: json!({"id": id}), name: "“First cut”".into() };
    app.web_open_kept(&kept);
    assert!(app.notice.as_deref().is_some_and(|said| said.contains("open as an unsaved copy")), "{:?}", app.notice);
    assert!(app.web_unsaved(), "leaving the page, or opening something else, asks");
    frame(&mut app, &ctx);
    let copy = app.session.document().clone();
    drop(app);
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    assert_eq!(offer(&app).unwrap().found.as_ref().unwrap().snapshot.project, copy);
}

#[test]
fn an_unreadable_slot_can_be_kept_for_later() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    disk.borrow_mut().slots.insert(slot(1), Stored { checkpoint: Some(b"not a checkpoint".to_vec()), ..Stored::default() });
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    assert!(offer(&app).unwrap().found.is_err());
    app.decide_web_recovery(Choice::Later);
    frame(&mut app, &ctx);
    assert!(disk.borrow().slots.contains_key(&slot(1)), "kept");
    drop(app);
    let mut app = tab(&disk, 3);
    frame(&mut app, &ctx);
    assert!(offer(&app).is_some(), "and asked about again");
}

#[test]
fn without_web_locks_nothing_is_kept_and_that_is_said() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    disk.borrow_mut().no_locks = true;
    let mut app = tab(&disk, 1);
    frame(&mut app, &ctx);
    assert!(app.notice.as_deref().unwrap().contains("can't keep unsaved work"));
    assert!(!app.web_recovery_owns_input());
    add_text(&mut app, 1);
    frame(&mut app, &ctx);
    assert!(disk.borrow().slots.is_empty());
}

#[test]
fn a_long_title_stays_one_short_line() {
    assert_eq!(quoted("  "), "an untitled project");
    assert_eq!(quoted("Forest\nwalk"), "“Forest walk”");
    assert_eq!(quoted(&"x".repeat(100)), format!("“{}…”", "x".repeat(80)));
}

fn stored_size(stored: &Stored) -> usize {
    stored.checkpoint.as_ref().map_or(0, Vec::len) + stored.frames.iter().map(|(_, bytes)| bytes.len()).sum::<usize>() + usize::from(stored.held)
}

#[test]
fn cleanup_reaches_clean_and_checkpointless_slots_beyond_the_offer_window() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    crashed_tab(&disk, &ctx);
    let mut clean = disk.borrow().slots[&slot(1)].clone();
    clean.frames.clear();
    for n in 2..=20 {
        disk.borrow_mut().slots.insert(slot(n), clean.clone());
    }
    disk.borrow_mut().slots.insert(slot(0), Stored { frames: vec![(1, b"orphan frame".to_vec())], ..Stored::default() });
    let mut app = tab(&disk, 30);
    frame(&mut app, &ctx);
    let disk = disk.borrow();
    assert_eq!(disk.removals.len(), 1, "one atomic cleanup batch, including entries past the offer window");
    assert_eq!(disk.removals.first().unwrap().len(), 20);
    assert_eq!(disk.slots.keys().cloned().collect::<Vec<_>>(), [slot(1), slot(30)], "recoverable work outside the window stays under budget");
    assert!(!disk.locks.contains_key(&slot(1)), "inventory does not reserve unoffered work");
}

#[test]
fn total_budget_prunes_oldest_unlocked_work_and_reports_the_count() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    crashed_tab(&disk, &ctx);
    let stored = disk.borrow().slots[&slot(1)].clone();
    let base = stored.checkpoint.as_ref().unwrap().len();
    let budget = 3 * stored_size(&stored) + base;
    for n in 2..=12 {
        disk.borrow_mut().slots.insert(slot(n), stored.clone());
    }
    let mut app = tab_with_budget(&disk, 20, budget);
    frame(&mut app, &ctx);
    assert_eq!(offer(&app).unwrap().slot, slot(12), "the newest recovery copy remains offered");
    assert!(app.notice.as_deref().unwrap().contains("Removed 9 old recovery copies"));
    let disk = disk.borrow();
    assert_eq!(disk.slots.keys().cloned().collect::<Vec<_>>(), [slot(10), slot(11), slot(12), slot(20)]);
    assert!(disk.slots.values().map(stored_size).sum::<usize>() <= budget);
    assert!(!disk.locks.contains_key(&slot(10)) && !disk.locks.contains_key(&slot(11)), "other pages may offer the retained copies");
    assert_eq!(disk.locks.get(&slot(12)), Some(&20), "the offered copy stays protected");
    assert_eq!(disk.removals.len(), 1, "all old entries, including those outside MAX_SCAN, are removed together");
}

#[test]
fn an_old_open_tab_is_never_pruned_even_if_it_exceeds_the_budget() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    crashed_tab(&disk, &ctx);
    let stored = disk.borrow().slots[&slot(1)].clone();
    for n in 2..=4 {
        disk.borrow_mut().slots.insert(slot(n), stored.clone());
    }
    disk.borrow_mut().locks.insert(slot(1), 77);
    let mut app = tab_with_budget(&disk, 20, 0);
    frame(&mut app, &ctx);
    let disk = disk.borrow();
    assert_eq!(disk.slots.keys().cloned().collect::<Vec<_>>(), [slot(1), slot(4), slot(20)], "open tabs and the offered copy are protected even over budget");
    assert_eq!(disk.locks.get(&slot(1)), Some(&77));
    assert_eq!(stored_size(&disk.slots[&slot(1)]), stored_size(&stored));
}

#[test]
fn growing_work_prunes_old_copies_in_its_write_batch() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    crashed_tab(&disk, &ctx);
    let stored = disk.borrow().slots[&slot(1)].clone();
    disk.borrow_mut().slots.insert(slot(2), stored.clone());
    let base = stored.checkpoint.as_ref().unwrap().len();
    let inventories = disk.borrow().inventories;
    let mut app = tab_with_budget(&disk, 20, 2 * stored_size(&stored) + base);
    frame(&mut app, &ctx);
    assert_eq!(disk.borrow().inventories, inventories + 1, "small writes reuse the complete startup inventory");
    app.decide_web_recovery(Choice::Later);
    add_text(&mut app, 3);
    frame(&mut app, &ctx);
    assert!(app.notice.as_deref().unwrap().contains("Removed 1 old recovery copy"));
    let disk = disk.borrow();
    assert!(!disk.slots.contains_key(&slot(1)), "oldest abandoned work makes room for the growing tab");
    assert!(disk.slots.contains_key(&slot(2)), "the previously offered copy is still claimed until the page exits");
    assert_eq!(disk.slots[&slot(20)].frames.len(), 1, "the new frame landed with the cleanup");
    assert_eq!(disk.inventories, inventories + 2, "refresh only at the budget boundary");
}

#[test]
fn failed_budget_pruning_keeps_copies_and_releases_temporary_claims() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    crashed_tab(&disk, &ctx);
    let stored = disk.borrow().slots[&slot(1)].clone();
    disk.borrow_mut().slots.insert(slot(2), stored.clone());
    let base = stored.checkpoint.as_ref().unwrap().len();
    let mut app = tab_with_budget(&disk, 20, 2 * stored_size(&stored) + base);
    frame(&mut app, &ctx);
    app.decide_web_recovery(Choice::Later);
    disk.borrow_mut().failures.push_back("this site's browser storage is full".into());
    add_text(&mut app, 3);
    frame_at(&mut app, &ctx, 1.0);
    assert!(app.notice.as_deref().unwrap().contains("keeps trying"));
    {
        let disk = disk.borrow();
        assert!(disk.slots.contains_key(&slot(1)), "pruning and publication both rolled back");
        assert!(disk.slots[&slot(20)].frames.is_empty());
        assert!(!disk.locks.contains_key(&slot(1)), "a failed transaction does not reserve its prune candidates");
    }
    frame_at(&mut app, &ctx, 1.0 + RETRY_SECS);
    assert!(!disk.borrow().slots.contains_key(&slot(1)), "retry inventories storage again and prunes atomically");
    assert!(app.notice.as_deref().unwrap().contains("Removed 1 old recovery copy"));
}

#[test]
fn deferred_or_failed_recovery_stays_reserved_when_pruning_cannot_reach_the_budget() {
    for failed_recover in [false, true] {
        let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
        crashed_tab(&disk, &ctx);
        let stored = disk.borrow().slots[&slot(1)].clone();
        let mut kept = stored.clone();
        if !failed_recover {
            kept.checkpoint = Some(b"damaged checkpoint kept by the user".to_vec());
        }
        disk.borrow_mut().slots.insert(slot(2), kept);
        let mut app = tab(&disk, 20);
        frame(&mut app, &ctx);
        assert_eq!(offer(&app).unwrap().slot, slot(2));
        assert_eq!(offer(&app).unwrap().found.is_ok(), failed_recover, "the Later case exercises the corrupt-record Keep choice");
        if failed_recover {
            // The question refuses edits; one that got past it makes the recovery fail.
            app.session.hold_for_recovery(false);
            add_text(&mut app, 3);
            app.decide_web_recovery(Choice::Recover);
            assert!(app.notice.as_deref().unwrap().contains("offered again next time"));
        } else {
            app.decide_web_recovery(Choice::Later);
            add_text(&mut app, 3);
        }
        app.web_recovery.as_mut().unwrap().budget = 0;
        frame(&mut app, &ctx);
        {
            let disk = disk.borrow();
            assert!(!disk.slots.contains_key(&slot(1)), "the older abandoned copy was pruned");
            assert!(disk.slots.contains_key(&slot(2)), "pruning must stop before the deferred copy even above budget");
            assert_eq!(disk.locks.get(&slot(2)), Some(&20), "temporary cleanup must not release a long-term reservation");
        }
        drop(app);
        assert!(!disk.borrow().locks.contains_key(&slot(2)), "only page exit releases the deferred reservation");
    }
}

#[test]
fn pruning_never_borrows_an_existing_claim_as_temporary_deletion_authority() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    crashed_tab(&disk, &ctx);
    disk.borrow_mut().locks.insert(slot(1), 20);
    let shelf: Rc<RefCell<Box<dyn Shelf>>> = Rc::new(RefCell::new(Box::new(FakeShelf { disk: Rc::clone(&disk), tab: 20 })));
    let mut writing: PickFuture<Written> = Box::pin(maintenance::write(Rc::clone(&shelf), Vec::new(), None, Vec::new(), 0));
    let Poll::Ready(written) = poll(&mut writing, &ctx) else { panic!("the fake shelf never waits") };
    assert_eq!(written.unwrap().pruned, 0, "an existing claim never becomes temporary deletion authority");
    assert!(disk.borrow().slots.contains_key(&slot(1)));
    assert_eq!(disk.borrow().locks.get(&slot(1)), Some(&20));
}

#[test]
fn cleanup_preserves_recovery_guidance_and_replaces_its_previous_count() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    crashed_tab(&disk, &ctx);
    let stored = disk.borrow().slots[&slot(1)].clone();
    disk.borrow_mut().slots.insert(slot(2), stored.clone());
    let mut app = tab(&disk, 20);
    frame(&mut app, &ctx);
    app.decide_web_recovery(Choice::Recover);
    app.web_recovery.as_mut().unwrap().budget = 0;
    frame(&mut app, &ctx);
    assert!(app.notice.as_deref().unwrap().contains("Save it to a file to keep it."));
    assert!(app.notice.as_deref().unwrap().contains("Removed 1 old recovery copy"));
    disk.borrow_mut().slots.insert(slot(0), stored);
    frame_at(&mut app, &ctx, INVENTORY_SECS);
    let notice = app.notice.as_deref().unwrap();
    assert!(notice.contains("Save it to a file to keep it."));
    assert_eq!(notice.matches("Removed 1 old recovery copy").count(), 1, "periodic cleanup replaces its suffix instead of growing the notice");
}

#[test]
fn periodic_inventory_catches_another_tabs_growth_and_close_without_own_writes() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let mut first = tab(&disk, 1);
    frame(&mut first, &ctx);
    add_text(&mut first, 1);
    frame(&mut first, &ctx);
    let stored = disk.borrow().slots[&slot(1)].clone();
    let base = stored.checkpoint.as_ref().unwrap().len();
    let mut second = tab_with_budget(&disk, 2, stored_size(&stored) + base);
    frame(&mut second, &ctx);
    assert!(offer(&second).is_none(), "the other tab was open during our initial inventory");
    add_text(&mut first, 2);
    frame_at(&mut first, &ctx, 1.0);
    drop(first);
    frame_at(&mut second, &ctx, INVENTORY_SECS - 1.0);
    assert!(disk.borrow().slots.contains_key(&slot(1)), "the bounded refresh interval has not elapsed");
    frame_at(&mut second, &ctx, INVENTORY_SECS);
    assert!(!disk.borrow().slots.contains_key(&slot(1)), "closed-tab growth is noticed even with no local writes or quota error");
    assert!(disk.borrow().slots[&slot(2)].frames.is_empty(), "this tab did not need to edit to trigger cleanup");
    assert!(second.notice.as_deref().unwrap().contains("Removed 1 old recovery copy"));
}

#[test]
fn a_scan_cleanup_failure_does_not_claim_other_tabs_recovery_copies() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    crashed_tab(&disk, &ctx);
    let stored = disk.borrow().slots[&slot(1)].clone();
    disk.borrow_mut().slots.insert(slot(2), stored.clone());
    disk.borrow_mut().failures.push_back("storage unavailable".into());
    let mut app = tab_with_budget(&disk, 20, 0);
    frame(&mut app, &ctx);
    let disk = disk.borrow();
    assert!(disk.slots.contains_key(&slot(1)) && disk.slots.contains_key(&slot(2)));
    assert!(!disk.locks.contains_key(&slot(1)) && !disk.locks.contains_key(&slot(2)));
    assert!(app.notice.as_deref().unwrap().contains("can't keep unsaved work"));
}

#[test]
#[ignore = "manual public-safe #726 evidence; requires NODECRAFT_REVIEW_EVIDENCE"]
fn render_browser_recovery_budget_evidence() {
    use egui_kittest::kittest::Queryable;

    let folder = std::path::PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    for pruning in [false, true] {
        let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
        crashed_tab(&disk, &ctx);
        let stored = disk.borrow().slots[&slot(1)].clone();
        let base = stored.checkpoint.as_ref().unwrap().len();
        for n in 2..=12 {
            disk.borrow_mut().slots.insert(slot(n), stored.clone());
        }
        let budget = if pruning { 3 * stored_size(&stored) + base } else { MAX_RECOVERY_BYTES };
        let app = tab_with_budget(&disk, 20, budget);
        let mut h = egui_kittest::Harness::builder().wgpu().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(
            |ui, app: &mut NodeCraftApp| {
                // Native evidence drives the browser-only frame hook explicitly.
                app.web_recovery_frame(ui.ctx());
                app.show(ui);
            },
            app,
        );
        crate::theme::apply(&h.ctx, crate::theme::ThemeKind::Dark);
        h.run();
        h.render().unwrap().save(folder.join(if pruning { "after-budget-cleanup.png" } else { "before-budget-cleanup.png" })).unwrap();
    }
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    // Keep the evidence on a real starter-project node; the crash-test helper deliberately
    // adds an unknown kind to exercise lossless recovery, which distracts from this notice.
    let mut previous = tab(&disk, 1);
    frame(&mut previous, &ctx);
    let (&id, node) = previous.session.document().canvases().get(&previous.canvas).unwrap().nodes().iter().next().unwrap();
    let pos = serde_json::json!({"x": node.pos.x + 24.0, "y": node.pos.y + 24.0});
    previous.session.dispatch("node.move", &serde_json::json!({"canvas": previous.canvas, "id": id, "pos": pos})).unwrap();
    frame(&mut previous, &ctx);
    drop(previous);
    let stored = disk.borrow().slots[&slot(1)].clone();
    disk.borrow_mut().slots.insert(slot(2), stored);
    let mut app = tab(&disk, 20);
    frame(&mut app, &ctx);
    app.decide_web_recovery(Choice::Recover);
    app.web_recovery.as_mut().unwrap().budget = 0;
    frame_at(&mut app, &ctx, INVENTORY_SECS);
    let notice = app.notice.as_deref().unwrap();
    assert!(notice.contains("Save it to a file") && notice.contains("Removed 1 old recovery copy"));
    let mut h = egui_kittest::Harness::builder().wgpu().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            app.web_recovery_frame(ui.ctx());
            app.show(ui);
        },
        app,
    );
    crate::theme::apply(&h.ctx, crate::theme::ThemeKind::Dark);
    h.run();
    // Capture a fresh frame after maintenance and the anchored notice layout have settled.
    h.step();
    h.get_by_label_contains("Removed 1 old recovery copy");
    h.render().unwrap().save(folder.join("recovered-budget-guidance-final.png")).unwrap();
}

/// A frame as the page draws it: the files' turn, then recovery's.
fn page_frame(app: &mut NodeCraftApp, ctx: &egui::Context, time: f64) {
    let input = egui::RawInput { time: Some(time), ..egui::RawInput::default() };
    let mut output = ctx.run_ui(input, |ui| {
        app.web_files_frame(ui.ctx());
        app.web_recovery_frame(ui.ctx());
    });
    output.textures_delta.clear();
}

/// Saves as a file named "forest.ncraft", which the browser answers with `written`.
fn save_as(app: &mut NodeCraftApp, ctx: &egui::Context, script: &Rc<RefCell<Script>>, written: Result<(), String>) {
    script.borrow_mut().names.push_back(Ok(Some(Named { name: "forest.ncraft".into(), target: Some(1) })));
    script.borrow_mut().writes.push_back(written);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.web_file("file.save_as", ui.ctx());
    });
    output.textures_delta.clear();
}

/// documents-4: the session counts a save done before the browser has written the file, so its
/// clean checkpoint is unsaved work until then, and a reload must offer it.
#[test]
fn a_save_the_browser_did_not_write_is_offered_after_a_reload() {
    let (disk, ctx, script) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default(), Rc::<RefCell<Script>>::default());
    let mut app = tab_with_files(&disk, 1, &script);
    page_frame(&mut app, &ctx, 0.0);
    add_text(&mut app, 1);
    save_as(&mut app, &ctx, &script, Err("There isn't enough space to write the file.".into()));
    page_frame(&mut app, &ctx, 1.0);
    page_frame(&mut app, &ctx, 2.0);
    assert!(app.notice.as_deref().unwrap().contains("forest.ncraft wasn't saved"), "{:?}", app.notice);
    assert!(!app.session.file_status().dirty, "the session thinks it is saved");
    let edited = app.session.document().clone();
    drop(app);

    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    assert!(offer(&app).is_some(), "the work is offered");
    assert!(disk.borrow().slots.contains_key(&slot(1)), "and still kept");
    app.decide_web_recovery(Choice::Recover);
    assert_eq!(app.session.document(), &edited);
}

/// The same when the page goes while the browser is still writing, or the save came from somewhere
/// other than the File menu; and nothing is offered once the file has the work.
#[test]
fn a_written_save_leaves_nothing_to_offer_and_an_unfinished_one_does() {
    let (disk, ctx, script) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default(), Rc::<RefCell<Script>>::default());
    let mut app = tab_with_files(&disk, 1, &script);
    page_frame(&mut app, &ctx, 0.0);
    add_text(&mut app, 1);
    save_as(&mut app, &ctx, &script, Ok(()));
    frame(&mut app, &ctx);
    assert!(disk.borrow().slots[&slot(1)].held, "kept until the browser has written the file");
    page_frame(&mut app, &ctx, 1.0);
    page_frame(&mut app, &ctx, 2.0);
    assert!(!disk.borrow().slots[&slot(1)].held);
    assert_eq!(script.borrow().written.len(), 1);

    // Saved again, as the canvas agent would.
    add_text(&mut app, 2);
    script.borrow_mut().writes.extend([Err("The file is in use.".into()), Ok(())]);
    app.session.dispatch("file.save", &json!({})).unwrap();
    page_frame(&mut app, &ctx, 3.0);
    page_frame(&mut app, &ctx, 4.0);
    page_frame(&mut app, &ctx, 5.0);
    assert!(disk.borrow().slots[&slot(1)].held, "that write failed");
    app.session.dispatch("file.save", &json!({})).unwrap();
    page_frame(&mut app, &ctx, 6.0);
    page_frame(&mut app, &ctx, 7.0);
    page_frame(&mut app, &ctx, 8.0);
    assert!(!disk.borrow().slots[&slot(1)].held);
    drop(app);
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    assert!(offer(&app).is_none(), "the file has it all");
    assert!(!disk.borrow().slots.contains_key(&slot(1)));
}

#[test]
fn letting_go_of_a_hold_never_lets_go_of_a_later_one() {
    let mut journal = Journal::new(slot(1));
    journal.checkpoint(b"saved").unwrap();
    let saved = journal.hold();
    journal.checkpoint(b"recovered").unwrap();
    let recovered = journal.hold();
    let _ = journal.take();
    journal.release(saved);
    assert!(journal.held && journal.take().is_empty());
    // While the shelf refuses writes, the slot is only written again whole: without the hold.
    journal.failed(Vec::new());
    journal.release(recovered);
    assert!(journal.take().is_empty());
    journal.rebuild().unwrap();
    assert_eq!(journal.take(), [Write::Checkpoint { slot: slot(1), bytes: b"recovered".to_vec() }]);
}

#[test]
fn nothing_else_edits_the_document_while_the_question_is_open() {
    let (disk, ctx) = (Rc::new(RefCell::new(Disk::default())), egui::Context::default());
    let edited = crashed_tab(&disk, &ctx);
    let mut app = tab(&disk, 2);
    frame(&mut app, &ctx);
    let node = nodecraft_graph::Node::new(nodecraft_types::NodeId::from_bytes([0x60; 16]), "source.text");
    let error = app.session.dispatch("node.add", &json!({"canvas": app.canvas, "node": node})).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Busy);
    app.decide_web_recovery(Choice::Recover);
    assert_eq!(app.session.document(), &edited);
    add_text(&mut app, 3);
}
