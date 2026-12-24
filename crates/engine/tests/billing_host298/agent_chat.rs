//! What the in-canvas agent's own model costs is in the same books as the runs (#1264).
use super::*;
use nodecraft_engine::run_host::{AgentChat, ChatEnd, agent_chat_has_price};
use nodecraft_exec::cost::{Basis, Budgets, UnpricedOutcome, agent_chat};
use nodecraft_providers::{ErrorKind as Cause, Usage};

fn chat(f: &Fixture, model: &str) -> AgentChat {
    AgentChat { provider: "mock".into(), model: model.into(), project: f.session.document().id(), custom_endpoint: false }
}

/// 2,000 tokens asked and 500 answered are 0.018 USD at the fixture's rates.
fn counted() -> Usage {
    let mut usage = Usage::default();
    (usage.input_tokens, usage.output_tokens) = (Some(2_000), Some(500));
    usage
}

fn said_to_cost(micros: u64) -> Usage {
    let mut usage = counted();
    usage.cost = Some(usd(micros));
    usage
}

fn settled(f: &Fixture) -> Vec<(String, u64, Charge, Option<Basis>)> {
    f.budget.log.lock().unwrap().entries().map(|e| (e.model.clone(), e.cost.micros, e.status, e.basis)).collect()
}

fn unknown(f: &Fixture) -> Vec<UnpricedOutcome> {
    f.budget.log.lock().unwrap().unpriced().map(|job| job.outcome).collect()
}

#[test]
fn an_answer_costs_what_the_provider_says_or_what_its_tokens_cost() {
    let mut f = fixture();
    let asked = chat(&f, "mock-chat");
    assert!(agent_chat_has_price(&f.session, "mock", "mock-chat") && !agent_chat_has_price(&f.session, "mock", "mock-text"));
    f.host.charge_agent_chat(&mut f.session, &asked, ChatEnd::Answered(&counted())).unwrap();
    f.host.charge_agent_chat(&mut f.session, &asked, ChatEnd::Answered(&said_to_cost(7_000))).unwrap();
    let theirs = AgentChat { custom_endpoint: true, ..asked.clone() };
    // What such an address says is no proof, so it is our own figure.
    f.host.charge_agent_chat(&mut f.session, &theirs, ChatEnd::Answered(&said_to_cost(1))).unwrap();
    let model = "agent-chat/mock-chat".to_owned();
    assert_eq!(agent_chat(&model), Some("mock-chat"));
    assert_eq!(
        settled(&f),
        [
            (model.clone(), 18_000, Charge::Actual, Some(Basis::Measured)),
            (model.clone(), 7_000, Charge::Actual, Some(Basis::Reported)),
            (model, 18_000, Charge::Actual, None),
        ]
    );
    let summary = f.session.dispatch("usage.summary", &json!({})).unwrap();
    assert_eq!((&summary["agent_chat"]["jobs"], &summary["agent_chat"]["amounts"][0]["total"]["micros"]), (&json!(3), &json!(43_000)), "{summary}");
    assert_eq!(summary["total"]["amounts"][0]["total"]["micros"], 43_000, "part of the total");
    assert_eq!(f.mock.requests().len(), 0);
}

#[test]
fn an_answer_nobody_can_price_and_one_that_never_came_are_noted_without_an_amount() {
    let mut f = fixture();
    let (priced, unpriced) = (chat(&f, "mock-chat"), chat(&f, "mock-secret"));
    assert_eq!(f.session.dispatch("usage.summary", &json!({})).unwrap()["agent_chat"], json!(null));
    f.host.charge_agent_chat(&mut f.session, &unpriced, ChatEnd::Answered(&counted())).unwrap();
    let mut half = counted();
    half.output_tokens = None;
    f.host.charge_agent_chat(&mut f.session, &priced, ChatEnd::Answered(&half)).unwrap();
    // Nobody heard the end of these; the filter's answer was made before it was withheld.
    for kind in [Cause::Network, Cause::Cancelled, Cause::Server, Cause::BlockedContent] {
        f.host.charge_agent_chat(&mut f.session, &priced, ChatEnd::Failed { kind, unsent: false }).unwrap();
    }
    use UnpricedOutcome::{Finished, Unknown};
    assert_eq!((settled(&f).len(), unknown(&f)), (0, vec![Finished, Finished, Unknown, Unknown, Unknown, Unknown]));
    // Refused, or proven not to have been taken: nothing was charged.
    for (kind, unsent) in [(Cause::Auth, false), (Cause::RateLimited, false), (Cause::NotFound, false), (Cause::Network, true), (Cause::Cancelled, true)] {
        f.host.charge_agent_chat(&mut f.session, &priced, ChatEnd::Failed { kind, unsent }).unwrap();
        assert_eq!((settled(&f).len(), unknown(&f).len()), (0, 6), "{kind:?}");
    }
    let summary = f.session.dispatch("usage.summary", &json!({})).unwrap();
    assert_eq!((&summary["agent_chat"]["unpriced_jobs"], &summary["agent_chat"]["unpriced_unresolved_jobs"]), (&json!(2), &json!(4)), "{summary}");
}

/// The money comes from the same account, so it counts in the same budgets: of the runs, and of the
/// chat itself.
#[test]
fn what_the_chat_cost_uses_the_budgets_up() {
    let mut f = fixture();
    let (asked, project) = (chat(&f, "mock-chat"), f.session.document().id());
    let caps: [fn(&mut Budgets); 4] =
        [|b| b.session = Some(usd(20_000)), |b| b.project = Some(usd(20_000)), |b| b.this_project = Some(usd(20_000)), |b| b.launch = Some(usd(20_000))];
    f.host.charge_agent_chat(&mut f.session, &asked, ChatEnd::Answered(&counted())).unwrap();
    for cap in caps {
        let mut budgets = Budgets::default();
        cap(&mut budgets);
        f.host.set_budgets(&mut f.session, budgets.clone());
        assert_eq!(f.host.agent_chat_refusal(project), None, "some of it is left");
        // The card's job costs 0.01 USD, and 0.018 of the 0.02 are gone.
        let quote = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [SOURCE, WRITER]})).unwrap();
        assert_eq!(quote["allowed"], false, "{budgets:?}: {quote}");
    }
    f.host.charge_agent_chat(&mut f.session, &asked, ChatEnd::Answered(&counted())).unwrap();
    for (cap, name) in caps.into_iter().zip(["session", "total", "project", "`--max-total`"]) {
        let mut budgets = Budgets::default();
        cap(&mut budgets);
        f.host.set_budgets(&mut f.session, budgets);
        let said = f.host.agent_chat_refusal(project).unwrap();
        assert!(said.starts_with(&format!("The {name} budget of 0.02 USD is used up")), "{said}");
    }
    // The most one job may cost says nothing about a conversation.
    f.host.set_budgets(&mut f.session, Budgets { per_call: Some(usd(1)), ..Budgets::default() });
    assert_eq!(f.host.agent_chat_refusal(project), None);
    assert_eq!(f.mock.requests().len(), 0);
}

#[test]
fn what_the_chat_cost_is_still_there_after_a_restart() {
    let store = Flaky::default();
    let (mut session, mut host, _) = launch(store.clone());
    let asked = AgentChat { provider: "mock".into(), model: "mock-chat".into(), project: session.document().id(), custom_endpoint: false };
    host.charge_agent_chat(&mut session, &asked, ChatEnd::Answered(&said_to_cost(7_000))).unwrap();
    host.charge_agent_chat(&mut session, &asked, ChatEnd::Failed { kind: Cause::Cancelled, unsent: false }).unwrap();
    host.pump(&mut session);
    drop((session, host));
    let (mut session, _host, _) = launch(store);
    let chat = &session.dispatch("usage.summary", &json!({})).unwrap()["agent_chat"];
    assert_eq!((&chat["amounts"][0]["total"]["micros"], &chat["unpriced_unresolved_jobs"]), (&json!(7_000), &json!(1)), "{chat}");
}
