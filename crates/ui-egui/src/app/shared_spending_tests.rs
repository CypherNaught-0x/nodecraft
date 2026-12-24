//! What other NodeCraft programs spend, in the Budgets panel and the caps (#1239).
use super::runs::Runs;
use super::*;
use egui_kittest::{Harness, kittest::Queryable};
use nodecraft_engine::commands::Services;
use nodecraft_engine::provider_setup::Readiness;
use nodecraft_engine::spending::record::{SpendingRecord, app_journal};
use nodecraft_engine::spending::{SharedSpending, Wait};
use nodecraft_exec::cost::{Charge, UsageEntry, UsageLog};
use nodecraft_types::{Currency, Money, ProjectId};

const C: CanvasId = CanvasId::from_bytes([61; 16]);

/// What a run of `nodecraft-cli` spent.
fn spends(program: &SpendingRecord, micros: u64) {
    let mut log = UsageLog::default();
    log.record(UsageEntry {
        at_ms: 1,
        session: "cli".into(),
        node: NodeId::from_bytes([1; 16]),
        provider: "mock".into(),
        instance: None,
        project: None,
        model: "m".into(),
        cost: Money::new(Currency::USD, micros),
        idempotency_key: "k".into(),
        status: Charge::Estimate,
        basis: None,
        quoted: None,
    })
    .unwrap();
    program.hold(Wait::Long).unwrap().publish(&program.told(&log)).unwrap();
}

fn scene(settings: &std::path::Path) -> Harness<'static, NodeCraftApp> {
    let mut project = Project::new(ProjectId::from_bytes([62; 16]), "Shared").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut services = Services::default();
    let mut runs = Runs::with_maker(&mut services, Box::new(|_, _| Err(Readiness::NotSetUp("not in this test".into())))).unwrap();
    let journal = app_journal(settings);
    runs.open_journal(journal.clone());
    runs.share_spending(settings, Some(&journal));
    let mut session = Session::new(project).unwrap().with_services(services);
    runs.install(&mut session);
    let mut app = NodeCraftApp::from_session(session, C).unwrap();
    app.runs = Some(runs);
    app.budgets.open = true;
    let mut h = Harness::builder().with_size(Vec2::new(1200.0, 850.0)).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h
}

/// Steps until `label` is on screen, or gone.
fn until(h: &mut Harness<'static, NodeCraftApp>, label: &str, shown: bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while h.query_by_label(label).is_some() != shown {
        assert!(std::time::Instant::now() < end, "{label:?} never {}", if shown { "came" } else { "went" });
        // As every frame of the real window does.
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn the_budgets_panel_says_what_other_programs_spent_and_keeps_it_once_they_end() {
    let settings = tempfile::tempdir().unwrap();
    let cli = SpendingRecord::guest(settings.path(), true).unwrap();
    spends(&cli, 1_250_000);
    let mut h = scene(settings.path());
    let elsewhere = "Of the total, 1.25 USD was spent by other NodeCraft programs that are still running.";
    let total = "Spent this session: nothing. In this project: nothing. In total: 1.25 USD.";
    until(&mut h, elsewhere, true);
    h.get_by_label(total);
    crate::app::panel_check::check_open_panels(&h, "Budgets with another program's spending");
    if let Ok(dir) = std::env::var("NODECRAFT_RUNS_TEST_SHOTS") {
        h.render().unwrap().save(std::path::Path::new(&dir).join("budgets-other-programs.png")).unwrap();
    }
    // Once it ends, the app has its charges in its own log, and the total stays.
    drop(cli);
    until(&mut h, elsewhere, false);
    h.get_by_label(total);
    assert_eq!(std::fs::read_dir(settings.path().join("spending")).unwrap().count(), 3, "the lock and the app's own two files");
    drop(h);
    let again = scene(settings.path());
    again.get_by_label(total);
}
