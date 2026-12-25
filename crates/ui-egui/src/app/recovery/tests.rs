use super::*;
use crate::app::storage::StorageSetup;
use egui_kittest::{
    Harness,
    kittest::{NodeT as _, Queryable},
};
use serde_json::json;
use std::sync::Arc;

/// A temp folder per test, removed when the test ends.
struct Scratch(PathBuf);
impl Scratch {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("nodecraft-recovery-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn journal(&self) -> PathBuf {
        self.0.join("session.journal")
    }
    fn project(&self) -> PathBuf {
        self.0.join("a.ncraft")
    }
    fn kept_files(&self) -> usize {
        storage::kept_journals(&self.journal()).len()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const ADDED: nodecraft_types::NodeId = nodecraft_types::NodeId::from_bytes([80; 16]);

/// A launch as the desktop app does it: storage over the folder's journal, and the startup question
/// if there is one, read by the person.
fn launch(dir: &Scratch, open: Option<PathBuf>) -> Harness<'static, NodeCraftApp> {
    let app = launching(dir, open);
    let mut h = Harness::builder().with_size(egui::Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    if h.state().recovery.is_some() {
        read(&mut h);
    }
    h
}

/// The time it takes to read the question: the answers that lose the work wait that long.
fn read(h: &mut Harness<'static, NodeCraftApp>) {
    let time = |h: &Harness<'static, NodeCraftApp>| h.ctx.input(|i| i.time);
    let until = time(h) + 1.1;
    while time(h) < until {
        h.step();
    }
}

/// What a launch shows, before its first frame.
fn launching(dir: &Scratch, open: Option<PathBuf>) -> NodeCraftApp {
    let (session, canvas, kept, _) = NodeCraftApp::storage_session(StorageSetup { recovery: dir.journal(), locks: None, open }).unwrap();
    let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
    app.attach_recovery(dir.journal(), kept);
    app
}

/// [`launch`] in a window `width` wide up to the first moment the question is there, with frames as short
/// as a real window's.
fn launch_unread(dir: &Scratch, width: f32) -> Harness<'static, NodeCraftApp> {
    let builder = Harness::builder().with_size(egui::Vec2::new(width, 700.0)).with_step_dt(1.0 / 60.0).with_max_steps(120);
    let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), launching(dir, None));
    h.run_steps(3);
    h
}

/// Steps frames until no file operation runs: "Start from last save" opens on the save thread.
fn settle(h: &mut Harness<'static, NodeCraftApp>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        h.step();
        if h.state().session.file_status().operation.is_none() && !h.state().files.owns_input() {
            h.run();
            return;
        }
        assert!(std::time::Instant::now() < deadline, "the open did not settle");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn add_node(h: &mut Harness<'static, NodeCraftApp>) {
    let canvas = h.state().canvas;
    h.state_mut().session.dispatch("node.create", &json!({"canvas": canvas, "id": ADDED, "kind": "source.text", "pos": {"x": 260.0, "y": 40.0}})).unwrap();
    h.run();
}

/// A session that adds a node and ends without closing its journal, as a crash would. With
/// `saved`, the project was saved to a file first.
fn crash(dir: &Scratch, saved: bool) {
    let mut h = launch(dir, None);
    if saved {
        let location = dir.project().to_str().unwrap().to_owned();
        h.state_mut().session.dispatch("file.save_as", &json!({"location": location})).unwrap();
        h.run();
    }
    add_node(&mut h);
}

fn has_added(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.state().session.document().canvases().values().any(|c| c.nodes().contains_key(&ADDED))
}

fn asked(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Recover unsaved work?").is_some()
}

#[test]
fn recover_brings_the_work_back_unsaved_at_its_file_and_saving_drops_the_copy() {
    let dir = Scratch::new("recover");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    assert!(asked(&h));
    assert!(h.query_by_label_contains("1 unsaved change to a.ncraft can be recovered").is_some());
    assert!(h.query_by_label_contains("as a.ncraft").is_some(), "names the file it goes back to");
    assert!(!has_added(&h), "nothing changes before the person decides");
    assert_eq!(dir.kept_files(), 1, "the journal is kept until then");
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h), "the edit is back");
    let status = h.state().session.file_status();
    assert!(status.dirty, "unsaved");
    assert_eq!(status.location, Some(StorageLocation::Path(dir.project())), "at the file its session had open");
    assert!(h.state().notice.as_deref().is_some_and(|n| n.starts_with("Recovered")));
    assert!(!asked(&h));
    assert_eq!(dir.kept_files(), 1, "kept until it's saved");
    // ⌘S saves it there, and only then is the copy dropped.
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    h.run();
    assert_eq!(dir.kept_files(), 0);
    assert!(!storage::location_file(&dir.journal().with_file_name("session.journal.unrecovered-1")).exists());
}

/// The window is minimised while it recovers: the work is there without a frame being drawn, and the
/// person is told when they are back.
#[test]
fn work_recovered_out_of_sight_is_there_before_the_window_is_drawn() {
    let dir = Scratch::new("recover-out-of-sight");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    h.get_by_label("Recover").click();
    h.step();
    assert!(h.state().files.owns_input() && !has_added(&h), "it is still being restored");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.state().files.owns_input() {
        assert!(std::time::Instant::now() < deadline, "the recovery never ended");
        std::thread::sleep(std::time::Duration::from_millis(1));
        let ctx = h.ctx.clone();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| eframe::App::logic(h.state_mut(), ctx, &mut eframe::Frame::_new_kittest()));
    }
    assert!(has_added(&h) && h.state().recovery.is_none());
    h.run();
    assert!(!asked(&h) && h.query_by_label_contains("Recovered a.ncraft").is_some());
}

#[test]
fn recovered_work_not_yet_saved_survives_a_quit_and_is_offered_again() {
    let dir = Scratch::new("quit");
    crash(&dir, false);
    let mut h = launch(&dir, None);
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h));
    // A clean quit before saving.
    h.state_mut().close_storage();
    drop(h);
    let mut h = launch(&dir, None);
    assert!(asked(&h), "the recovered work is offered again, not lost");
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h));
    // And a crash after recovering, with more edits, offers the newer copy, which holds both.
    let canvas = h.state().canvas;
    let more = nodecraft_types::NodeId::from_bytes([81; 16]);
    h.state_mut().session.dispatch("node.create", &json!({"canvas": canvas, "id": more, "kind": "source.text", "pos": {"x": 0.0, "y": 400.0}})).unwrap();
    h.run();
    drop(h);
    let mut h = launch(&dir, None);
    assert_eq!(dir.kept_files(), 2);
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h) && h.state().session.document().canvases().values().any(|c| c.nodes().len() > 1));
    // Resolving one selected copy does not prove any other snapshot is subsumed.
    drop(h);
    let mut h = launch(&dir, None);
    let selected = h.state().recovery.as_ref().unwrap().kept.clone();
    let others: Vec<_> = storage::kept_journals(&dir.journal())
        .into_iter()
        .filter(|path| path != &selected)
        .map(|path| {
            let bytes = std::fs::read(&path).unwrap();
            (path, bytes)
        })
        .collect();
    assert!(!others.is_empty());
    h.get_by_label("Discard these changes").click();
    settle(&mut h);
    assert!(!selected.exists());
    for (path, bytes) in others {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn start_from_last_save_opens_that_file_and_says_so() {
    let dir = Scratch::new("discard");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    h.get_by_label("Start from last save").click();
    settle(&mut h);
    assert!(!has_added(&h));
    let status = h.state().session.file_status();
    assert!(!status.dirty);
    assert_eq!(status.location, Some(StorageLocation::Path(dir.project())), "the last save is open");
    assert_eq!(h.state().notice.as_deref(), Some("Started from the last save; the selected unsaved recovery copy was discarded."));
    assert_eq!(dir.kept_files(), 0, "discarded on the person's word");
    assert!(!asked(&h));
    // An untitled project's work is simply discarded.
    let dir = Scratch::new("discard-untitled");
    crash(&dir, false);
    let mut h = launch(&dir, None);
    assert!(h.query_by_label("Start from last save").is_none(), "there is no last save");
    h.get_by_label("Discard these changes").click();
    settle(&mut h);
    assert!(!has_added(&h));
    assert_eq!(h.state().notice.as_deref(), Some("The selected unsaved recovery copy was discarded."));
}

#[test]
fn keys_and_paste_wait_while_the_question_is_open() {
    let dir = Scratch::new("keys");
    crash(&dir, false);
    let mut h = launch(&dir, None);
    let before = h.state().session.document().clone();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.key_press(egui::Key::Delete);
    h.event(egui::Event::Paste("a pasted note".into()));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::D);
    h.run();
    assert_eq!(h.state().session.document(), &before, "nothing reached the canvas");
    assert!(!h.state().session.can_undo());
    assert!(asked(&h));
    // Recovery still works afterwards.
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h));
}

#[test]
fn a_damaged_journal_offers_what_replays_and_an_unreadable_one_is_kept() {
    // Damaged: a stray tail after the last whole frame.
    let dir = Scratch::new("damaged");
    crash(&dir, false);
    let mut bytes = std::fs::read(dir.journal()).unwrap();
    bytes.extend_from_slice(b"\x00\x01garbage tail");
    std::fs::write(dir.journal(), &bytes).unwrap();
    let mut h = launch(&dir, None);
    assert!(asked(&h));
    h.get_by_label("Recovery stopped at an incomplete or damaged record. Only complete changes before that point are included.");
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h), "the whole frames before the damage are recovered");
    // Unreadable: nothing replays; the file is kept and named, and not asked about again.
    let dir = Scratch::new("unreadable");
    std::fs::write(dir.journal(), b"not a journal at all").unwrap();
    let mut h = launch(&dir, None);
    assert!(h.query_by_label_contains("can't be replayed").is_some());
    assert!(h.query_by_label_contains("session.journal.unrecovered-1").is_some());
    h.get_by_label("Continue").click();
    h.run();
    assert_eq!(dir.kept_files(), 1, "kept for the person to deal with");
    assert!(!asked(&h));
    h.state_mut().close_storage();
    drop(h);
    let h = launch(&dir, None);
    assert!(!asked(&h), "shown once");
    assert_eq!(dir.kept_files(), 1);
}

#[test]
fn a_clean_previous_session_asks_nothing() {
    let dir = Scratch::new("clean");
    let mut h = launch(&dir, None);
    h.state_mut().close_storage();
    drop(h);
    let h = launch(&dir, None);
    assert!(!asked(&h));
    assert!(h.state().recovery.is_none());
}

#[test]
fn the_open_file_is_recorded_beside_the_journal() {
    let dir = Scratch::new("location");
    let mut h = launch(&dir, None);
    assert_eq!(storage::recorded_location(&dir.journal()), None, "untitled");
    let location = dir.project().to_str().unwrap().to_owned();
    h.state_mut().session.dispatch("file.save_as", &json!({"location": location})).unwrap();
    h.run();
    assert_eq!(storage::recorded_location(&dir.journal()), Some(dir.project()));
}

#[test]
#[ignore = "manual public-safe PR evidence"]
fn render_recovery_review_evidence() {
    let folder = PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let dir = Scratch::new("evidence");
    crash(&dir, true);
    let (session, canvas, kept, _) = NodeCraftApp::storage_session(StorageSetup { recovery: dir.journal(), locks: None, open: None }).unwrap();
    let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
    app.attach_recovery(dir.journal(), kept);
    let mut h = Harness::builder().wgpu().with_size(egui::Vec2::new(1200.0, 800.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    crate::theme::apply(&h.ctx, crate::theme::ThemeKind::Dark);
    h.run();
    h.render().unwrap().save(folder.join("prompt.png")).unwrap();
    h.get_by_label("Recover").click();
    settle(&mut h);
    h.run();
    h.render().unwrap().save(folder.join("recovered.png")).unwrap();
}

#[test]
fn genuine_comments_v2_journal_is_offered_recovered_and_saved_by_the_desktop() {
    let dir = Scratch::new("classic-v2");
    let bytes = include_bytes!("../../../../format/tests/fixtures/v2/comments-v2.ncrj");
    std::fs::write(dir.journal(), bytes).unwrap();
    let expected = nodecraft_format::journal::recover(bytes).unwrap().snapshot.project;
    let mut h = launch(&dir, None);
    assert!(asked(&h));
    assert_eq!(h.state().recovery.as_ref().unwrap().found.as_ref().unwrap().changes, 3);
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert_eq!(*h.state().session.document(), expected);
    assert!(h.state().session.document().canvases().values().any(|canvas| !canvas.comments().is_empty()));
    h.state_mut().session.dispatch("file.save_as", &json!({"location":dir.project().to_str().unwrap()})).unwrap();
    h.run();
    assert_eq!(nodecraft_format::decode(&std::fs::read(dir.project()).unwrap()).unwrap().project, expected);
    assert_eq!(dir.kept_files(), 0);
}

#[test]
fn native_offer_keeps_private_asset_ranges_after_its_reader_and_source_are_gone() {
    use nodecraft_format::{ArchivePlan, CheckpointPlan, NativeStorage, ProjectStorage};
    let dir = Scratch::new("native-source-lifetime");
    let path = dir.journal();
    let mut snapshot = nodecraft_format::decode(include_bytes!("../../../../format/tests/fixtures/v2/comments-v2.ncraft")).unwrap();
    let hash = *snapshot.assets.hashes().next().unwrap();
    let expected = snapshot.assets.get(&hash).unwrap().to_vec();
    {
        let mut native = NativeStorage::new(path.clone()).unwrap();
        snapshot.assets = snapshot.assets.in_context(native.asset_context().unwrap(), &Default::default(), &Default::default()).unwrap();
        let archive = ArchivePlan::prepare(&snapshot, native.capability(), &Default::default(), &Default::default()).unwrap();
        native.checkpoint_plan(&CheckpointPlan::new(archive).unwrap(), &Default::default(), &Default::default()).unwrap();
    }
    drop(snapshot);
    let offer = RecoveryOffer::read(path.clone());
    let found = offer.found.as_ref().unwrap();
    assert!(found.snapshot.assets.get(&hash).is_none());
    std::fs::remove_file(path).unwrap();
    let reference = nodecraft_types::AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: Default::default() };
    let lease = found.snapshot.assets.open_verified(&reference, &Default::default(), &Default::default()).unwrap();
    assert_eq!(lease.read_small(1024, &Default::default()).unwrap(), expected);
}

/// Two unrelated crashes share the desktop's one app-global journal folder.
fn mixed_project_crashes(dir: &Scratch) -> (PathBuf, Vec<u8>, nodecraft_graph::Project) {
    use nodecraft_graph::{Canvas, Change, Project};
    use nodecraft_types::{CanvasId, ProjectId};
    let mut other = Project::new(ProjectId::from_bytes([99; 16]), "Public project B").unwrap();
    Change::AddCanvas { canvas: Canvas::new(CanvasId::from_bytes([1; 16]), "Canvas B") }.apply(&mut other).unwrap();
    let b = dir.0.join("b.ncraft");
    std::fs::write(&b, nodecraft_format::encode(&Snapshot { project: other, assets: Default::default(), epoch: 0 }).unwrap()).unwrap();
    crash(dir, true);
    let mut h = launch(dir, None);
    assert!(asked(&h));
    let a_copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let a_bytes = std::fs::read(&a_copy).unwrap();
    // The question refuses other surfaces' commands now; without it (an older version's folder),
    // they reached the session behind it.
    h.state_mut().session.hold_for_recovery(false);
    h.state_mut().session.dispatch("file.open", &json!({"location":b.to_str().unwrap(),"discard_dirty":true})).unwrap();
    add_node(&mut h);
    let expected_b = h.state().session.document().clone();
    assert_eq!(expected_b.id(), ProjectId::from_bytes([99; 16]));
    drop(h); // B crashes; A's earlier kept copy has never been recovered or discarded.
    (a_copy, a_bytes, expected_b)
}

#[test]
fn resolving_project_b_recover_and_save_keeps_project_a_exact_copy() {
    let dir = Scratch::new("cross-project-save-450");
    let (a_copy, a_bytes, expected_b) = mixed_project_crashes(&dir);
    let mut h = launch(&dir, None);
    assert_eq!(h.state().recovery.as_ref().unwrap().found.as_ref().unwrap().snapshot.project, expected_b);
    let selected = h.state().recovery.as_ref().unwrap().kept.clone();
    h.get_by_label("Recover").click();
    settle(&mut h);
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    h.run();
    assert!(a_copy.exists(), "A's never-recovered work must survive saving B");
    assert_eq!(std::fs::read(&a_copy).unwrap(), a_bytes);
    assert!(!selected.exists(), "the explicitly recovered and saved copy can be removed");
    h.state_mut().close_storage();
    drop(h);
    let h = launch(&dir, None);
    assert_eq!(h.state().recovery.as_ref().unwrap().kept, a_copy);
    assert_ne!(h.state().recovery.as_ref().unwrap().found.as_ref().unwrap().snapshot.project, expected_b);
}

#[test]
fn resolving_project_b_start_last_save_keeps_project_a_exact_copy() {
    let dir = Scratch::new("cross-project-discard-450");
    let (a_copy, a_bytes, expected_b) = mixed_project_crashes(&dir);
    let mut h = launch(&dir, None);
    assert_eq!(h.state().recovery.as_ref().unwrap().found.as_ref().unwrap().snapshot.project, expected_b);
    let selected = h.state().recovery.as_ref().unwrap().kept.clone();
    h.get_by_label("Start from last save").click();
    settle(&mut h);
    assert!(a_copy.exists(), "discarding B does not discard A");
    assert_eq!(std::fs::read(&a_copy).unwrap(), a_bytes);
    assert!(!selected.exists());
    assert_eq!(h.state().session.document().id(), expected_b.id());
    assert!(!has_added(&h), "B's saved state is opened");
}

#[test]
fn recovered_unsaved_copy_survives_programmatic_discard_open_of_same_file() {
    let dir = Scratch::new("discard-open-450");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&copy).unwrap();
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h));
    h.state_mut().session.dispatch("file.open", &json!({"location":dir.project().to_str().unwrap(),"discard_dirty":true})).unwrap();
    h.run();
    assert!(!has_added(&h));
    assert!(copy.exists(), "clean named state is not proof of saving recovered work");
    assert_eq!(std::fs::read(copy).unwrap(), bytes);
}

#[test]
fn recovery_modal_owns_command_wheel_zoom() {
    let dir = Scratch::new("modal-zoom-450");
    crash(&dir, false);
    let mut h = launch(&dir, None);
    let view = h.state().view;
    let doc = h.state().session.document().clone();
    h.input_mut().events.extend([
        egui::Event::PointerMoved(egui::pos2(80.0, 120.0)),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            delta: egui::vec2(0.0, -40.0),
            modifiers: egui::Modifiers::COMMAND,
        },
    ]);
    h.step();
    assert!(asked(&h));
    assert_eq!(h.state().view, view, "derived zoom belongs to the recovery prompt");
    assert_eq!(h.state().session.document(), &doc);
}

#[test]
fn full_kept_slots_refuse_before_replacing_the_newest_live_journal() {
    let dir = Scratch::new("full-slots-450");
    crash(&dir, true);
    let live = std::fs::read(dir.journal()).unwrap();
    for n in 1..=storage::MAX_KEPT {
        std::fs::write(dir.0.join(format!("session.journal.unrecovered-{n}")), format!("old retained {n}")).unwrap();
    }
    let result = NodeCraftApp::storage_session(StorageSetup { recovery: dir.journal(), locks: None, open: None });
    let error = result.err().expect("full retention must not silently checkpoint over the newest work");
    assert!(error.message.contains("recovery folder") && error.message.contains("unrecovered"), "the refusal says how to free a slot: {}", error.message);
    assert_eq!(std::fs::read(dir.journal()).unwrap(), live);
    for n in 1..=storage::MAX_KEPT {
        assert_eq!(std::fs::read_to_string(dir.0.join(format!("session.journal.unrecovered-{n}"))).unwrap(), format!("old retained {n}"));
    }
}

#[test]
fn incomplete_header_payload_and_checksum_damage_share_truthful_warning_and_prefix() {
    use nodecraft_format::journal::RecoveryDamageReason;
    for (kind, reason) in
        [Some(RecoveryDamageReason::IncompleteHeader), Some(RecoveryDamageReason::IncompletePayload), Some(RecoveryDamageReason::ChecksumMismatch), None]
            .into_iter()
            .enumerate()
    {
        let dir = Scratch::new(&format!("damage-wording-{kind}-450"));
        let mut h = launch(&dir, None);
        add_node(&mut h);
        let prefix = std::fs::metadata(dir.journal()).unwrap().len() as usize;
        let canvas = h.state().canvas;
        let second = nodecraft_types::NodeId::from_bytes([81; 16]);
        h.state_mut().session.dispatch("node.create", &json!({"canvas":canvas,"id":second,"kind":"source.text","pos":{"x":0.0,"y":400.0}})).unwrap();
        drop(h);
        let mut bytes = std::fs::read(dir.journal()).unwrap();
        match kind {
            0 => bytes.truncate(prefix + 7),
            1 => bytes.truncate(bytes.len() - 1),
            2 => *bytes.last_mut().unwrap() ^= 1,
            _ => {}
        }
        std::fs::write(dir.journal(), bytes).unwrap();
        // Read the damage before the offer pins its native context/lock.
        let replay = storage::replay_kept(&dir.journal()).unwrap();
        assert_eq!(replay.damage.map(|damage| damage.reason), reason);
        drop(replay);
        let mut h = launch(&dir, None);
        let warning = h.query_by_label("Recovery stopped at an incomplete or damaged record. Only complete changes before that point are included.");
        assert_eq!(warning.is_some(), reason.is_some());
        assert!(h.query_by_label_contains("The very last change").is_none());
        h.get_by_label("Recover").click();
        settle(&mut h);
        assert!(has_added(&h), "complete prefix survives {kind}");
        assert_eq!(h.state().session.document().canvases().values().any(|canvas| canvas.nodes().contains_key(&second)), reason.is_none());
    }
}

/// Adds a whole, checksummed change that this version can't read to the end of a journal, and
/// another after it.
fn add_unreadable_change(journal: &Path) {
    use std::io::Write;
    let json = br#"{"from":"a newer version"}"#;
    let mut payload = (json.len() as u64).to_le_bytes().to_vec();
    payload.extend_from_slice(json);
    payload.extend_from_slice(&0u64.to_le_bytes());
    let mut file = std::fs::OpenOptions::new().append(true).open(journal).unwrap();
    for _ in 0..2 {
        file.write_all(&(payload.len() as u64).to_le_bytes()).unwrap();
        file.write_all(blake3::hash(&payload).as_bytes()).unwrap();
        file.write_all(&payload).unwrap();
    }
}

fn save(h: &mut Harness<'static, NodeCraftApp>) {
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    h.run();
    assert!(!h.state().session.file_status().dirty);
}

#[test]
fn the_part_before_an_unreadable_change_is_offered_and_its_copy_outlives_the_save() {
    let dir = Scratch::new("partial");
    crash(&dir, true);
    add_unreadable_change(&dir.journal());
    let mut h = launch(&dir, None);
    assert!(asked(&h));
    assert!(h.query_by_label(PARTIAL).is_some(), "it says that this is only a part");
    assert!(h.query_by_label_contains("1 unsaved change to a.ncraft can be recovered").is_some());
    let kept = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&kept).unwrap();
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h), "what stands before that change is back");
    assert!(h.state().notice.as_ref().is_some_and(|notice| notice.contains("Recovered a part of a.ncraft")));
    save(&mut h);
    assert_eq!(std::fs::read(&kept).unwrap(), bytes, "the rest is still there after saving");
    drop(h);
    let h = launch(&dir, None);
    assert!(!asked(&h), "but it isn't asked about again");
    assert_eq!(dir.kept_files(), 1);
}

#[test]
fn a_partial_copy_outlives_a_save_made_after_another_crash() {
    let dir = Scratch::new("partial-twice");
    crash(&dir, true);
    add_unreadable_change(&dir.journal());
    let mut h = launch(&dir, None);
    let partial = h.state().recovery.as_ref().unwrap().kept.clone();
    h.get_by_label("Recover").click();
    settle(&mut h);
    let canvas = h.state().canvas;
    h.state_mut()
        .session
        .dispatch("node.create", &json!({"canvas":canvas,"id":nodecraft_types::NodeId::from_bytes([81; 16]),"kind":"source.text","pos":{"x":0.0,"y":400.0}}))
        .unwrap();
    h.run();
    drop(h);
    let mut h = launch(&dir, None);
    assert_eq!(dir.kept_files(), 2);
    assert!(h.query_by_label(PARTIAL).is_none(), "this session's own journal is whole");
    h.get_by_label("Recover").click();
    settle(&mut h);
    save(&mut h);
    assert_eq!(storage::kept_journals(&dir.journal()), [partial], "only the copy with nothing left to read went");
    drop(h);
    assert!(!asked(&launch(&dir, None)));
}

#[test]
#[ignore = "manual public-safe #450 evidence; requires NODECRAFT_REVIEW_EVIDENCE and NODECRAFT_450_EXPECT_RETAINED"]
fn render_recovery_safety450_evidence() {
    let folder = PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let dir = Scratch::new("damage-evidence-450");
    crash(&dir, false);
    let mut bytes = std::fs::read(dir.journal()).unwrap();
    bytes.extend_from_slice(b"partial");
    std::fs::write(dir.journal(), bytes).unwrap();
    let mut h = launch(&dir, None);
    h.render().unwrap().save(folder.join("incomplete-record.png")).unwrap();
    drop(h);
    let dir = Scratch::new("failed-open-evidence-450");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let selected = h.state().recovery.as_ref().unwrap().kept.clone();
    std::fs::remove_file(dir.project()).unwrap();
    h.get_by_label("Start from last save").click();
    settle(&mut h);
    let retained = std::env::var("NODECRAFT_450_EXPECT_RETAINED").unwrap() == "1";
    assert_eq!(selected.exists(), retained);
    h.render().unwrap().save(folder.join("failed-last-save.png")).unwrap();
    println!("Actual failed last-save open: selected safety copy retained={retained}");
}

#[test]
fn same_uuid_and_path_divergent_copies_are_not_implicit_ancestors() {
    let dir = Scratch::new("same-uuid-fork-450");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let older = h.state().recovery.as_ref().unwrap().kept.clone();
    let original = std::fs::read(&older).unwrap();
    let old_project = h.state().recovery.as_ref().unwrap().found.as_ref().unwrap().snapshot.project.clone();
    // As an older version's folder would have it: its question let other surfaces edit behind it.
    h.state_mut().session.hold_for_recovery(false);
    h.state_mut().session.dispatch("file.open", &json!({"location":dir.project().to_str().unwrap(),"discard_dirty":true})).unwrap();
    let canvas = h.state().canvas;
    h.state_mut()
        .session
        .dispatch("node.create", &json!({"canvas":canvas,"id":nodecraft_types::NodeId::from_bytes([81;16]),"kind":"source.text","pos":{"x":0,"y":0}}))
        .unwrap();
    h.run();
    drop(h);
    let mut h = launch(&dir, None);
    let selected = h.state().recovery.as_ref().unwrap().kept.clone();
    let fork = h.state().recovery.as_ref().unwrap().found.as_ref().unwrap().snapshot.project.clone();
    assert_eq!(fork.id(), old_project.id());
    assert_ne!(fork, old_project);
    assert_eq!(storage::recorded_location(&older), storage::recorded_location(&selected));
    h.get_by_label("Recover").click();
    settle(&mut h);
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    h.run();
    assert_eq!(std::fs::read(older).unwrap(), original);
    assert!(!selected.exists());
}

#[test]
fn multiple_same_uuid_open_save_calls_between_frames_do_not_save_the_recovered_document() {
    let dir = Scratch::new("many-open-save-450");
    crash(&dir, true);
    let other = dir.0.join("same-uuid-other.ncraft");
    std::fs::copy(dir.project(), &other).unwrap();
    let mut h = launch(&dir, None);
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&copy).unwrap();
    h.get_by_label("Recover").click();
    settle(&mut h);
    for path in [&other, &dir.project()] {
        h.state_mut().session.dispatch("file.open", &json!({"location":path.to_str().unwrap(),"discard_dirty":true})).unwrap();
        h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    }
    h.run();
    assert_eq!(std::fs::read(copy).unwrap(), bytes);
    assert!(h.state().recovered.is_none(), "detached tracking keeps the disk copy");
}

#[test]
fn recovered_replacement_and_save_as_between_frames_keeps_the_original_copy() {
    let dir = Scratch::new("recover-replacement-450");
    crash(&dir, false);
    let mut h = launch(&dir, None);
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&copy).unwrap();
    h.get_by_label("Recover").click();
    settle(&mut h);
    let mut replacement = Snapshot { project: h.state().session.document().clone(), assets: h.state().session.assets().clone(), epoch: 0 };
    nodecraft_graph::Change::SetProjectTitle { title: "Different adopted work".into() }.apply(&mut replacement.project).unwrap();
    h.state_mut().session.recover(replacement, None).unwrap();
    h.state_mut().session.dispatch("file.save_as", &json!({"location":dir.project().to_str().unwrap()})).unwrap();
    h.run();
    assert_eq!(std::fs::read(copy).unwrap(), bytes);
}

#[test]
fn failed_last_save_open_keeps_the_exact_selected_copy() {
    let dir = Scratch::new("failed-open-450");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&copy).unwrap();
    let doc = h.state().session.document().clone();
    std::fs::remove_file(dir.project()).unwrap();
    h.get_by_label("Start from last save").click();
    settle(&mut h);
    assert_eq!(std::fs::read(copy).unwrap(), bytes);
    assert_eq!(h.state().session.document(), &doc);
    assert!(h.state().notice.as_ref().unwrap().contains("kept"));
    // Asked again, it no longer offers a last save that isn't there.
    assert!(asked(&h));
    assert!(h.query_by_label("Start from last save").is_none());
    h.get_by_label("Discard these changes");
}

/// The project's file was moved or deleted since: there is no last save, so the second answer
/// discards, and says so.
#[test]
fn work_whose_file_is_gone_can_be_discarded() {
    let dir = Scratch::new("file-gone");
    crash(&dir, true);
    std::fs::remove_file(dir.project()).unwrap();
    let mut h = launch(&dir, None);
    assert!(h.query_by_label_contains("a.ncraft: not there now.").is_some());
    assert!(h.query_by_label_contains("saving it writes the file again").is_some());
    assert!(h.query_by_label("Start from last save").is_none(), "it could only fail");
    let before = h.state().session.document().clone();
    h.get_by_label("Discard these changes").click();
    settle(&mut h);
    assert!(!asked(&h));
    assert_eq!(dir.kept_files(), 0);
    assert_eq!(h.state().session.document(), &before);
    assert_eq!(h.state().notice.as_deref(), Some("The selected unsaved recovery copy was discarded."));
    assert!(!dir.project().exists());
    drop(h);
    // Or recovered, and its file written again.
    crash(&dir, true);
    std::fs::remove_file(dir.project()).unwrap();
    let mut h = launch(&dir, None);
    h.get_by_label("Recover").click();
    settle(&mut h);
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    assert!(dir.project().exists());
}

/// Steps frames until the question says `text`: its file is looked at on another thread.
fn until_said(h: &mut Harness<'static, NodeCraftApp>, text: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_label_contains(text).is_none() {
        assert!(std::time::Instant::now() < deadline, "the question never said {text:?}");
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.step();
    }
    h.run();
}

/// Follows the file closely from here on.
fn watch_closely(h: &mut Harness<'static, NodeCraftApp>) {
    let ctx = h.ctx.clone();
    let offer = h.state_mut().recovery.as_mut().unwrap();
    offer.watch = None;
    offer.look_again(std::time::Duration::from_millis(20), &ctx);
}

/// The file goes away while "Start from last save" is held down: the answer that deletes the work
/// doesn't take its place under the pointer.
#[test]
fn an_answer_that_goes_away_under_the_pointer_never_becomes_discarding() {
    let dir = Scratch::new("swapped-answer");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let start = h.get_by_label("Start from last save").rect();
    let button = |pressed| egui::Event::PointerButton { pos: start.center(), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.event(egui::Event::PointerMoved(start.center()));
    h.event(button(true));
    h.step();
    std::fs::remove_file(dir.project()).unwrap();
    watch_closely(&mut h);
    until_said(&mut h, "a.ncraft: not there now");
    let discard = h.get_by_label("Discard these changes").rect();
    assert!(start.right() < discard.left(), "{discard:?} and {start:?}");
    h.event(button(false));
    h.run();
    assert!(asked(&h), "nothing was answered");
    assert_eq!(dir.kept_files(), 1);
}

/// Going back to the last save loses the work, so it isn't beside Recover as the second best answer; and
/// no two answers are ever above one another, whichever of them there are.
#[test]
fn start_from_last_save_stands_clear_of_recover_and_of_discarding() {
    let dir = Scratch::new("apart");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let place = |h: &Harness<'static, NodeCraftApp>, label: &str| h.get_by_label(label).rect();
    let clear = |h: &Harness<'static, NodeCraftApp>, answers: &[&str]| {
        let places: Vec<_> = answers.iter().map(|label| place(h, label)).collect();
        for pair in places.windows(2) {
            assert!(pair[0].right() < pair[1].left(), "{answers:?}: {places:?}");
        }
        let recover = places.last().unwrap();
        assert!(places.iter().rev().skip(1).all(|other| other.top() >= recover.bottom()), "a line below Recover: {places:?}");
    };
    clear(&h, &["Start from last save", "Recover"]);
    let start = place(&h, "Start from last save");
    // Tried, and it doesn't open: now discarding is offered too.
    std::fs::write(dir.project(), b"not a NodeCraft project").unwrap();
    h.get_by_label("Start from last save").click();
    settle(&mut h);
    clear(&h, &["Start from last save", "Discard these changes", "Recover"]);
    assert_eq!(place(&h, "Start from last save").x_range(), start.x_range(), "it stays where it was");
}

/// In a window too narrow to give each its place side by side, the answer that has just appeared can't
/// be pressed at once.
#[test]
fn in_a_narrow_window_an_answer_that_has_just_appeared_waits() {
    let dir = Scratch::new("narrow-answer");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    h.set_size(egui::Vec2::new(320.0, 700.0));
    h.run();
    assert!(!h.get_by_label("Start from last save").accesskit_node().is_disabled(), "it has been read");
    std::fs::remove_file(dir.project()).unwrap();
    watch_closely(&mut h);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.query_by_label("Discard these changes").is_none() {
        assert!(std::time::Instant::now() < deadline, "the question never changed");
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.step();
    }
    assert!(h.get_by_label("Discard these changes").accesskit_node().is_disabled());
    h.get_by_label("Discard these changes").click();
    h.step();
    assert!(asked(&h) && dir.kept_files() == 1, "nothing was answered");
    h.run_steps(8);
    h.get_by_label("Discard these changes").click();
    settle(&mut h);
    assert!(!asked(&h));
    assert_eq!(dir.kept_files(), 0);
}

fn waits(h: &Harness<'static, NodeCraftApp>, answer: &str) -> bool {
    h.get_by_label(answer).accesskit_node().is_disabled()
}

/// A press and a release at `at`, a frame each.
fn press_at(h: &mut Harness<'static, NodeCraftApp>, at: egui::Pos2) {
    h.event(egui::Event::PointerMoved(at));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
}

/// The last save doesn't open, so the question is asked again: the second click of a double-click lands
/// on an answer that loses the work and must lose nothing.
#[test]
fn a_double_click_on_start_from_last_save_never_discards_the_work() {
    // Frames between the clicks: as a quick and a slower hand do it, and at once.
    for pause in [6, 18, 0] {
        let dir = Scratch::new(&format!("double-click-{pause}"));
        crash(&dir, true);
        std::fs::write(dir.project(), b"not a NodeCraft project").unwrap();
        // Too narrow for two answers side by side, so one can take the other's place.
        let mut h = launch_unread(&dir, 320.0);
        read(&mut h);
        h.state_mut().session.set_save_runner(Arc::new(Refuses));
        let copy = h.state().recovery.as_ref().unwrap().kept.clone();
        let bytes = std::fs::read(&copy).unwrap();
        let at = h.get_by_label("Start from last save").rect().center();
        press_at(&mut h, at);
        h.run_steps(pause);
        press_at(&mut h, at);
        let on = |answer: &str| h.get_by_label(answer).rect().contains(at);
        assert!(on("Discard these changes") || on("Start from last save"), "the second click was on one of them");
        assert!(asked(&h), "nothing was answered, {pause} frames apart");
        assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the unsaved work is still there");
        assert!(waits(&h, "Discard these changes") && waits(&h, "Start from last save"));
        // Recover loses nothing, so it doesn't wait.
        assert!(!waits(&h, "Recover"));
        h.get_by_label("Recover").click();
        settle(&mut h);
        assert!(has_added(&h));
    }
}

/// However the question comes to be there, the answers that lose the work wait and Recover doesn't.
#[test]
fn answers_that_lose_the_work_wait_whenever_the_question_appears() {
    let check = |h: &mut Harness<'static, NodeCraftApp>, how: &str, answers: &[&str]| {
        assert!(asked(h), "{how}");
        for answer in answers {
            assert!(waits(h, answer), "{how}: {answer}");
        }
        assert!(!waits(h, "Recover"), "{how}");
        read(h);
        for answer in answers {
            assert!(!waits(h, answer), "{how}, once read: {answer}");
        }
    };
    let dir = Scratch::new("waits");
    crash(&dir, true);
    let mut h = launch_unread(&dir, 1000.0);
    check(&mut h, "opened", &["Start from last save"]);
    // Cancelled, it is asked again with the very same answers.
    let gate = Arc::new(Gate::default());
    h.state_mut().session.set_save_runner(gate.clone());
    h.get_by_label("Start from last save").click();
    h.step();
    until_progress(&mut h);
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    gate.release();
    settle(&mut h);
    check(&mut h, "after a cancelled open", &["Start from last save"]);
    // The open fails before the question was away for even one frame.
    h.state_mut().session.set_save_runner(Arc::new(Refuses));
    std::fs::write(dir.project(), b"not a NodeCraft project").unwrap();
    for how in ["after a failed open", "after it failed again"] {
        h.get_by_label("Start from last save").click();
        h.step();
        h.step();
        // The answer says why it waits, and that is true here, where the file neither came nor went. A
        // tooltip takes a pointer that moved some time after the click and then rested.
        h.run_steps(8);
        h.hover_at(h.get_by_label("Discard these changes").rect().center());
        h.run_steps(35);
        h.get_by_label("This question has just appeared or changed. Read it first");
        check(&mut h, how, &["Start from last save", "Discard these changes"]);
    }

    // Work that was never saved has its one other answer on Recover's line.
    let dir = Scratch::new("waits-unsaved");
    crash(&dir, false);
    let mut h = launch_unread(&dir, 1000.0);
    check(&mut h, "opened, never saved", &["Discard these changes"]);
    // And a copy that can't be replayed can be deleted.
    let dir = Scratch::new("waits-unreadable");
    std::fs::write(dir.journal(), b"not a journal at all").unwrap();
    let mut h = launch_unread(&dir, 1000.0);
    assert!(waits(&h, "Delete") && !waits(&h, "Continue"));
    read(&mut h);
    assert!(!waits(&h, "Delete"));
}

/// A file on a disconnected drive isn't there, which doesn't mean there is no saved version; the
/// question follows it while it is open.
#[test]
fn a_file_whose_drive_is_disconnected_is_found_again_while_the_question_is_open() {
    let dir = Scratch::new("drive");
    crash(&dir, true);
    let away = dir.0.join("away.ncraft");
    std::fs::rename(dir.project(), &away).unwrap();
    let mut h = launch(&dir, None);
    assert!(h.query_by_label_contains("a drive or server that is disconnected").is_some());
    assert!(h.query_by_label_contains("no saved version").is_none(), "there may well be one");
    assert!(h.query_by_label("Start from last save").is_none());
    watch_closely(&mut h);
    std::fs::rename(&away, dir.project()).unwrap();
    until_said(&mut h, "a.ncraft: last saved");
    assert!(h.query_by_label_contains("isn't the version").is_none(), "it is the same file, by its content");
    assert!(h.query_by_label("Discard these changes").is_none());
    h.get_by_label("Start from last save");
    // Disconnected again, and back with someone else's version.
    std::fs::rename(dir.project(), &away).unwrap();
    until_said(&mut h, "a.ncraft: not there now");
    let newer = someone_elses_version();
    std::fs::write(dir.project(), &newer).unwrap();
    until_said(&mut h, "it isn't the version this work was made from");
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h));
    assert_eq!(status(&h).location, None, "untitled");
    assert_eq!(std::fs::read(dir.project()).unwrap(), newer);
}

/// A last save that is there but doesn't open must not leave Recover as the only way on.
#[test]
fn work_whose_last_save_does_not_open_can_be_discarded() {
    let dir = Scratch::new("file-broken");
    crash(&dir, true);
    std::fs::write(dir.project(), b"not a NodeCraft project").unwrap();
    let mut h = launch(&dir, None);
    assert!(h.query_by_label("Discard these changes").is_none(), "not before it has been tried");
    h.get_by_label("Start from last save").click();
    settle(&mut h);
    assert!(asked(&h));
    h.get_by_label("Start from last save");
    read(&mut h);
    h.get_by_label("Discard these changes").click();
    settle(&mut h);
    assert!(!asked(&h));
    assert_eq!(dir.kept_files(), 0);
    assert_eq!(std::fs::read(dir.project()).unwrap(), b"not a NodeCraft project");
}

/// When what this session has open can't be recorded beside its journal, the earlier project's
/// record must not send this work to that project's file, nor give up that project's own copy.
#[test]
fn work_whose_file_was_not_recorded_never_goes_to_the_file_recorded_before() {
    use nodecraft_graph::{Canvas, Change, Project};
    use nodecraft_types::{CanvasId, ProjectId};
    // Whether the other project is another file of the same project (a Save As copy) or not.
    for same_id in [false, true] {
        for (blocked, known) in [(&["origin", "location"][..], false), (&["origin"][..], false), (&["location"][..], true)] {
            let dir = Scratch::new("unrecorded");
            crash(&dir, true);
            let a = std::fs::read(dir.project()).unwrap();
            let id = if same_id { nodecraft_format::decode(&a).unwrap().project.id() } else { ProjectId::from_bytes([99; 16]) };
            let mut other = Project::new(id, "Project B").unwrap();
            Change::AddCanvas { canvas: Canvas::new(CanvasId::from_bytes([1; 16]), "Canvas B") }.apply(&mut other).unwrap();
            let b = dir.0.join("b.ncraft");
            std::fs::write(&b, nodecraft_format::encode(&Snapshot { project: other, assets: Default::default(), epoch: 0 }).unwrap()).unwrap();
            // A's unsaved work is recovered, so the record names its copy as this work's ancestor.
            let mut h = launch(&dir, None);
            let a_copy = h.state().recovery.as_ref().unwrap().kept.clone();
            let a_bytes = std::fs::read(&a_copy).unwrap();
            h.get_by_label("Recover").click();
            settle(&mut h);
            for record in blocked {
                std::fs::create_dir(dir.0.join(format!("session.journal.{record}.new"))).unwrap();
            }
            h.state_mut().session.dispatch("file.open", &json!({"location": b.to_str().unwrap(), "discard_dirty": true})).unwrap();
            h.run();
            add_node(&mut h);
            drop(h); // B crashes.
            let mut h = launch(&dir, None);
            assert_eq!(h.query_by_label_contains("couldn't record which file").is_some(), !known, "{blocked:?}");
            h.get_by_label("Recover").click();
            settle(&mut h);
            assert!(has_added(&h));
            assert_eq!(status(&h).location, known.then(|| StorageLocation::Path(b.clone())), "{blocked:?}");
            let saved = if known { b } else { dir.0.join("c.ncraft") };
            h.state_mut().session.dispatch("file.save_as", &json!({"location": saved.to_str().unwrap()})).unwrap();
            h.run();
            assert_eq!(std::fs::read(dir.project()).unwrap(), a, "a.ncraft is untouched");
            assert_eq!(std::fs::read(&a_copy).unwrap(), a_bytes, "and so is the only copy of its unsaved work");
            assert_eq!(dir.kept_files(), 1);
        }
    }
}

/// The same with a copy of the project file: its bytes, and so its checkpoint, are the original's.
#[test]
fn work_on_an_identical_copy_whose_file_was_not_recorded_never_goes_to_the_original() {
    let dir = Scratch::new("unrecorded-identical");
    let mut h = launch(&dir, None);
    h.state_mut().session.dispatch("file.save_as", &json!({"location": dir.project().to_str().unwrap()})).unwrap();
    h.run();
    let a = std::fs::read(dir.project()).unwrap();
    let b = dir.0.join("b.ncraft");
    std::fs::write(&b, &a).unwrap();
    std::fs::create_dir(dir.0.join("session.journal.origin.new")).unwrap();
    h.state_mut().session.dispatch("file.open", &json!({"location": b.to_str().unwrap()})).unwrap();
    h.run();
    add_node(&mut h);
    drop(h); // The crash.
    let mut h = launch(&dir, None);
    assert!(h.query_by_label_contains("couldn't record which file").is_some());
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h));
    assert_eq!(status(&h).location, None, "untitled, not a.ncraft");
    assert_eq!(std::fs::read(dir.project()).unwrap(), a);
}

#[test]
fn pending_offer_never_overwrites_an_intervening_unsaved_recovery() {
    let dir = Scratch::new("pending-adoption-450");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&copy).unwrap();
    let mut replacement = Snapshot { project: h.state().session.document().clone(), assets: h.state().session.assets().clone(), epoch: 0 };
    nodecraft_graph::Change::SetProjectTitle { title: "Intervening unsaved work".into() }.apply(&mut replacement.project).unwrap();
    let expected = replacement.project.clone();
    // The hold keeps other surfaces out; whatever still got past it is not overwritten either.
    h.state_mut().session.hold_for_recovery(false);
    h.state_mut().session.recover(replacement, None).unwrap();
    h.get_by_label("Start from last save").click();
    settle(&mut h);
    assert_eq!(h.state().session.document(), &expected);
    assert_eq!(std::fs::read(copy).unwrap(), bytes);
}

#[test]
fn modal_navigation_inputs_and_choice_frame_do_not_leak_to_the_canvas() {
    for (kind, event) in [
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            delta: egui::vec2(0.0, -40.0),
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            delta: egui::vec2(0.0, -40.0),
            modifiers: egui::Modifiers::COMMAND,
        },
        egui::Event::Zoom(1.2),
        egui::Event::Key { key: egui::Key::Plus, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND },
    ]
    .into_iter()
    .enumerate()
    {
        let dir = Scratch::new(&format!("modal-input-{kind}-450"));
        crash(&dir, false);
        let mut h = launch(&dir, None);
        let view = h.state().view;
        let document = h.state().session.document().clone();
        h.input_mut().events.extend([egui::Event::PointerMoved(egui::pos2(80.0, 120.0)), event]);
        h.step();
        assert_eq!(h.state().view, view, "pending input {kind}");
        assert_eq!(h.state().session.document(), &document);
        // The harness queues one genuine pointer event per frame, including hover before
        // press, just as its other modal-button regressions do. Do not settle idle frames.
        h.get_by_label("Recover").click();
        h.step();
        assert!(h.state().recovery.is_none(), "choice input {kind}");
        assert_eq!(h.state().view.zoom, view.zoom);
        // The recovery restores on the save thread (#367); its progress window owns input
        // until then, and the recovered project is shown once it has.
        settle(&mut h);
        assert_eq!(h.state().view.zoom, view.zoom);
        let settled = h.state().view;
        for _ in 0..12 {
            h.step();
            assert_eq!(h.state().view, settled, "no deferred modal wheel input {kind}");
        }
        let revision = h.state().session.revision();
        h.input_mut().events.extend([egui::Event::PointerMoved(egui::pos2(80.0, 120.0)), egui::Event::Zoom(1.1)]);
        h.step();
        assert!(h.state().view.zoom > settled.zoom, "fresh navigation resumes");
        assert_eq!(h.state().session.revision(), revision);
    }
}

#[test]
fn native_streaming_offer_above_classic_asset_cap_recovers_and_saves_without_resident_fallback() {
    use nodecraft_format::{
        ArchivePlan, AssetStore, CheckpointPlan, NativeStorage, ProjectStorage,
        asset_source::{AssetRange, MemorySource},
    };
    use nodecraft_graph::{Canvas, Change, Node, Project};
    use nodecraft_types::{AssetRef, CanvasId, NodeId, ProjectId, Value};
    use std::sync::Arc;
    let dir = Scratch::new("native-large-450");
    let cancel = Default::default();
    let metrics = Default::default();
    let length = nodecraft_format::MAX_ASSET_BYTES + 1;
    let mut native = NativeStorage::new(dir.journal()).unwrap();
    let mut assets = AssetStore::with_context(native.asset_context().unwrap());
    let source = AssetRange::new(Arc::new(MemorySource::new(Arc::from(vec![b'x'; length]))), 0, length as u64).unwrap();
    let hash = assets.import_stream(&source, &cancel, &metrics).unwrap();
    let reference = AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: Default::default() };
    let mut project = Project::new(ProjectId::from_bytes([97; 16]), "Public native recovery").unwrap();
    let canvas = CanvasId::from_bytes([1; 16]);
    Change::AddCanvas { canvas: Canvas::new(canvas, "Canvas") }.apply(&mut project).unwrap();
    let mut node = Node::new(NodeId::from_bytes([96; 16]), "unknown.public.kind");
    node.config.insert("content".into(), Value::Media(reference.clone()));
    Change::AddNode { canvas, node }.apply(&mut project).unwrap();
    let snapshot = Snapshot { project: project.clone(), assets, epoch: 0 };
    let archive = ArchivePlan::prepare(&snapshot, native.capability(), &cancel, &metrics).unwrap();
    let checkpoint = CheckpointPlan::new(archive).unwrap();
    native.checkpoint_plan(&checkpoint, &cancel, &metrics).unwrap();
    let change = nodecraft_graph::Changeset::new(vec![Change::SetProjectTitle { title: "Public unsaved native recovery".into() }]);
    let admitted = nodecraft_format::journal::AdmittedReplay::new(change.clone(), &snapshot.assets).unwrap();
    let recorded = nodecraft_format::RecordedAssets::new(checkpoint.asset_lengths()).unwrap();
    let (frame, _) = admitted.into_plan(checkpoint.identity(), 1, &recorded, native.capability(), &cancel, &metrics).unwrap();
    native.append_plan(&frame, &cancel, &metrics).unwrap();
    native.flush().unwrap();
    change.apply(&mut project).unwrap();
    drop((native, snapshot, checkpoint, frame));
    let mut h = launch(&dir, None);
    assert!(asked(&h));
    assert!(h.state().recovery.as_ref().unwrap().found.as_ref().unwrap().snapshot.assets.get(&hash).is_none());
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert_eq!(h.state().session.document(), &project);
    let lease = h.state().session.assets().open_verified(&reference, &cancel, &metrics).unwrap();
    assert_eq!(lease.byte_len(), length as u64);
    let mut first = [0; 16];
    std::io::Read::read_exact(&mut lease.reader(metrics.clone()), &mut first).unwrap();
    assert_eq!(first, [b'x'; 16]);
    drop(lease);
    h.state_mut().session.dispatch("file.save_as", &json!({"location":dir.project().to_str().unwrap()})).unwrap();
    h.run();
    assert_eq!(dir.kept_files(), 0);
    h.state_mut().close_storage();
    drop(h);
    let mut reopened = NativeStorage::new(dir.0.join("separate-recovery")).unwrap();
    let (loaded, _, _) = reopened.prepare_open_snapshot(&StorageLocation::Path(dir.project()), &cancel, &metrics).unwrap().into_parts();
    assert_eq!(loaded.project, project);
    assert!(loaded.assets.get(&hash).is_none());
    let lease = loaded.assets.open_verified(&reference, &cancel, &metrics).unwrap();
    assert_eq!(lease.byte_len(), length as u64);
}

/// Holds each file job until the test releases it, as a slow disk would (#367).
#[derive(Default)]
struct Gate(std::sync::Mutex<Vec<nodecraft_engine::save_runner::SaveJob>>);
impl nodecraft_engine::save_runner::SaveRunner for Gate {
    fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
        self.0.lock().unwrap().push(job);
        Ok(())
    }
}
impl Gate {
    fn held(&self) -> usize {
        self.0.lock().unwrap().len()
    }
    fn release(&self) {
        let jobs = std::mem::take(&mut *self.0.lock().unwrap());
        jobs.into_iter().for_each(nodecraft_engine::save_runner::SaveJob::run);
    }
}

/// A runner without a thread to spare: what it is given runs at once, inside the click's frame.
struct Refuses;
impl nodecraft_engine::save_runner::SaveRunner for Refuses {
    fn spawn(&self, job: nodecraft_engine::save_runner::SaveJob) -> Result<(), nodecraft_engine::save_runner::SaveJob> {
        Err(job)
    }
}

/// A crashed, saved project offered at launch, with "Start from last save" clicked over a held
/// runner: the open is running, nothing has changed yet.
struct Held367 {
    dir: Scratch,
    h: Harness<'static, NodeCraftApp>,
    gate: Arc<Gate>,
    copy: PathBuf,
    bytes: Vec<u8>,
    before: nodecraft_graph::Project,
}
fn start_from_last_save_held(test: &str) -> Held367 {
    let dir = Scratch::new(test);
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let gate = Arc::new(Gate::default());
    h.state_mut().session.set_save_runner(gate.clone());
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&copy).unwrap();
    let before = h.state().session.document().clone();
    h.get_by_label("Start from last save").click();
    h.step();
    assert_eq!(gate.held(), 1, "the open runs on the runner");
    assert!(h.state().session.file_status().operation.is_some());
    assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the copy stays while the open runs");
    assert!(storage::location_file(&copy).exists());
    assert_eq!(h.state().session.document(), &before);
    // The click's frame still drew the question; the next one doesn't.
    h.step();
    assert!(!asked(&h), "the question waits behind the open");
    assert!(h.state().recovery_deciding(), "runs stay paused: a failed open asks the question again");
    Held367 { dir, h, gate, copy, bytes, before }
}
/// Steps until the progress window has appeared (it waits a moment, so quick opens don't flash).
fn until_progress(h: &mut Harness<'static, NodeCraftApp>) {
    for _ in 0..200 {
        if h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Opening project…").is_some() {
            // A new window is sized on its first frame; let it settle where clicks land.
            for _ in 0..4 {
                h.step();
            }
            return;
        }
        h.step();
    }
    panic!("the progress window never appeared");
}

#[test]
fn start_from_last_save_removes_the_copy_only_after_the_background_open_succeeds() {
    let Held367 { dir, mut h, gate, copy, .. } = start_from_last_save_held("last-save-ok367");
    until_progress(&mut h);
    let first = h.ctx.cumulative_frame_nr();
    for _ in 0..10 {
        h.step();
    }
    assert_eq!(h.ctx.cumulative_frame_nr(), first + 10, "frames go on while the open is held");
    assert!(copy.exists());
    gate.release();
    settle(&mut h);
    assert!(!has_added(&h), "the last save is open");
    assert_eq!(h.state().session.file_status().location, Some(StorageLocation::Path(dir.project())));
    assert!(!h.state().session.file_status().dirty);
    assert!(!copy.exists() && !storage::location_file(&copy).exists(), "discarded once the open succeeded");
    assert_eq!(h.state().notice.as_deref(), Some("Started from the last save; the selected unsaved recovery copy was discarded."));
    assert!(!asked(&h));
    assert!(!h.state().recovery_deciding(), "decided: runs may go on");
    assert_eq!(h.state().files.projects.recent(), vec![dir.project().to_str().unwrap()], "listed once");
}

#[test]
fn a_failed_background_last_save_open_keeps_the_copy_and_the_project_and_asks_again() {
    let Held367 { dir, mut h, gate, copy, bytes, before } = start_from_last_save_held("last-save-fail367");
    // The file goes bad between the click and the read, as a disk error would.
    std::fs::write(dir.project(), b"not a NodeCraft project").unwrap();
    gate.release();
    settle(&mut h);
    assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the copy is untouched");
    assert!(storage::location_file(&copy).exists());
    assert_eq!(h.state().session.document(), &before, "the project is as it was");
    let notice = h.state().notice.clone().unwrap();
    assert!(
        notice.starts_with("The last save couldn't be opened: ")
            && notice.ends_with("Unsaved work was kept as session.journal.unrecovered-1 in the recovery folder."),
        "{notice}"
    );
    assert!(asked(&h), "the person can still recover the work");
    h.get_by_label("Recover").click();
    h.step();
    // Recover restores on the same runner (#367).
    gate.release();
    settle(&mut h);
    assert!(has_added(&h), "and the kept work comes back");
}

#[test]
fn cancelling_a_background_last_save_open_keeps_the_copy_and_the_project_and_asks_again() {
    let Held367 { dir: _dir, mut h, gate, copy, bytes, before } = start_from_last_save_held("last-save-cancel367");
    until_progress(&mut h);
    h.get_by_label("Cancel").click();
    // The modal button sees the press in one frame and the release in the next.
    h.step();
    h.step();
    assert!(h.state().session.file_status().operation.is_some_and(|operation| operation.cancel_requested));
    gate.release();
    settle(&mut h);
    assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the copy is untouched");
    assert_eq!(h.state().session.document(), &before);
    assert_eq!(
        h.state().notice.as_deref(),
        Some("Opening the last save was cancelled. Unsaved work was kept as session.journal.unrecovered-1 in the recovery folder.")
    );
    assert!(asked(&h));
    // The question works as before: start from the last save again, this time letting it finish.
    read(&mut h);
    h.get_by_label("Start from last save").click();
    h.step();
    gate.release();
    settle(&mut h);
    assert!(!copy.exists());
    assert!(!has_added(&h));
}

#[test]
fn a_late_cancel_reports_the_open_that_finished_and_only_then_drops_the_copy() {
    let Held367 { dir, mut h, gate, copy, .. } = start_from_last_save_held("last-save-late367");
    // The open publishes its checkpoint before the cancel arrives: it really happened.
    gate.release();
    h.state_mut().session.dispatch("file.cancel", &json!({})).unwrap();
    settle(&mut h);
    assert_eq!(h.state().session.file_status().location, Some(StorageLocation::Path(dir.project())));
    assert!(!has_added(&h));
    assert!(!copy.exists(), "the project now is the last save, so the copy is resolved");
    assert!(h.state().notice.as_deref().unwrap().starts_with("Started from the last save"));
}

#[test]
fn a_last_save_result_for_a_replaced_session_touches_neither_the_copy_nor_the_new_session() {
    let Held367 { dir, mut h, gate, copy, bytes, .. } = start_from_last_save_held("last-save-replaced367");
    // The host swaps the session between frames; the old one's open is still held.
    let (session, _, _, _) = NodeCraftApp::storage_session(StorageSetup { recovery: dir.0.join("other.journal"), locks: None, open: None }).unwrap();
    h.state_mut().session = session;
    let replaced = h.state().session.document().clone();
    h.step();
    gate.release();
    settle(&mut h);
    assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the copy is untouched");
    assert_eq!(h.state().session.document(), &replaced);
    assert!(h.state().notice.as_deref().unwrap().contains("kept as"), "{:?}", h.state().notice);
    assert!(!asked(&h), "the question belonged to the replaced session");
}

#[test]
fn a_last_save_open_the_runner_refuses_runs_inline_and_drops_the_copy_after_it() {
    let dir = Scratch::new("last-save-inline367");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    h.state_mut().session.set_save_runner(Arc::new(Refuses));
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    h.get_by_label("Start from last save").click();
    h.step();
    assert!(!copy.exists());
    assert_eq!(h.state().session.file_status().location, Some(StorageLocation::Path(dir.project())));
    // And a failing inline open keeps it.
    let dir = Scratch::new("last-save-inline-fail367");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    h.state_mut().session.set_save_runner(Arc::new(Refuses));
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    std::fs::write(dir.project(), b"broken").unwrap();
    h.get_by_label("Start from last save").click();
    h.step();
    assert!(copy.exists());
    assert!(h.state().recovery.is_some(), "asked again");
    assert!(h.state().notice.as_deref().unwrap().starts_with("The last save couldn't be opened: "));
}

#[test]
fn startup_open_and_a_recovery_offer_ask_only_once_the_open_has_settled() {
    let dir = Scratch::new("startup-and-offer367");
    crash(&dir, true);
    // Relaunch naming the project on the command line, with the open held.
    let (session, canvas, kept, open) =
        NodeCraftApp::storage_session(StorageSetup { recovery: dir.journal(), locks: None, open: Some(dir.project()) }).unwrap();
    let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
    app.files.startup = open;
    app.attach_recovery(dir.journal(), kept);
    let gate = Arc::new(Gate::default());
    app.session.set_save_runner(gate.clone());
    let mut h = Harness::builder().with_size(egui::Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.step();
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Opening project…").is_some());
    assert!(!asked(&h), "one modal at a time");
    gate.release();
    settle(&mut h);
    assert!(asked(&h), "the offer follows the open");
    assert_eq!(h.state().session.file_status().location, Some(StorageLocation::Path(dir.project())));
    h.get_by_label("Recover").click();
    h.step();
    gate.release();
    settle(&mut h);
    assert!(has_added(&h));
}

#[test]
#[ignore = "writes review screenshots to NODECRAFT_REVIEW_EVIDENCE"]
fn render_last_save367_evidence() {
    let output = PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let Held367 { dir: _dir, mut h, gate, .. } = start_from_last_save_held("last-save-evidence367");
    until_progress(&mut h);
    h.render().unwrap().save(output.join("last-save-opening.png")).unwrap();
    h.get_by_label("Cancel").click();
    h.step();
    h.step();
    gate.release();
    settle(&mut h);
    h.render().unwrap().save(output.join("last-save-cancelled-asks-again.png")).unwrap();
}

#[test]
fn a_newer_format_last_save_keeps_the_advice_to_update_and_the_copy() {
    let Held367 { dir, mut h, gate, copy, bytes, .. } = start_from_last_save_held("last-save-future367");
    // A newer NodeCraft saved over the file since the crash.
    {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(dir.project()).unwrap());
        zip.start_file("project.json", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
        zip.write_all(br#"{"version":99,"epoch":1,"project":{}}"#).unwrap();
        zip.finish().unwrap();
    }
    gate.release();
    settle(&mut h);
    assert_eq!(std::fs::read(&copy).unwrap(), bytes);
    assert_eq!(
        h.state().notice.as_deref(),
        Some(
            "The last save couldn't be opened: unsupported project format version; update NodeCraft or use a compatible exporter. Unsaved work was kept as session.journal.unrecovered-1 in the recovery folder."
        )
    );
    assert!(asked(&h));
}

/// Frame time past the progress window's delay, the job still held.
fn past_progress_delay(h: &mut Harness<'static, NodeCraftApp>) {
    for _ in 0..((crate::app::file_dialogs::progress::SHOW_AFTER * 60.0) as usize + 4) {
        h.step();
    }
}

#[test]
fn recover_restores_in_the_background_behind_its_progress_window() {
    let dir = Scratch::new("recover-background-367");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let held = Arc::new(Gate::default());
    h.state_mut().session.set_save_runner(held.clone());
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&copy).unwrap();
    h.get_by_label("Recover").click();
    h.step();
    h.step();
    assert!(held.held() == 1, "the media copies and the checkpoint run on the save runner, not in the frame");
    assert!(!has_added(&h), "nothing is replaced before the checkpoint publishes");
    assert!(!asked(&h), "the question is answered; the progress window owns the window");
    assert!(h.state().recovery_deciding(), "queued runs stay paused while it restores");
    assert!(h.state().window_title().contains("(recovering…)"), "{}", h.state().window_title());
    past_progress_delay(&mut h);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Recovering unsaved work…").is_some());
    h.get_by_label("Copying the recovered work's media…");
    // Keys and pointer meanwhile reach nothing behind it.
    let revision = h.state().session.revision();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    h.step();
    assert_eq!(h.state().session.revision(), revision);
    held.release();
    settle(&mut h);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Recovering unsaved work…").is_none());
    assert!(has_added(&h), "the edit is back");
    let status = h.state().session.file_status();
    assert!(status.dirty && status.operation.is_none());
    assert_eq!(status.location, Some(StorageLocation::Path(dir.project())));
    assert!(h.state().notice.as_deref().is_some_and(|n| n.starts_with("Recovered a.ncraft")), "{:?}", h.state().notice);
    assert_eq!(std::fs::read(&copy).unwrap(), bytes, "kept until the recovered work is saved");
    assert!(!h.state().recovery_deciding());
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    h.run();
    assert_eq!(dir.kept_files(), 0, "saving the recovered work resolves its copy");
}

#[test]
fn cancelling_a_background_recovery_keeps_the_copy_and_asks_again() {
    let dir = Scratch::new("recover-cancel-367");
    crash(&dir, false);
    let mut h = launch(&dir, None);
    let held = Arc::new(Gate::default());
    h.state_mut().session.set_save_runner(held.clone());
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&copy).unwrap();
    let current = h.state().session.document().clone();
    h.get_by_label("Recover").click();
    past_progress_delay(&mut h);
    h.get_by_label("Cancel").click();
    h.step();
    h.step();
    assert!(h.state().session.file_status().operation.is_some_and(|operation| operation.cancel_requested));
    h.get_by_label("Cancelling… the current step finishes first.");
    held.release();
    settle(&mut h);
    assert_eq!(h.state().session.document(), &current, "the current project is unchanged");
    assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the copy is byte for byte");
    let notice = h.state().notice.clone().unwrap_or_default();
    assert!(notice.starts_with("Recovering was cancelled.") && notice.contains("kept as"), "{notice}");
    assert!(asked(&h), "Recover is still one click away");
    // Asked again, it recovers on the app's own save thread.
    h.state_mut().session.set_save_runner(Arc::new(crate::app::storage::ThreadSaves));
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h));
    assert!(h.state().notice.as_deref().is_some_and(|n| n.starts_with("Recovered")));
}

#[test]
fn a_session_replaced_while_recovering_keeps_the_copy_and_drops_the_question() {
    let dir = Scratch::new("recover-replaced-367");
    crash(&dir, false);
    let mut h = launch(&dir, None);
    let held = Arc::new(Gate::default());
    h.state_mut().session.set_save_runner(held.clone());
    let copy = h.state().recovery.as_ref().unwrap().kept.clone();
    let bytes = std::fs::read(&copy).unwrap();
    h.get_by_label("Recover").click();
    h.step();
    assert!(held.held() == 1);
    // The host replaces the session (a joined share, say) while the job is still held.
    let replacement = nodecraft_engine::Session::new(h.state().session.document().clone()).unwrap();
    let canvas = h.state().canvas;
    h.state_mut().replace_session(replacement, canvas).unwrap();
    settle(&mut h);
    assert!(!asked(&h), "the question went with the session it was asked over");
    assert!(!has_added(&h));
    assert_eq!(std::fs::read(&copy).unwrap(), bytes, "the copy stays for the next launch");
    assert!(h.state().notice.as_deref().is_some_and(|n| n.contains("kept as")), "{:?}", h.state().notice);
    // The old session's job, run late, changes nothing the window shows.
    held.release();
    h.run();
    assert!(!has_added(&h));
    assert_eq!(std::fs::read(&copy).unwrap(), bytes);
}

#[test]
#[ignore = "writes review screenshots to NODECRAFT_REVIEW_EVIDENCE"]
fn render_recover367_evidence() {
    let output = PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let dir = Scratch::new("recover-evidence-367");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let held = Arc::new(Gate::default());
    h.state_mut().session.set_save_runner(held.clone());
    h.get_by_label("Recover").click();
    past_progress_delay(&mut h);
    h.render().unwrap().save(output.join("recovering-progress.png")).unwrap();
    h.get_by_label("Cancel").click();
    h.step();
    h.step();
    held.release();
    settle(&mut h);
    h.render().unwrap().save(output.join("recovering-cancelled-asks-again.png")).unwrap();
}

/// The dialog's text for a time, as [`super::super::when`] writes it.
fn shown(at: std::time::SystemTime) -> String {
    crate::app::when::date(at).unwrap()
}
fn set_modified(path: &Path, at: std::time::SystemTime) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(at).unwrap();
}
/// Another version of the project, as another machine or program would leave it at the same path.
fn someone_elses_version() -> Vec<u8> {
    use nodecraft_graph::{Canvas, Change, Project};
    use nodecraft_types::{CanvasId, ProjectId};
    let mut project = Project::new(ProjectId::from_bytes([42; 16]), "Newer").unwrap();
    Change::AddCanvas { canvas: Canvas::new(CanvasId::from_bytes([1; 16]), "Canvas") }.apply(&mut project).unwrap();
    nodecraft_format::encode(&Snapshot { project, assets: Default::default(), epoch: 0 }).unwrap()
}
fn status(h: &Harness<'static, NodeCraftApp>) -> nodecraft_engine::file_cmds::FileStatus {
    h.state().session.file_status()
}

/// documents-2: recovering, crashing again and saving resolves every copy the saved work came
/// from, so none of them is offered back over it later.
#[test]
fn saving_work_recovered_twice_leaves_no_older_copy_to_offer() {
    let dir = Scratch::new("ancestors");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    h.get_by_label("Recover").click();
    settle(&mut h);
    let canvas = h.state().canvas;
    let more = nodecraft_types::NodeId::from_bytes([81; 16]);
    h.state_mut().session.dispatch("node.create", &json!({"canvas": canvas, "id": more, "kind": "source.text", "pos": {"x": 0.0, "y": 400.0}})).unwrap();
    h.run();
    drop(h); // The second crash.
    let mut h = launch(&dir, None);
    assert_eq!(dir.kept_files(), 2);
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert_eq!(status(&h).location, Some(StorageLocation::Path(dir.project())), "the file is still what the work was made from");
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
    h.run();
    assert_eq!(dir.kept_files(), 0, "the saved work holds both");
    let saved = std::fs::read(dir.project()).unwrap();
    h.state_mut().close_storage();
    drop(h);
    let h = launch(&dir, None);
    assert!(!asked(&h), "nothing older is offered back over it");
    assert_eq!(std::fs::read(dir.project()).unwrap(), saved);
    let left: Vec<_> = std::fs::read_dir(&dir.0)
        .unwrap()
        .filter_map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.contains("unrecovered") && !n.ends_with(".lock"))
        .collect();
    assert!(left.is_empty(), "no records stay behind: {left:?}");
}

/// documents-2: when the project's file moved on, the question says so with both dates, and
/// recovering can't put the older work over the newer file.
/// Recover, open another project and answer `answer`. With `changed`, the save finds that something
/// else wrote the file, and is cancelled. With `inline`, the open runs at once and not in the background.
fn recover_then_open_another(name: &str, answer: &str, changed: bool, inline: bool) -> (Scratch, Harness<'static, NodeCraftApp>) {
    let dir = Scratch::new(name);
    crash(&dir, true);
    let other = dir.0.join("other.ncraft");
    std::fs::copy(dir.project(), &other).unwrap();
    let mut h = launch(&dir, None);
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h) && dir.kept_files() == 1);
    if inline {
        h.state_mut().session.set_save_runner(Arc::new(Refuses));
    }
    if changed {
        std::fs::write(dir.project(), b"another program's").unwrap();
    }
    let ctx = h.ctx.clone();
    h.state_mut().open_another(other.clone(), &ctx);
    h.run();
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Save changes before opening?");
    h.get_by_role_and_label(egui::accesskit::Role::Button, answer).click();
    if changed {
        until_said(&mut h, "Another program, a synced folder or another computer changed this file");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
    }
    settle(&mut h);
    let opened = h.state().session.file_status().location == Some(StorageLocation::Path(other));
    assert_eq!(opened, !changed, "{:?}", h.state().notice);
    (dir, h)
}

/// Saved is saved, whatever opens next: the work isn't offered again.
#[test]
fn recovered_work_saved_on_the_way_to_another_project_leaves_no_copy() {
    for inline in [false, true] {
        let (dir, mut h) = recover_then_open_another(if inline { "save-then-open-inline" } else { "save-then-open" }, "Save", false, inline);
        assert_eq!(dir.kept_files(), 0, "inline: {inline}, {:?}", h.state().notice);
        assert!(!has_added(&h));
        h.state_mut().close_storage();
        drop(h);
        let h = launch(&dir, None);
        assert!(!asked(&h));
        let saved = nodecraft_format::decode(&std::fs::read(dir.project()).unwrap()).unwrap().project;
        assert!(saved.canvases().values().any(|canvas| canvas.nodes().contains_key(&ADDED)));
    }
}

#[test]
fn recovered_work_not_saved_on_the_way_to_another_project_keeps_its_copy() {
    for (name, answer, changed) in [("discard-then-open", "Discard", false), ("cancelled-save-then-open", "Save", true)] {
        let (dir, mut h) = recover_then_open_another(name, answer, changed, false);
        assert_eq!(dir.kept_files(), 1, "{name}: {:?}", h.state().notice);
        assert_eq!(has_added(&h), changed, "{name}");
        // Discarded or not, what was recovered is offered once more.
        h.state_mut().close_storage();
        drop(h);
        assert!(asked(&launch(&dir, None)), "{name}");
    }
}

/// Saved on the way to opening the older of its two copies: only that one is still wanted, and once
/// it doesn't open after all, nothing is.
#[test]
fn saving_recovered_work_keeps_only_the_copy_that_opens_next() {
    for opens in [true, false] {
        let dir = Scratch::new(&format!("open-ancestor-{opens}"));
        crash(&dir, true);
        let mut h = launch(&dir, None);
        let older = h.state().recovery.as_ref().unwrap().kept.clone();
        h.get_by_label("Recover").click();
        settle(&mut h);
        let more = nodecraft_types::NodeId::from_bytes([81; 16]);
        let canvas = h.state().canvas;
        let at = json!({"canvas": canvas, "id": more, "kind": "source.text", "pos": {"x": 0.0, "y": 400.0}});
        h.state_mut().session.dispatch("node.create", &at).unwrap();
        h.run();
        drop(h);
        let mut h = launch(&dir, None);
        let newer = h.state().recovery.as_ref().unwrap().kept.clone();
        assert!(newer != older && dir.kept_files() == 2);
        h.get_by_label("Recover").click();
        settle(&mut h);
        let id = nodecraft_format::kept_copies::describe(&older).unwrap().id;
        let kept = crate::app::versions::Kept { command: "recovery.open_copy", params: json!({"id": id}), name: "The older copy".into() };
        let ctx = h.ctx.clone();
        h.state_mut().open_kept(kept, &ctx);
        h.run();
        if opens {
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Save").click();
        } else {
            h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
            h.run();
            assert_eq!(storage::kept_journals(&dir.journal()), std::slice::from_ref(&older), "the question may still open it");
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
        }
        settle(&mut h);
        let kept = storage::kept_journals(&dir.journal());
        assert_eq!(kept, if opens { vec![older] } else { vec![] }, "{:?}", h.state().notice);
        assert!(has_added(&h));
        assert_eq!(h.state().session.document().canvases()[&h.state().canvas].nodes().contains_key(&more), !opens);
    }
}

#[test]
fn work_made_from_an_older_version_of_its_file_is_recovered_untitled() {
    let dir = Scratch::new("newer-file");
    crash(&dir, true);
    let newer = someone_elses_version();
    std::fs::write(dir.project(), &newer).unwrap();
    let (worked, written) =
        (std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_790_000_000), std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_790_100_000));
    set_modified(&dir.journal(), worked);
    set_modified(&dir.project(), written);
    let mut h = launch(&dir, None);
    assert!(h.query_by_label(&format!("Unsaved work: last changed {}", shown(worked))).is_some(), "the copy keeps the time of the last edit");
    assert!(h.query_by_label(&format!("a.ncraft: last saved {}, and it isn't the version this work was made from", shown(written))).is_some());
    assert!(h.query_by_label_contains("can't replace a.ncraft").is_some());
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h), "the work is back");
    assert_eq!(status(&h).location, None, "untitled, so Save asks where");
    assert!(h.state().notice.as_deref().unwrap().contains("a.ncraft has changed since, and saving this work can't replace it"), "{:?}", h.state().notice);
    h.state_mut().session.dispatch("file.save_as", &json!({"location": dir.0.join("mine.ncraft").to_str().unwrap()})).unwrap();
    h.run();
    assert_eq!(std::fs::read(dir.project()).unwrap(), newer);
    assert_eq!(dir.kept_files(), 0);
}

/// The same when the file changes while the question is open.
#[test]
fn a_file_replaced_while_the_question_is_open_is_not_recovered_over() {
    let dir = Scratch::new("changed-behind");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    assert!(h.query_by_label_contains("as a.ncraft, unsaved").is_some());
    let newer = someone_elses_version();
    std::fs::write(dir.project(), &newer).unwrap();
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert!(has_added(&h));
    assert_eq!(status(&h).location, None);
    assert_eq!(std::fs::read(dir.project()).unwrap(), newer);
}

/// A restored or foreign file can have no usable time: its content is what counts.
#[test]
fn work_goes_back_to_an_unchanged_file_from_before_1970() {
    let dir = Scratch::new("before-1970");
    crash(&dir, true);
    set_modified(&dir.project(), std::time::UNIX_EPOCH - std::time::Duration::from_secs(86_400));
    let mut h = launch(&dir, None);
    assert!(h.query_by_label("a.ncraft: last saved at an unknown time").is_some());
    h.get_by_label("Recover").click();
    settle(&mut h);
    assert_eq!(status(&h).location, Some(StorageLocation::Path(dir.project())));
    h.state_mut().session.dispatch("file.save", &json!({})).unwrap();
}

/// A folder from before baselines were recorded has only dates to go by.
#[test]
fn copies_without_a_record_of_their_file_go_by_the_dates() {
    for (test, newer, last_session) in [("dates-newer", true, true), ("dates-older", false, true), ("dates-earlier", false, false)] {
        let dir = Scratch::new(test);
        crash(&dir, true);
        for record in origin::records(&dir.journal()).iter().filter(|record| record.extension().is_some_and(|e| e == "origin")) {
            std::fs::remove_file(record).unwrap();
        }
        let worked = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_790_000_000);
        set_modified(&dir.journal(), worked);
        let offset = std::time::Duration::from_secs(3600);
        set_modified(&dir.project(), if newer { worked + offset } else { worked - offset });
        if !last_session {
            // Left unanswered once, so it is no longer the last session's.
            let mut h = launch(&dir, None);
            h.state_mut().close_storage();
        }
        let mut h = launch(&dir, None);
        h.get_by_label("Recover").click();
        settle(&mut h);
        let expected = (!newer && last_session).then(|| StorageLocation::Path(dir.project()));
        assert_eq!(status(&h).location, expected, "{test}");
    }
}

#[test]
fn an_older_copy_is_not_called_last_times_work() {
    let dir = Scratch::new("older-copy");
    crash(&dir, false);
    let mut h = launch(&dir, None);
    assert!(h.query_by_label_contains("last time").is_some());
    h.state_mut().close_storage();
    drop(h);
    let h = launch(&dir, None);
    assert!(h.query_by_label_contains("An older recovery copy is still here.").is_some());
    assert!(h.query_by_label_contains("last time").is_none());
}

#[test]
fn work_never_saved_says_so_and_its_second_answer_says_what_it_does() {
    let dir = Scratch::new("never-saved");
    crash(&dir, false);
    let h = launch(&dir, None);
    assert!(h.query_by_label("Saved version: none, this project was never saved to a file").is_some());
    assert!(h.query_by_label_contains("Unsaved work: last changed ").is_some());
    assert!(h.query_by_label("Discard these changes").is_some());
    assert!(h.query_by_label("Start from last save").is_none());
}

/// The control channel, MCP and the canvas agent all dispatch on this session.
#[test]
fn commands_from_other_surfaces_are_refused_while_the_question_is_open() {
    let dir = Scratch::new("held");
    crash(&dir, true);
    let mut h = launch(&dir, None);
    let canvas = h.state().canvas;
    let node = json!({"canvas": canvas, "id": nodecraft_types::NodeId::from_bytes([81; 16]), "kind": "source.text", "pos": {"x": 0.0, "y": 400.0}});
    let before = h.state().session.document().clone();
    for (id, params) in [("node.create", node.clone()), ("file.open", json!({"location": dir.project().to_str().unwrap(), "discard_dirty": true}))] {
        let error = h.state_mut().session.dispatch_without_waiting(id, &params).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Busy, "{id}");
        assert!(error.message.contains("asking whether to recover unsaved work"), "{}", error.message);
        h.run();
    }
    assert_eq!(h.state().session.document(), &before);
    h.state_mut().session.dispatch("file.status", &json!({})).unwrap();
    h.get_by_label("Recover").click();
    settle(&mut h);
    h.state_mut().session.dispatch_without_waiting("node.create", &node).unwrap();
    assert!(has_added(&h));
}

#[test]
fn enter_recovers_and_escape_answers_nothing() {
    let dir = Scratch::new("answer-keys");
    crash(&dir, false);
    let mut h = launch(&dir, None);
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(asked(&h), "there is nothing to cancel");
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert!(has_added(&h));
}

/// Asked in the first frame, before the bar and the map are drawn for the first time, the question
/// still lies over both.
#[test]
fn the_question_lies_over_everything_from_the_start() {
    for size in [egui::Vec2::new(1000.0, 700.0), egui::Vec2::new(640.0, 400.0)] {
        let dir = Scratch::new("on-top");
        crash(&dir, true);
        let (session, canvas, kept, _) = NodeCraftApp::storage_session(StorageSetup { recovery: dir.journal(), locks: None, open: None }).unwrap();
        let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
        app.attach_recovery(dir.journal(), kept);
        let mut h = Harness::builder().with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        h.run_steps(2);
        let id = egui::Id::new("nodecraft.recovery");
        let question = egui::LayerId::new(egui::Order::Foreground, id);
        let top = h.ctx.memory(|m| m.layer_ids().filter(|layer| layer.order == egui::Order::Foreground).last());
        assert_eq!(top, Some(question), "{size:?}");
        let rect = egui::AreaState::load(&h.ctx, id).unwrap().rect().shrink(2.0);
        for x in 0..=20 {
            for y in 0..=20 {
                let pos = rect.lerp_inside(egui::vec2(x as f32 / 20.0, y as f32 / 20.0));
                assert_eq!(h.ctx.layer_id_at(pos), Some(question), "{size:?} at {pos:?}");
            }
        }
    }
}

#[test]
fn an_unreadable_copy_can_be_shown_and_deleted() {
    let dir = Scratch::new("delete-unreadable");
    std::fs::write(dir.journal(), b"not a journal at all").unwrap();
    let mut h = launch(&dir, None);
    h.get_by_label("Show in folder").click();
    h.run();
    assert!(h.query_by_label_contains("can't be replayed").is_some(), "the question waits meanwhile");
    assert_eq!(dir.kept_files(), 1);
    h.get_by_label("Delete").click();
    h.run();
    assert_eq!(dir.kept_files(), 0);
    assert!(h.state().recovery.is_none());
    assert!(h.state().notice.as_deref().unwrap().starts_with("Deleted session.journal.unrecovered-1"));
}

#[test]
#[ignore = "writes review screenshots to NODECRAFT_REVIEW_EVIDENCE"]
fn render_recovery_question_evidence() {
    let output = PathBuf::from(std::env::var_os("NODECRAFT_REVIEW_EVIDENCE").unwrap());
    std::fs::create_dir_all(&output).unwrap();
    let render = |dir: &Scratch, name: &str, theme| {
        let (session, canvas, kept, _) = NodeCraftApp::storage_session(StorageSetup { recovery: dir.journal(), locks: None, open: None }).unwrap();
        let mut app = NodeCraftApp::from_session(session, canvas).unwrap();
        app.attach_recovery(dir.journal(), kept);
        let mut h = Harness::builder().wgpu().with_size(egui::Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        crate::theme::apply(&h.ctx, theme);
        h.run();
        read(&mut h);
        h.render().unwrap().save(output.join(name)).unwrap();
        h
    };
    let dark = crate::theme::ThemeKind::Dark;
    let dir = Scratch::new("question-evidence");
    crash(&dir, true);
    drop(render(&dir, "recovery-file-unchanged.png", dark));
    let dir = Scratch::new("question-evidence-newer");
    crash(&dir, true);
    std::fs::write(dir.project(), someone_elses_version()).unwrap();
    let mut h = render(&dir, "recovery-file-newer.png", dark);
    h.get_by_label("Recover").click();
    settle(&mut h);
    h.render().unwrap().save(output.join("recovered-untitled.png")).unwrap();
    let dir = Scratch::new("question-evidence-untitled");
    crash(&dir, false);
    drop(render(&dir, "recovery-never-saved.png", dark));
    let dir = Scratch::new("question-evidence-gone");
    crash(&dir, true);
    std::fs::remove_file(dir.project()).unwrap();
    drop(render(&dir, "recovery-file-gone.png", dark));
    let dir = Scratch::new("question-evidence-broken");
    crash(&dir, true);
    std::fs::write(dir.project(), b"not a NodeCraft project").unwrap();
    let mut h = render(&dir, "recovery-file-broken.png", dark);
    h.get_by_label("Start from last save").click();
    settle(&mut h);
    h.render().unwrap().save(output.join("recovery-last-save-failed.png")).unwrap();
    let dir = Scratch::new("question-evidence-unreadable");
    std::fs::write(dir.journal(), b"not a journal at all").unwrap();
    drop(render(&dir, "recovery-unreadable.png", dark));
}

/// The narrow question right after the first click of a double-click on Start from last save, whose file
/// is damaged, and once it has been read.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_recovery_question_asked_again() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS").map(PathBuf::from) else { return };
    let dir = Scratch::new("picture-again");
    crash(&dir, true);
    std::fs::write(dir.project(), b"not a NodeCraft project").unwrap();
    let builder = Harness::builder().with_size((320.0, 700.0)).with_pixels_per_point(2.0).with_step_dt(1.0 / 60.0).wgpu();
    let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), launching(&dir, None));
    h.run_steps(90);
    h.state_mut().session.set_save_runner(Arc::new(Refuses));
    let at = h.get_by_label("Start from last save").rect().center();
    h.render().unwrap().save(folder.join("double-click-1-before.png")).unwrap();
    press_at(&mut h, at);
    h.run_steps(6);
    press_at(&mut h, at);
    h.run_steps(34);
    h.render().unwrap().save(folder.join("double-click-2-after-both.png")).unwrap();
    h.run_steps(60);
    h.render().unwrap().save(folder.join("double-click-3-once-read.png")).unwrap();
}

/// The question with each set of answers, in a common and in a small window.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_the_recovery_question() {
    let Some(folder) = std::env::var_os("NODECRAFT_SHOTS") else { return };
    for (size, at) in [((1000.0, 700.0), ""), ((640.0, 400.0), "small-"), ((320.0, 600.0), "narrow-")] {
        for (state, name) in [("saved", "recovery"), ("broken", "recovery-broken"), ("missing", "recovery-missing"), ("never", "recovery-unsaved")] {
            let dir = Scratch::new(&format!("picture-{at}{state}"));
            crash(&dir, state != "never");
            match state {
                "broken" => std::fs::write(dir.project(), b"not a NodeCraft project").unwrap(),
                "missing" => std::fs::remove_file(dir.project()).unwrap(),
                _ => {}
            }
            let mut h = launch(&dir, None);
            if state == "broken" {
                h.get_by_label("Start from last save").click();
                settle(&mut h);
            }
            let builder = Harness::builder().with_size(size).with_pixels_per_point(2.0).wgpu();
            let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), h.into_state());
            crate::app::appearance::look_tests::save_both(&mut h, std::path::Path::new(&folder), &format!("{at}{name}"));
        }
    }
}
