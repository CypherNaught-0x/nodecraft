//! What the host tells a window that isn't in front about its runs (#1233): one end for each run,
//! however many jobs it had, nothing to call about when it was asked to stop, and a decision as soon
//! as it is needed.
use super::*;
use nodecraft_engine::run_host::{NewsKind, RunNews};

/// The news of every pump until `done` holds, which it is asked right after each.
fn news_until(f: &mut Fixture, what: &str, done: impl Fn(&Fixture, &[RunNews]) -> bool) -> Vec<RunNews> {
    let mut news = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        f.host.pump(&mut f.session);
        news.extend_from_slice(f.host.news());
        if done(f, &news) {
            return news;
        }
        assert!(Instant::now() < deadline, "{what}: {news:?} {:?}", f.host.jobs());
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn to_the_end(f: &mut Fixture) -> Vec<RunNews> {
    news_until(f, "the runs never ended", |f, _| !f.host.is_busy())
}

fn kinds(news: &[RunNews]) -> Vec<(Option<u64>, NewsKind)> {
    news.iter().map(|news| (news.run, news.kind)).collect()
}

fn slow() -> Fixture {
    let mut slow = MockModel::new(MockOutput::Text);
    slow.polls = u32::MAX;
    fixture(MockProvider::new("mock", [("mock-text".to_owned(), slow)]))
}

fn all(cards: &[NodeId]) -> serde_json::Value {
    let nodes = [&[SOURCE, WRITER], cards].concat();
    json!({"canvas": C, "mode": "selected", "nodes": nodes})
}

fn sent(f: &Fixture, count: usize) -> bool {
    f.mock.requests().len() == count && f.host.jobs().iter().filter(|job| job.sent).count() == count
}

#[test]
fn a_run_of_many_jobs_ends_once_and_says_how_long_it_took() {
    let mut f = fixture(MockProvider::standard());
    let cards = more_writers(&mut f, 6);
    start_request(&mut f, all(&cards));
    let news = to_the_end(&mut f);
    assert_eq!(kinds(&news), [(Some(1), NewsKind::Ended)]);
    assert!(news[0].is_over() && news[0].took_ms.is_some());
    f.host.pump(&mut f.session);
    assert!(f.host.news().is_empty(), "told by one pump only");

    // Several at once each have their own.
    start(&mut f);
    start(&mut f);
    let mut news = kinds(&to_the_end(&mut f));
    news.sort_by_key(|(run, _)| *run);
    assert_eq!(news, [(Some(2), NewsKind::Ended), (Some(3), NewsKind::Ended)]);
}

#[test]
fn a_run_that_failed_or_could_not_start_says_so() {
    let mut failing = MockModel::new(MockOutput::Text);
    failing.fail = Some(MockFailure::Submit(ErrorKind::UnsupportedInput));
    let mut f = fixture(MockProvider::new("mock", [("mock-text".to_owned(), failing)]));
    start(&mut f);
    assert_eq!(kinds(&to_the_end(&mut f)), [(Some(1), NewsKind::Failed)]);

    start(&mut f);
    f.session.dispatch("node.param_set", &json!({"canvas":C,"id":SOURCE,"name":"text","value":{"type":"text","value":"Describe a hill"}})).unwrap();
    assert_eq!(kinds(&to_the_end(&mut f)), [(None, NewsKind::Failed)], "it went stale and never began");
}

/// However it is asked to stop, all of it or its one card, by the queue panel or by a command.
#[test]
fn a_run_that_was_asked_to_stop_is_no_news() {
    type Stop = fn(&mut Fixture);
    let stops: [Stop; 5] = [
        |f| f.host.cancel_all(),
        |f| assert!(f.host.stop_card(C, WRITER)),
        |f| f.host.cancel(job(&f.host, WRITER).key).unwrap(),
        |f| drop(f.session.dispatch("run.cancel_all", &json!({"accept_loss": true})).unwrap()),
        |f| drop(f.session.dispatch("run.cancel_all", &json!({"accept_loss": true, "canvas": C, "node": WRITER})).unwrap()),
    ];
    for (which, stop) in stops.into_iter().enumerate() {
        let mut f = slow();
        start(&mut f);
        news_until(&mut f, "the job is at the provider", |f, _| sent(f, 1) && f.host.running().len() == 1);
        stop(&mut f);
        assert_eq!(kinds(&to_the_end(&mut f)), [(Some(1), NewsKind::Stopped)], "stop {which}");
    }
    // Before it began.
    let mut f = slow();
    start(&mut f);
    f.host.cancel_all();
    assert!(to_the_end(&mut f).is_empty());
    start(&mut f);
    f.host.stop_card(C, WRITER);
    let news = to_the_end(&mut f);
    assert!(matches!(kinds(&news).as_slice(), [(Some(1), NewsKind::Stopped | NewsKind::Ended)]), "{news:?}");
}

/// A provider that finishes a stopped job all the same doesn't make it news.
#[test]
fn a_result_that_comes_after_its_run_was_stopped_is_no_news() {
    let mut stubborn = MockModel::new(MockOutput::Text);
    stubborn.polls = 300;
    stubborn.fail = Some(MockFailure::Cancel(ErrorKind::Network));
    let mut f = fixture(MockProvider::new("mock", [("mock-text".to_owned(), stubborn)]));
    start(&mut f);
    news_until(&mut f, "the job is at the provider", |f, _| sent(f, 1) && f.host.running().len() == 1);
    f.host.stop_card(C, WRITER);
    assert_eq!(kinds(&to_the_end(&mut f)), [(Some(1), NewsKind::Stopped)]);
    assert_eq!(history(&f.session).len(), 1, "it is recorded all the same");
}

#[test]
fn a_run_goes_on_after_one_of_its_cards_was_stopped_and_its_end_is_news() {
    let mut brief = MockModel::new(MockOutput::Text);
    brief.polls = 300;
    let mut f = fixture(MockProvider::new("mock", [("mock-text".to_owned(), brief)]));
    let cards = more_writers(&mut f, 1);
    start_request(&mut f, all(&cards));
    news_until(&mut f, "both jobs are at the provider", |f, _| sent(f, 2));
    f.host.stop_card(C, WRITER);
    assert_eq!(kinds(&to_the_end(&mut f)), [(Some(1), NewsKind::Ended)]);
}

/// A budget that stops one card of a run needs a person now, not when the others are done.
#[test]
fn a_budget_that_stops_a_card_is_a_decision_while_the_others_go_on() {
    let mut f = slow();
    let cards = more_writers(&mut f, 4);
    start_request(&mut f, all(&cards));
    news_until(&mut f, "four jobs are at the provider", |f, _| f.mock.requests().len() == 4);
    let spent = Money::new(Currency::USD, 10_000);
    f.host.set_budgets(&mut f.session, Budgets { session: Some(spent), ..Default::default() });
    let running = f.host.jobs().into_iter().find(|job| job.sent && !job.state.is_final()).unwrap();
    f.host.cancel(running.key).unwrap();
    let news = news_until(&mut f, "the budget never stopped the fifth", |_, news| !news.is_empty());
    assert_eq!(kinds(&news), [(Some(1), NewsKind::Decision)]);
    assert!(!news[0].is_over());
    assert!(f.host.is_busy(), "the others go on");
    assert_eq!(f.mock.requests().len(), 4);
    f.host.cancel_all();
    assert_eq!(kinds(&to_the_end(&mut f)), [(Some(1), NewsKind::Stopped)]);
}
