//! What a card's last run cost, on the card once its jobs have said so (#1284).
use super::going_on::{METERED, PRICED, consent, go, results};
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
    let catalog = MOCK_IMAGE.replace(PRICED, METERED);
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
    assert_eq!(last(&h).as_deref(), Some("Last run cost 0.01 USD"));
    // Another model never ran on this card, whatever runs now.
    for (model, said) in [("mock-round", None), ("mock-square", Some("Last run cost 0.01 USD"))] {
        let mut set = json!({"canvas": C, "nodes": [N], "model": model});
        let session = &mut h.state_mut().session;
        let preview = session.dispatch("node.model_preview", &set).unwrap();
        set["preview_binding"] = preview["binding"].clone();
        set["expected_revision"] = json!(session.revision());
        session.dispatch("node.set_model", &set).unwrap();
        h.run_steps(3);
        assert_eq!(last(&h).as_deref(), said, "{model}");
    }
    meter.free.store(true, Ordering::SeqCst);
    frames_until(&mut h, idle);
    h.run_steps(40);
    assert_eq!(last(&h).as_deref(), Some("Last run cost 0.05 USD"));
}

/// While its price is worked out again, a card whose price is known says nothing of its last run, which
/// would come and go with every edit.
#[test]
fn an_edit_of_a_priced_card_doesnt_make_it_jump() {
    let meter = Meter::default();
    let mut h = scene_in(MOCK_IMAGE, "mock-square", Box::new(move |_, _| Ok(Arc::new(meter.clone()))), |_, _| {});
    ask(&mut h, &[N]);
    go(&mut h);
    let pending = std::cell::Cell::new(0);
    let watch = |h: &mut Harness<'static, NodeCraftApp>, frames: usize| {
        for _ in 0..frames {
            h.step();
            pending.set(pending.get() + usize::from(h.state().prices.shown(N) == crate::controls::Price::Pending));
            assert_eq!(last(h), None);
        }
        h.state().painted[&N].height()
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while !idle(h.state()) || results(h.state(), N) == 0 {
        assert!(Instant::now() < deadline);
        let ctx = h.ctx.clone();
        h.state_mut().tick_runs(&ctx);
        watch(&mut h, 1);
    }
    let height = watch(&mut h, 60);
    pending.set(0);
    assert!(h.state().prices.last(N).is_some(), "the run did say what it cost");
    h.state_mut().session.dispatch("node.param_set", &json!({"canvas": C, "id": N, "name": "prompt", "value": Value::Text("A blue square".into())})).unwrap();
    for _ in 0..60 {
        assert_eq!(watch(&mut h, 1), height);
    }
    assert!(pending.get() > 0, "its price was worked out again");
    // Nor where all prices are let go of at once.
    h.state_mut().prices = Default::default();
    assert_eq!(watch(&mut h, 60), height);
}
