//! Held results survive a restart (#614): a result saved beside the run journal is listed in the
//! queue panel on the next launch, and discarding it removes its record. Nothing reads the
//! keychain or calls a provider.
use super::runs::Runs;
use super::*;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_engine::commands::Services;
use nodecraft_engine::held_store::{FileHeld, HeldRecord, HeldStore};
use nodecraft_engine::provider_setup::Readiness;
use nodecraft_providers::{Completed, Output};

const C: CanvasId = CanvasId::from_bytes([63; 16]);
const P: ProjectId = ProjectId::from_bytes([64; 16]);

/// A fresh folder holding a held result saved by the last session, where `runs.json` would be.
fn last_session() -> std::path::PathBuf {
    saved(&[HeldRecord {
        project: P,
        canvas: C,
        node: NodeId::from_bytes([65; 16]),
        provider: "mock".into(),
        model: "mock-text".into(),
        reason: "its card was deleted".into(),
        completed: Completed::new(vec![Output::Text("a saved caption".into())]),
        routes: Vec::new(),
        recipe: None,
        items: Vec::new(),
        part: None,
        sent: Vec::new(),
        free: false,
        jobs: Vec::new(),
    }])
}

/// A fresh folder holding `records`.
fn saved(records: &[HeldRecord]) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("nodecraft-held-{}-{nanos}-{n}", std::process::id()));
    for (n, record) in (1u64..).zip(records) {
        FileHeld::at(dir.join("held")).write(n, &record.to_bytes().unwrap()).unwrap();
    }
    dir.join("runs.json")
}

fn scene(path: &std::path::Path) -> Harness<'static, NodeCraftApp> {
    let mut project = Project::new(P, "Held").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut services = Services::default();
    let mut runs = Runs::with_maker(&mut services, Box::new(|_, _| Err(Readiness::NotSetUp("not in this test".into())))).unwrap();
    runs.open_journal(path.to_owned());
    let mut session = Session::new(project).unwrap().with_services(services);
    runs.install(&mut session);
    let mut app = NodeCraftApp::from_session(session, C).unwrap();
    app.runs = Some(runs);
    app.queue_open = true;
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h
}

#[test]
fn a_held_result_from_the_last_session_is_listed_and_can_be_discarded() {
    let path = last_session();
    let dir = path.parent().unwrap().to_owned();
    let mut h = scene(&path);
    h.get_by_label("1 result isn't on its card");
    h.get_by_label("It is kept across restarts until you decide. Nothing here is sent or charged again.");
    h.get_by_label("Its card was deleted");
    crate::app::panel_check::check_open_panels(&h, "Queue with a held result");
    assert!(h.query_by_label("until quit").is_none(), "a saved result isn't marked");
    if let Ok(shot) = std::env::var("NODECRAFT_HELD_TEST_SHOT") {
        h.render().unwrap().save(shot).unwrap();
    }

    let pos = h.get_by_role_and_label(Role::Button, "Discard").rect().center();
    h.hover_at(pos);
    h.run();
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.run();
    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run();
    assert!(h.query_by_label("1 result isn't on its card").is_none(), "it is let go");
    assert!(!dir.join("held/1.held").exists(), "and its record removed, so it doesn't come back");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Each held result can go on the canvas at once, none over another.
#[test]
fn place_all_puts_every_held_result_on_the_canvas() {
    let record = |text: &str| HeldRecord {
        project: P,
        canvas: C,
        node: NodeId::from_bytes([65; 16]),
        provider: "mock".into(),
        model: "mock-text".into(),
        reason: "its card was deleted".into(),
        completed: Completed::new(vec![Output::Text(text.into())]),
        routes: Vec::new(),
        recipe: None,
        items: Vec::new(),
        part: None,
        sent: Vec::new(),
        free: false,
        jobs: Vec::new(),
    };
    let path = saved(&[record("a fox"), record("an owl"), record("a hen")]);
    let mut h = scene(&path);
    h.get_by_label("3 results aren't on their cards");
    crate::app::panel_check::check_open_panels(&h, "Queue with several held results");
    let pos = h.get_by_role_and_label(Role::Button, "Place all").rect().center();
    h.hover_at(pos);
    h.run();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.run();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !h.state().runs.as_ref().unwrap().held().is_empty() {
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        h.run();
        assert!(std::time::Instant::now() < deadline, "never placed; notice: {:?}", h.state().notice);
    }
    let nodes = h.state().session.document().canvases()[&C].nodes();
    let mut rows: Vec<i64> = nodes.values().map(|node| node.pos.y as i64).collect();
    rows.sort_unstable();
    rows.dedup();
    assert_eq!((nodes.len(), rows.len()), (3, 3));
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// Two items of a batch had finished when NodeCraft stopped: one entry, to put on the canvas.
#[test]
fn the_finished_items_of_an_interrupted_batch_are_one_held_result() {
    let item = |job: u64, text: &str| HeldRecord {
        project: P,
        canvas: C,
        node: NodeId::from_bytes([65; 16]),
        provider: "mock".into(),
        model: "mock-text".into(),
        reason: "NodeCraft stopped before the rest of its step finished".into(),
        completed: Completed::new(vec![Output::Text(text.into())]),
        routes: Vec::new(),
        recipe: None,
        items: Vec::new(),
        part: Some(nodecraft_engine::held_store::HeldPart { run: "run".into(), step: NodeId::from_bytes([65; 16]), job }),
        sent: vec![format!("nodecraft:run:{job}")],
        free: false,
        jobs: Vec::new(),
    };
    let path = saved(&[item(2, "an owl"), item(1, "a fox")]);
    let mut h = scene(&path);
    h.get_by_label("1 result isn't on its card");
    h.get_by_label("NodeCraft stopped before the rest of its step finished");
    crate::app::panel_check::check_open_panels(&h, "Queue with an interrupted batch");
    if let Ok(shot) = std::env::var("NODECRAFT_HELD_TEST_SHOT") {
        h.render().unwrap().save(shot.replace(".png", "-batch.png")).unwrap();
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// What a technique made for items it didn't finish says which items those are, and how to use it.
#[test]
fn what_a_technique_made_for_unfinished_items_says_how_to_use_it() {
    use nodecraft_engine::held_store::{HeldAsked, HeldJob};
    let job = |item: u32| HeldJob {
        outputs: 1,
        key: format!("nodecraft:run:{item}"),
        item: Some(item),
        billable_units: None,
        execution_ms: None,
        asked: Some(HeldAsked {
            target: nodecraft_types::ProviderTarget::default_instance("mock").unwrap(),
            plugin: None,
            request: nodecraft_exec::run::JobRequest { digest: nodecraft_types::Blake3::from_bytes([item as u8; 32]), drawn: Default::default() },
        }),
    };
    let path = saved(&[HeldRecord {
        project: P,
        canvas: C,
        node: NodeId::from_bytes([65; 16]),
        provider: "mock".into(),
        model: "mock-text".into(),
        reason: "its technique didn't finish the item it was made for".into(),
        completed: Completed::new(vec![Output::Text("an owl".into()), Output::Text("a hen".into())]),
        routes: Vec::new(),
        recipe: None,
        items: Vec::new(),
        part: None,
        sent: vec!["nodecraft:run:1".into(), "nodecraft:run:2".into()],
        free: false,
        jobs: vec![job(1), job(2)],
    }]);
    let mut h = scene(&path);
    h.get_by_label("Paid for, not on its card yet");
    h.get_by_label("for items 2 and 3");
    // Its card is gone, so there is nothing to run again.
    h.get_by_label("Its technique didn't finish the item it was made for");
    let create = json!({"canvas": C, "id": NodeId::from_bytes([65; 16]), "kind": "source.text", "pos": {"x": 0.0, "y": 0.0}});
    h.state_mut().session.dispatch("node.create", &create).unwrap();
    h.run();
    h.get_by_label_contains("Its technique didn't finish the item it was made for. Run its card again to use it.");
    crate::app::panel_check::check_open_panels(&h, "Queue with what a technique made");
    if let Ok(shot) = std::env::var("NODECRAFT_HELD_TEST_SHOT") {
        h.render().unwrap().save(shot.replace(".png", "-technique.png")).unwrap();
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// That a paid result waits is said on the window's frame at every size, never only in a menu.
#[test]
fn a_held_result_shows_on_the_frame_at_every_size() {
    let mut h = scene(&last_session());
    h.state_mut().queue_open = false;
    let ctx = h.ctx.clone();
    h.state_mut().dispatch_tag_filter(&ctx, "canvas.tag_filter_set", &json!({"tags": [], "untagged": true})).unwrap();
    for size in [Vec2::new(1440.0, 900.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0), Vec2::new(320.0, 200.0), Vec2::new(230.0, 200.0)] {
        h.set_size(size);
        h.run_steps(6);
        let bar = h.state().shell_frame().actions;
        let more = h.query_by_role_and_label(Role::Button, "More").filter(|more| more.value().is_some_and(|value| value.contains("1 held")));
        let said = h.query_by_role_and_label(Role::Button, "Queue (1 held)").or(more);
        let said = said.unwrap_or_else(|| panic!("nothing says so at {size:?}")).rect();
        assert!(bar.expand(0.6).contains_rect(said), "{size:?}: {said:?} in {bar:?}");
    }
}
