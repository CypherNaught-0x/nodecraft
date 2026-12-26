//! What a card's last run cost, on the card once its jobs have said so (#1284).
use super::going_on::{METERED, consent, go, results};
use super::stop_at::ask;
use super::*;
use nodecraft_providers::{BoxFuture, JobHandle, JobProgress, Provider, ProviderError, ProviderJob, Submission};
use std::sync::atomic::AtomicBool;

/// Its first job costs 0.01 USD, its second 0.02 USD and so on. From the third on they wait for `free`.
#[derive(Clone, Default)]
struct Meter {
    asked: Arc<AtomicUsize>,
    free: Arc<AtomicBool>,
}

impl Provider for Meter {
    fn id(&self) -> &str {
        "mock"
    }
    fn submit<'a>(&'a self, _: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let nth = self.asked.fetch_add(1, Ordering::SeqCst) + 1;
        let mut made = batch_back::picture([u8::try_from(nth).unwrap() * 20, 110, 50]);
        made.usage.cost = Some(nodecraft_types::Money::new(nodecraft_types::Currency::USD, u64::try_from(nth).unwrap() * 10_000));
        Box::pin(async move {
            std::future::poll_fn(|cx| {
                if nth < 3 || self.free.load(Ordering::SeqCst) {
                    return std::task::Poll::Ready(());
                }
                cx.waker().wake_by_ref();
                std::task::Poll::Pending
            })
            .await;
            Ok(Submission::Finished(made))
        })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(async { Err(ProviderError::new(nodecraft_providers::ErrorKind::NotFound, "it answers at once")) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Ok(()) })
    }
}

/// What the card says its last run cost.
fn last(h: &Harness<'static, NodeCraftApp>) -> Option<String> {
    h.query_by_label_contains("Last run cost").and_then(|said| said.accesskit_node().label().or(said.accesskit_node().value()))
}

#[test]
fn a_card_says_what_its_last_run_cost_once_all_of_it_is_done() {
    let catalog = MOCK_IMAGE.replace(r#"type = "per_call", price = "0.04 USD""#, METERED);
    let meter = Meter::default();
    let made = meter.clone();
    let mut h = scene_in(&catalog, "mock-square", Box::new(move |_, _| Ok(Arc::new(made.clone()))), |_, _| {});
    assert_eq!(last(&h), None);
    ask(&mut h, &[N]);
    consent(&mut h, "1");
    go(&mut h);
    frames_until(&mut h, |app| idle(app) && results(app, N) == 1);
    h.run_steps(40);
    assert_eq!(last(&h).as_deref(), Some("Last run cost 0.01 USD"));

    // The first of two is done and has said its cost: that run isn't the last one yet.
    h.state_mut().session.dispatch("node.variations_set", &json!({"canvas": C, "id": N, "count": 2})).unwrap();
    ask(&mut h, &[N]);
    consent(&mut h, "1");
    go(&mut h);
    frames_until(&mut h, |app| app.session.usage_log().is_some_and(|log| log.entries().count() >= 2) && !idle(app));
    h.run_steps(3);
    assert!(last(&h).is_none_or(|said| said == "Last run cost 0.01 USD"), "{:?}", last(&h));
    meter.free.store(true, Ordering::SeqCst);
    frames_until(&mut h, idle);
    h.run_steps(40);
    assert_eq!(last(&h).as_deref(), Some("Last run cost 0.05 USD"));
}
