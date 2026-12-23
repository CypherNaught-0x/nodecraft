//! The Spending view in the app: opened from the project menu and the palette, driven by pointer and
//! keys, and saved as a file.
use super::super::appearance::look_tests::{Shell, at_every_size};
use super::super::topbar_tests::open_entry;
use super::super::ui_scale::tests as ui_scale_tests;
use super::*;
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use nodecraft_engine::run_cmds::UsageSnapshot;
use nodecraft_exec::cost::{Basis, Charge, UnpricedOutcome, UsageEntry, UsageLog, UsageMetadata};
use nodecraft_types::{Currency, Money, NodeId, ProjectId, ProviderTarget};

const DAY: u64 = 86_400_000;
const OTHER: ProjectId = ProjectId::from_bytes([9; 16]);

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

fn usd(micros: u64) -> Money {
    Money::new(Currency::USD, micros)
}

enum End {
    Reported(u64),
    Finished,
    Running,
    Lost,
}

/// A job of `model` (its id starts with its provider's) quoted at `quote`, `days` ago.
fn job(log: &mut UsageLog, days: u64, project: ProjectId, model: &str, quote: Money, end: End) {
    let (provider, key) = (model.split('.').next().unwrap(), format!("k{}", log.listed()));
    let entry = UsageEntry {
        at_ms: now() - days * DAY,
        session: "now".into(),
        node: NodeId::from_bytes([1; 16]),
        provider: provider.into(),
        instance: None,
        project: Some(project),
        model: model.into(),
        cost: quote,
        idempotency_key: key.clone(),
        status: Charge::Estimate,
        basis: None,
        quoted: None,
    };
    assert!(log.record(entry).unwrap());
    let target = ProviderTarget::default_instance(provider).unwrap();
    match end {
        End::Reported(micros) => log.settle_target_as(&target, &key, Money::new(quote.currency, micros), Some(Basis::Reported)).map(|_| ()).unwrap(),
        End::Finished => log.settle_target(&target, &key, quote, Charge::Actual).map(|_| ()).unwrap(),
        End::Lost => log.settle_target(&target, &key, quote, Charge::Unresolved).map(|_| ()).unwrap(),
        End::Running => {}
    }
}

fn unpriced(log: &mut UsageLog, key: &str, outcome: UnpricedOutcome) {
    let about = UsageMetadata {
        at_ms: now(),
        session: "now",
        project: Some(OTHER),
        node: NodeId::from_bytes([1; 16]),
        provider: "fal",
        instance: None,
        model: "fal.some-sound",
        idempotency_key: key,
    };
    let permit = log.reserve_metadata(about).unwrap();
    assert!(log.note_unpriced(&permit, outcome));
}

/// A month of work on two projects.
fn month(open: ProjectId) -> UsageLog {
    let mut log = UsageLog::default();
    for days in (0..30).rev() {
        for n in 0..(days * 7 + 3) % 5 {
            let project = if days > 12 { OTHER } else { open };
            job(&mut log, days, project, "bfl.flux-2-pro", usd(40_000), End::Reported(45_000));
            if n % 2 == 0 {
                job(&mut log, days, project, "elevenlabs.sound-effects", usd(110_000), End::Finished);
            }
        }
    }
    job(&mut log, 6, open, "runway.gen4-5", usd(1_250_000), End::Lost);
    job(&mut log, 1, open, "runway.gen4-5", usd(600_000), End::Reported(600_000));
    job(&mut log, 0, open, "runway.gen4-5", usd(250_000), End::Running);
    unpriced(&mut log, "u1", UnpricedOutcome::Finished);
    unpriced(&mut log, "u2", UnpricedOutcome::Unknown);
    log.name_project(OTHER, "Harbour film");
    log
}

fn with(log: impl FnOnce(ProjectId) -> UsageLog) -> NodeCraftApp {
    let mut app = ui_scale_tests::app();
    let log = log(app.session.document().id());
    app.session.swap_resource(Some(UsageSnapshot(Arc::new(log))));
    app
}

fn open(h: &mut Shell) {
    open_entry(h, "Spending");
    h.run_steps(12);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_spending() {
    let shows = (Role::Window, "Spending");
    at_every_size("spending", || with(month), shows, open);
    at_every_size("spending-two", || with(mixed), shows, open);
    at_every_size("spending-none", ui_scale_tests::app, shows, open);
    at_every_size(
        "spending-200",
        || with(month),
        shows,
        |h| {
            h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": 200})).unwrap();
            h.run_steps(8);
            open(h);
        },
    );
    at_every_size(
        "spending-week",
        || with(month),
        shows,
        |h| {
            open(h);
            h.get_by_role_and_label(Role::Button, "7 days").click();
            h.run_steps(8);
        },
    );
}

fn frames(h: &mut Shell, done: impl Fn(&NodeCraftApp) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !done(h.state()) {
        assert!(std::time::Instant::now() < deadline, "it never came");
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.step();
    }
    h.run_steps(4);
}

fn choose(h: &mut Shell, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click();
    h.run_steps(8);
}

fn harness(log: impl FnOnce(ProjectId) -> UsageLog, size: Vec2) -> Shell {
    // Without a renderer: only the pictures are drawn.
    let mut h = Shell::builder().with_size(size).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), with(log));
    h.run_steps(8);
    h
}

/// Two currencies, one job still running and one that may have been billed.
fn mixed(open: ProjectId) -> UsageLog {
    let mut log = UsageLog::default();
    job(&mut log, 20, OTHER, "bfl.flux-2-pro", usd(5_000_000), End::Reported(5_000_000));
    job(&mut log, 2, open, "bfl.flux-2-pro", usd(300_000), End::Reported(350_000));
    job(&mut log, 1, open, "runway.gen4-5", usd(600_000), End::Lost);
    job(&mut log, 0, open, "runway.gen4-5", usd(250_000), End::Running);
    job(&mut log, 0, open, "elevenlabs.sound-effects", Money::new(Currency::EUR, 70_000), End::Finished);
    unpriced(&mut log, "u1", UnpricedOutcome::Finished);
    log.name_project(OTHER, "Harbour film");
    log
}

#[test]
fn spending_is_told_apart_by_how_sure_it_is_and_never_adds_currencies() {
    let mut h = harness(mixed, Vec2::new(1000.0, 1200.0));
    open(&mut h);
    h.get_by_label("6.20 USD");
    h.get_by_label("in the last 30 days, 4 of 6 jobs");
    h.get_by_label("Charged, 5.35 USD, 2 jobs, What the provider says, or you confirmed");
    h.get_by_label("Running, 0.25 USD, 1 job, Held at the estimate until they finish");
    h.get_by_label("May have been billed, 0.60 USD, 1 job, Counted at the estimate until you decide");
    h.get_by_label("No known price, 1 job, Finished; not in the amounts here");
    assert!(h.query_by_label_contains("Estimated, ").is_none(), "the only estimate that finished is in euros");

    choose(&mut h, "EUR");
    h.get_by_label("0.07 EUR");
    h.get_by_label("in the last 30 days, 1 of 6 jobs");
    h.get_by_label_contains("Estimated, 0.07 EUR, 1 job");
    assert!(h.query_by_label_contains("USD, ").is_none(), "no amount in dollars is left");
    choose(&mut h, "USD");

    // A shorter time, by keyboard.
    h.get_by_role_and_label(Role::Button, "7 days").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(8);
    h.get_by_label("1.20 USD");
    h.get_by_label("in the last 7 days, 3 of 5 jobs");
}

#[test]
fn the_tables_list_models_providers_projects_and_days() {
    let mut h = harness(mixed, Vec2::new(1000.0, 1200.0));
    open(&mut h);
    let model = h.state().session.generation_catalog().unwrap().run_catalog().catalog().get("bfl.flux-2-pro").unwrap().label.clone();
    h.get_by_label(&format!("{model}, 5.35 USD, 2 jobs, Black Forest Labs · charged"));
    h.get_by_label("Runway Gen-4.5, 0.85 USD, 2 jobs, Runway · 0.25 USD running, 0.60 USD may have been billed");
    h.get_by_label("fal.some-sound, No price, 1 job, fal · 1 job without a known price");
    choose(&mut h, "Provider");
    h.get_by_label("Black Forest Labs, 5.35 USD, 2 jobs, charged");
    choose(&mut h, "Project");
    h.get_by_label("Harbour film, 5.00 USD, 1 job, charged · 1 job without a known price");
    h.get_by_label_contains("This project, 1.20 USD, 3 jobs, open now · ");
    choose(&mut h, "Day");
    h.get_by_label("Today, 0.25 USD, 1 job, running · 1 job without a known price · also 0.07 EUR");
    // The chart says the same of each day it has a bar for.
    let bars = h.query_all_by_label_contains(" job (").count();
    let whole = h.get_by_label_contains("Spending per day. The highest is ").accesskit_node().label().unwrap();
    assert!(whole.contains(": 5.00 USD, 1 job (charged)"), "{whole}");
    assert_eq!(bars, 4 + 1, "one for each day something was spent, and the whole");
}

#[test]
fn an_open_charge_leads_to_its_review() {
    let mut h = harness(mixed, Vec2::new(1000.0, 1200.0));
    open(&mut h);
    choose(&mut h, "Review…");
    assert!(h.state().ownership.is_some());
}

#[test]
fn the_palettes_command_opens_the_view_and_its_entry_closes_it() {
    let mut h = harness(mixed, Vec2::new(1000.0, 1200.0));
    h.state_mut().session.dispatch("view.spending", &json!({})).unwrap();
    h.run_steps(8);
    h.get_by_label("6.20 USD");
    open_entry(&mut h, "Spending");
    h.run_steps(8);
    assert!(h.query_by_label("6.20 USD").is_none() && !h.state().spending.open());
}

#[test]
fn a_log_without_jobs_says_what_will_be_here() {
    for log in [
        |_| UsageLog::default(),
        |open| {
            let mut log = UsageLog::default();
            job(&mut log, 200, open, "bfl.flux-2-pro", usd(300_000), End::Reported(300_000));
            log
        },
    ] {
        let mut h = harness(log, Vec2::new(1000.0, 1200.0));
        open(&mut h);
        if h.query_by_label("Nothing spent yet").is_some() {
            assert!(h.query_by_label("Save CSV…").is_none());
            continue;
        }
        h.get_by_label("Nothing spent in these days");
        assert!(h.get_by_label("Save CSV…").accesskit_node().is_disabled());
        choose(&mut h, "All");
        h.get_by_label("0.30 USD");
        h.get_by_label("Each bar is 7 days");
    }
}

#[test]
fn the_days_shown_are_saved_as_a_file_and_a_failure_leaves_the_old_one() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("spending.csv");
    std::fs::write(&file, "before").unwrap();
    let mut h = harness(mixed, Vec2::new(1000.0, 1200.0));
    open(&mut h);
    choose(&mut h, "7 days");
    // The dialog was cancelled.
    choose(&mut h, "Save CSV…");
    frames(&mut h, |app| app.spending.saving.is_none());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");

    h.state_mut().spending.answer = Some(file.clone());
    choose(&mut h, "Save CSV…");
    frames(&mut h, |app| app.spending.saving.is_none());
    h.get_by_label("Saved spending.csv.");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(saved.starts_with("time_ms,session,"));
    assert_eq!(saved.lines().count(), 6, "the header and five jobs, in both currencies:\n{saved}");
    assert!(!saved.contains(",5,USD,") && saved.contains(",0.07,EUR,") && saved.contains(",unpriced,"));

    // A folder is in the way.
    let taken = folder.path().join("taken.csv");
    std::fs::create_dir_all(taken.join("inside")).unwrap();
    h.state_mut().spending.answer = Some(taken.clone());
    choose(&mut h, "Save CSV…");
    frames(&mut h, |app| app.spending.saving.is_none());
    assert!(h.query_by_label_contains("Couldn't save taken.csv: ").is_some());
    assert!(taken.join("inside").is_dir());
    let left: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(left.len(), 2, "nothing half-written stays: {left:?}");
}

#[test]
fn a_failed_save_says_what_to_do_about_it() {
    use std::io::{Error, ErrorKind};
    let said = |error: Error| not_saved("spending.csv", &error);
    for kind in [ErrorKind::StorageFull, ErrorKind::QuotaExceeded] {
        assert!(said(kind.into()).ends_with("Free some space or choose another folder."), "{kind}");
    }
    for kind in [ErrorKind::PermissionDenied, ErrorKind::ResourceBusy] {
        let said = said(kind.into());
        assert!(said.starts_with(&format!("Couldn't save spending.csv: {kind}. ")) && said.contains("open in another program"), "{said}");
        assert!(!said.contains("space"), "{said}");
    }
    assert!(said(ErrorKind::ReadOnlyFilesystem.into()).ends_with("Choose another name or folder."));
    // Another program has the file open or locked.
    #[cfg(windows)]
    for code in [32, 33] {
        assert!(said(Error::from_raw_os_error(code)).starts_with("Couldn't save spending.csv: it may be open in another program."));
    }
}

#[test]
fn it_stays_usable_in_the_smallest_window_and_at_twice_the_size() {
    for (size, percent) in [(Vec2::new(640.0, 400.0), 100), (Vec2::new(1280.0, 800.0), 200)] {
        let mut h = harness(month, size);
        h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
        h.run_steps(8);
        open(&mut h);
        super::super::panel_check::check_open_panels(&h, "Spending");
        let window = h.ctx.content_rect();
        for name in ["7 days", "All", "Close window"] {
            let rect = h.get_by_role_and_label(Role::Button, name).rect();
            assert!(window.contains_rect(rect), "{name} leaves the window at {size:?}: {rect:?}");
        }
    }
}
