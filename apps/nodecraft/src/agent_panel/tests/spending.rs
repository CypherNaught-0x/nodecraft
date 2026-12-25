//! What the agent's own chat model costs is in Spending (#1264).
use super::*;
use egui_kittest::{Harness, kittest::Queryable};

/// An app that keeps books, with settings of its own in a folder that goes away with it.
fn app() -> (NodeCraftApp, tempfile::TempDir) {
    app_with(None, AgentSettings::default())
}

/// An [`app`] that may spend `cents` a session, with the agent's settings.
fn app_with(cents: Option<u64>, agent: AgentSettings) -> (NodeCraftApp, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (mut store, _) = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(dir.path().to_path_buf()));
    store.update(|settings| (settings.budgets.session_usd_cents, settings.agent) = (cents, agent));
    (NodeCraftApp::with_settings(&egui::Context::default(), store).unwrap(), dir)
}

/// `text`, for 2,000 tokens asked and 500 answered: 0.018 USD at the default model's rates.
fn counted(text: &str) -> Reply {
    let mut reply = say(text)?;
    (reply.usage.input_tokens, reply.usage.output_tokens) = (Some(2_000), Some(500));
    Ok(reply)
}

/// The micros, the requests without a price and those that may still be charged.
fn spent(app: &mut NodeCraftApp) -> (u64, u64, u64) {
    let chat = app.session.dispatch("usage.summary", &json!({})).unwrap()["agent_chat"].clone();
    let count = |value: &Value| value.as_u64().unwrap_or(0);
    (count(&chat["amounts"][0]["total"]["micros"]), count(&chat["unpriced_jobs"]), count(&chat["unpriced_unresolved_jobs"]))
}

fn ask(panel: &mut AgentPanel, app: &mut NodeCraftApp, text: &str) {
    panel.input = text.into();
    panel.apply(vec![Intent::Ask], app, &egui::Context::default());
}

fn on(endpoint: AgentEndpoint, model: &str) -> AgentSettings {
    AgentSettings { endpoint, model: model.into(), ..AgentSettings::default() }
}

#[test]
fn each_answer_is_paid_once_also_one_that_nobody_waits_for_any_more() {
    let (mut app, _dir) = app();
    let ctx = egui::Context::default();
    let (mut panel, script) = panel(AgentSettings::default());
    ask(&mut panel, &mut app, "What is on my canvas?");
    assert_eq!((spent(&mut app), panel.out.len()), ((0, 0, 0), 1), "nothing is known yet");
    script.release.send(counted("One card.")).unwrap();
    pump_until(&mut panel, &mut app, &ctx, |p| said(p, "One card."));
    assert_eq!((spent(&mut app), panel.out.len()), ((18_000, 0, 0), 0));
    ask(&mut panel, &mut app, "And below it?");
    while script.sent.lock().unwrap().len() < 2 {
        std::thread::sleep(Duration::from_millis(2));
    }
    panel.apply(vec![Intent::Cancel], &mut app, &ctx);
    script.release.send(counted("Nothing.")).unwrap();
    pump_until(&mut panel, &mut app, &ctx, |p| p.out.is_empty());
    assert!(!said(&panel, "Nothing."), "it was cancelled");
    assert_eq!(spent(&mut app), (36_000, 0, 0), "but made, and paid for");
}

#[test]
fn a_request_without_an_answer_may_have_been_charged_and_a_refused_one_was_not() {
    let (mut app, _dir) = app();
    let ctx = egui::Context::default();
    use nodecraft_providers::ErrorKind as E;
    for (kind, noted) in [(E::Auth, 0), (E::Network, 1), (E::RateLimited, 1), (E::Cancelled, 2)] {
        let (mut panel, script) = panel(AgentSettings::default());
        ask(&mut panel, &mut app, "Hello");
        script.release.send(Err(ProviderError::new(kind, "no answer"))).unwrap();
        pump_until(&mut panel, &mut app, &ctx, |p| p.out.is_empty());
        assert_eq!(spent(&mut app), (0, 0, noted), "{kind:?}");
    }
    // Quitting while it is out: nobody will hear what came of it.
    let (mut panel, _script) = panel(AgentSettings::default());
    ask(&mut panel, &mut app, "Hello");
    panel.leave(&mut app);
    assert_eq!((spent(&mut app), panel.out.len()), ((0, 0, 3), 0));
}

/// Dropped in the queue: it never left, so nothing is written down.
#[test]
fn a_request_that_was_cancelled_before_it_was_sent_costs_nothing() {
    let (mut app, _dir) = app();
    let ctx = egui::Context::default();
    let (mut panel, script) = panel(AgentSettings::default());
    ask(&mut panel, &mut app, "First");
    while script.sent.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(2));
    }
    panel.apply(vec![Intent::Cancel], &mut app, &ctx);
    ask(&mut panel, &mut app, "Second");
    panel.apply(vec![Intent::Cancel], &mut app, &ctx);
    panel.logic(&mut app, &ctx);
    script.release.send(counted("Too late.")).unwrap();
    pump_until(&mut panel, &mut app, &ctx, |p| p.out.is_empty());
    assert_eq!((script.sent.lock().unwrap().len(), spent(&mut app)), (1, (18_000, 0, 0)));
}

#[test]
fn a_model_on_this_computer_costs_nothing() {
    let ctx = egui::Context::default();
    for endpoint in [AgentEndpoint::Ollama, AgentEndpoint::LmStudio] {
        // Not even a budget with nothing left stops it.
        let (mut app, _dir) = app_with(Some(0), on(endpoint, "llama"));
        let (mut panel, script) = panel(on(endpoint, "llama"));
        ask(&mut panel, &mut app, "Hello");
        script.release.send(counted("Hi.")).unwrap();
        pump_until(&mut panel, &mut app, &ctx, |p| said(p, "Hi."));
        assert_eq!(spent(&mut app), (0, 0, 0), "{endpoint:?}");
    }
}

/// Nothing more is asked once a budget is used up, and the person hears why.
#[test]
fn a_used_up_budget_holds_for_the_agents_model_too() {
    let (mut app, _dir) = app_with(Some(1), AgentSettings::default());
    let ctx = egui::Context::default();
    let (mut panel, script) = panel(AgentSettings::default());
    ask(&mut panel, &mut app, "What is on my canvas?");
    script.release.send(counted("One card.")).unwrap();
    pump_until(&mut panel, &mut app, &ctx, |p| said(p, "One card."));
    ask(&mut panel, &mut app, "And below it?");
    assert_eq!((script.sent.lock().unwrap().len(), panel.out.len()), (1, 0), "nothing was sent");
    assert_ne!(panel.agent().status(), Status::Thinking);
    let notice = panel.notice.clone().unwrap();
    assert!(notice.starts_with("The session budget of 0.01 USD is used up"), "{notice}");
}

#[test]
fn the_sidebar_says_when_spending_cannot_count_the_chat() {
    const NOTE: &str = "This model's price isn't known: what the chat costs isn't in Spending";
    for (settings, noted) in
        [(AgentSettings::default(), false), (on(AgentEndpoint::Openrouter, "someone/new-model"), true), (on(AgentEndpoint::Ollama, "llama"), false)]
    {
        let endpoint = settings.endpoint;
        let (panel, _script) = panel(settings);
        let (app, _dir) = app();
        let mut shell = shell(panel);
        shell.app = app;
        let mut h = Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(frame, shell);
        h.run_steps(6);
        assert_eq!(h.query_by_label(NOTE).is_some(), noted, "{endpoint:?}");
    }
}
