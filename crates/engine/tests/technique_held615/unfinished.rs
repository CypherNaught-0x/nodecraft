//! What the cards inside a technique made for batch items that it didn't finish: paid for, so it is
//! held, bound to its items, and the card's next run takes it up instead of buying it again. Never
//! lost, whatever kept the item from finishing, and never used twice.
use super::*;
use nodecraft_engine::held_store::{HeldStore, MemoryHeld};
use nodecraft_engine::run_host::HeldView;
use nodecraft_engine::run_journal::{Journal, JournalStore, MemoryJournal};

const OUTER_VERSION: CanvasId = CanvasId::from_bytes([31; 16]);
const OUTER: NodeId = NodeId::from_bytes([32; 16]);
const BY_USAGE: &str = r#"type = "by_usage", currency = "USD""#;

/// The technique (a writer, then an editor) on a batch of `items`.
fn on_a_batch(items: &str) -> Fixture {
    batch_into(fixture(), PLACED, items)
}

fn batch_into(mut f: Fixture, node: NodeId, items: &str) -> Fixture {
    let mut batch = f.session.kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(BATCH, Default::default(), &Default::default()).unwrap();
    batch.params.insert("text".into(), Value::Text(items.into()));
    f.session.dispatch("node.add", &json!({"canvas": C, "node": batch})).unwrap();
    let old: Vec<EdgeId> = f.session.document().canvases()[&C].edges().values().filter(|edge| edge.to.node == node).map(|edge| edge.id).collect();
    for id in old {
        f.session.dispatch("edge.disconnect", &json!({"canvas": C, "id": id})).unwrap();
    }
    let port = f.session.document().canvases()[&C].nodes()[&node].inputs[0].name.clone();
    let edge = json!({"id": EdgeId::from_bytes([33; 16]), "from": {"node": BATCH, "port": "item"}, "to": {"node": node, "port": port}, "order": 0});
    f.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    f
}

/// The same with the technique inside another.
fn nested(items: &str) -> Fixture {
    let mut f = fixture();
    let publish = json!({"canvas": C, "published": OUTER_VERSION, "seed": NodeId::from_bytes([34; 16]), "technique": TechniqueId::from_bytes([35; 16]), "name": "Around",
        "inputs": [{"node": MOON, "name": "Subject"}], "outputs": [{"node": PLACED, "name": "Answer"}]});
    f.session.dispatch("technique.publish", &publish).unwrap();
    f.session.dispatch("technique.place", &json!({"canvas": C, "version": OUTER_VERSION, "id": OUTER, "pos": {"x": 900.0, "y": 0.0}})).unwrap();
    let canvas = f.session.document().canvases().get(&C).unwrap();
    let inner: Vec<NodeId> =
        nodecraft_exec::technique::expand(f.session.document().canvases(), canvas, f.session.kinds()).unwrap().inner.keys().copied().collect();
    let routing = routing(&f.canned, &inner);
    f.session.set_provider_routing(routing).unwrap();
    batch_into(f, OUTER, items)
}

fn quote(f: &mut Fixture, node: NodeId) -> serde_json::Value {
    f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [node]})).unwrap()
}

fn start_node(f: &mut Fixture, node: NodeId) {
    let q = quote(f, node);
    let amounts: serde_json::Map<_, _> = q["totals"].as_object().unwrap().iter().map(|(currency, total)| (currency.clone(), total["micros"].clone())).collect();
    let accept = json!({"token": q["token"], "partial": q["complete"] != true, "unpriced_jobs": 4, "amounts": amounts});
    f.session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [node], "accept": accept})).unwrap();
}

fn drive(f: &mut Fixture) -> Vec<RunNotice> {
    pump_until(f, "the run never finished", |f| !f.host.is_busy())
}

/// Runs `node`; how many requests that took.
fn run(f: &mut Fixture, node: NodeId) -> usize {
    let before = f.canned.requests();
    start_node(f, node);
    drive(f);
    f.canned.requests() - before
}

/// What `node`'s newest result has for each item; `None` for one it lacks.
fn answers(f: &Fixture, node: NodeId) -> Vec<Option<String>> {
    let card = &f.session.document().canvases()[&C].nodes()[&node];
    let Some(made) = card.history.last() else { return Vec::new() };
    let [Value::List(items)] = &made.outputs[..] else { panic!("{made:?}") };
    items.iter().map(|item| if let Value::Text(text) = item { Some(text.clone()) } else { None }).collect()
}

fn edited(item: &str) -> Option<String> {
    Some(format!("edited: draft: {item}"))
}

/// The one result held, which is the writer's: `outputs` of them, taken up by the next run.
fn only_held(f: &Fixture, outputs: usize) -> HeldView {
    let held = f.host.held_results();
    let [view] = &held[..] else { panic!("{held:?}") };
    assert!(view.outputs == outputs && view.paid && view.reuse && view.pending.is_none(), "{view:?}");
    view.clone()
}

/// The keys behind the newest result, each of which was charged once.
fn calls(f: &Fixture, node: NodeId) -> usize {
    let card = &f.session.document().canvases()[&C].nodes()[&node];
    let keys = card.history.last().unwrap().job_keys.clone().expect("every call is known");
    let distinct: std::collections::BTreeSet<_> = keys.iter().collect();
    assert_eq!(distinct.len(), keys.len());
    keys.len()
}

#[test]
fn what_an_unfinished_item_already_has_is_held_and_taken_up() {
    let mut f = on_a_batch("a fox\nan owl\na hen");
    *f.canned.fails.lock().unwrap() = Some("draft: a".into());
    assert_eq!(run(&mut f, PLACED), 6, "three writers, three editors");
    // Every editor failed: the technique failed as a whole, and nothing is on its card.
    assert!(answers(&f, PLACED).is_empty());
    only_held(&f, 3);

    *f.canned.fails.lock().unwrap() = Some("draft: an owl".into());
    assert_eq!(run(&mut f, PLACED), 3, "the editors alone");
    assert_eq!(answers(&f, PLACED), [edited("a fox"), None, edited("a hen")]);
    let owl = only_held(&f, 1);
    assert!(owl.node == PLACED && !owl.retry, "{owl:?}");

    // Failing again gives it back, once.
    assert_eq!(run(&mut f, PLACED), 1);
    assert_eq!(only_held(&f, 1), owl);

    *f.canned.fails.lock().unwrap() = None;
    assert_eq!(run(&mut f, PLACED), 1, "the owl's editor alone");
    assert_eq!(answers(&f, PLACED), [edited("a fox"), edited("an owl"), edited("a hen")]);
    assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
    assert_eq!(calls(&f, PLACED), 7, "three writers, and the editors that were asked for the items' results");
}

#[test]
fn an_inner_result_of_an_item_that_failed_is_held_beside_a_partial_result() {
    let mut f = on_a_batch("a fox\nan owl");
    *f.canned.fails.lock().unwrap() = Some("draft: an owl".into());
    start_node(&mut f, PLACED);
    let notices = drive(&mut f);
    assert!(failed(&notices).is_some_and(|reason| reason.contains("is held, and running this card again uses it")), "the card says so: {notices:?}");
    let view = only_held(&f, 1);
    assert_eq!(view.reason, "its technique didn't finish the item it was made for");
    // It can still be put on the canvas, and then it isn't the next run's any more.
    f.session.dispatch("run.held_place", &json!({"id": view.id})).unwrap();
    pump_until(&mut f, "placing never settled", |f| f.host.held_results().is_empty());
    assert_eq!(placed(&f), ["draft: an owl"]);
    *f.canned.fails.lock().unwrap() = None;
    assert_eq!(run(&mut f, PLACED), 2, "the owl is written and edited anew");
    assert_eq!(answers(&f, PLACED), [edited("a fox"), edited("an owl")]);
}

#[test]
fn a_run_stopped_at_its_limit_loses_no_inner_result() {
    let mut f = batch_into(fixture_of(false, false, BY_USAGE), PLACED, "a fox\nan owl");
    *f.canned.says_cost.lock().unwrap() = Some(30_000);
    let limited = |f: &mut Fixture, limit: u64| {
        let q = quote(f, PLACED);
        let before = f.canned.requests();
        let accept = json!({"token": q["token"], "partial": true, "unpriced_jobs": 4, "amounts": {}, "stop_at": {"USD": limit}});
        f.session.dispatch("run.start", &json!({"canvas": C, "mode": "selected", "nodes": [PLACED], "accept": accept})).unwrap();
        drive(f);
        f.canned.requests() - before
    };
    // Both writers and one editor make 0.09; the other editor would make it 0.12.
    assert_eq!(limited(&mut f, 100_000), 3);
    assert_eq!(answers(&f, PLACED).iter().flatten().count(), 1);
    only_held(&f, 1);
    // One job's worth is enough to go on.
    assert_eq!(limited(&mut f, 30_000), 1, "the other editor alone");
    assert_eq!(answers(&f, PLACED), [edited("a fox"), edited("an owl")]);
    assert!(f.host.held_results().is_empty());
}

#[test]
fn a_cancel_loses_no_inner_result() {
    use nodecraft_engine::run_jobs::JobState;
    for all in [true, false] {
        let mut f = on_a_batch("a fox\nan owl");
        *f.canned.stuck.lock().unwrap() = Some("draft: an owl".into());
        start_node(&mut f, PLACED);
        let done = |f: &Fixture| f.host.jobs().iter().filter(|job| job.state == JobState::Done && job.provider.is_some()).count();
        pump_until(&mut f, "the fox never finished", |f| f.canned.requests() == 4 && done(f) == 3);
        if all {
            f.host.cancel_all();
        } else {
            let owl = f.host.jobs().iter().find(|job| !job.state.is_final() && job.provider.is_some()).unwrap().key;
            f.host.cancel(owl).unwrap();
        }
        drive(&mut f);
        if all {
            // The technique never got to its result: all it has is held.
            let held = f.host.held_results();
            assert!(answers(&f, PLACED).is_empty() && held.iter().all(|view| view.reuse && view.paid), "{held:?}");
            assert_eq!(held.iter().map(|view| view.outputs).sum::<usize>(), 3, "{held:?}");
        } else {
            assert_eq!(answers(&f, PLACED), [edited("a fox"), None]);
            only_held(&f, 1);
        }
        *f.canned.stuck.lock().unwrap() = None;
        f.canned.cancelled.lock().unwrap().clear();
        assert_eq!(run(&mut f, PLACED), 1, "the owl's editor alone");
        assert_eq!(answers(&f, PLACED), [edited("a fox"), edited("an owl")]);
        assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
        let taken = f.host.jobs().iter().filter(|job| job.paid_before).count();
        assert_eq!(taken, if all { 3 } else { 1 });
        assert!(f.host.jobs().iter().all(|job| !job.paid_before || (!job.sent && job.charge.is_none() && !job.may_have_been_charged())));
    }
}

/// Quits with the fox finished and the owl's editor still with its provider, or, `lost`, with it.
fn quit(make: impl Fn() -> Fixture, node: NodeId, lost: bool) -> (MemoryHeld, MemoryJournal) {
    let (store, journal) = (MemoryHeld::default(), MemoryJournal::default());
    let mut f = make();
    f.host.open_held(Box::new(store.clone())).unwrap();
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    *f.canned.stuck.lock().unwrap() = Some("draft: an owl".into());
    start_node(&mut f, node);
    pump_until(&mut f, "it never got to the owl's editor", |_| {
        let owl = journal.saved().is_some_and(|saved| saved.submitted.iter().map(|job| job.handle.remote_id.as_str()).eq(["canned-text|draft: an owl"]));
        owl && store.list().unwrap().records.len() == 3
    });
    f.host.shut_down();
    (store, if lost { MemoryJournal::default() } else { journal })
}

#[test]
fn a_quit_loses_no_inner_result_and_leaves_none_that_was_used() {
    let make = || on_a_batch("a fox\nan owl");
    let (store, journal) = quit(make, PLACED, true);
    let mut f = relaunch(make, &store, &journal);
    assert_eq!(answers(&f, PLACED), [edited("a fox"), None], "{:?}", f.host.held_results());
    // The fox's draft is behind what is on the card.
    assert_eq!(only_held(&f, 1).items, [1]);
    assert_eq!(run(&mut f, PLACED), 1, "the owl's editor alone");
    assert_eq!(answers(&f, PLACED), [edited("a fox"), edited("an owl")]);
    assert_eq!(calls(&f, PLACED), 4);
    assert!(f.host.held_results().is_empty() && store.list().unwrap().records.is_empty());

    // Still with its provider: it is fetched, and nothing is left over.
    let (store, journal) = quit(make, PLACED, false);
    let f = relaunch(make, &store, &journal);
    assert_eq!(answers(&f, PLACED), [edited("a fox"), edited("an owl")]);
    assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
    assert!(store.list().unwrap().records.is_empty());
    assert_eq!((f.canned.requests(), calls(&f, PLACED)), (0, 4));
}

/// Nothing goes on the card of a technique around another by itself, but its next run uses it all.
#[test]
fn a_quit_loses_no_result_of_a_nested_technique() {
    let make = || nested("a fox\nan owl");
    for lost in [true, false] {
        let (store, journal) = quit(make, OUTER, lost);
        let mut f = relaunch(make, &store, &journal);
        let held = f.host.held_results();
        assert_eq!(held.iter().map(|view| view.outputs).sum::<usize>(), if lost { 3 } else { 4 }, "{held:?}");
        assert!(held.iter().all(|view| view.reuse && view.saved), "{held:?}");
        assert_eq!(run(&mut f, OUTER), usize::from(lost), "the owl's editor at most");
        assert_eq!(answers(&f, OUTER), [edited("a fox"), edited("an owl")]);
        assert_eq!(calls(&f, OUTER), 4);
        assert!(f.host.held_results().is_empty() && store.list().unwrap().records.is_empty());
    }
}

#[test]
fn what_a_run_takes_up_survives_a_quit_in_the_middle_of_it() {
    let (store, _) = quit(|| on_a_batch("a fox\nan owl"), PLACED, true);
    let mut f = relaunch(|| on_a_batch("a fox\nan owl"), &store, &MemoryJournal::default());
    *f.canned.stuck.lock().unwrap() = Some("draft: an owl".into());
    let view = only_held(&f, 1);
    start_node(&mut f, PLACED);
    pump_until(&mut f, "the editor was never sent", |f| f.canned.requests() == 1);
    // While the run has it, nobody else gets it.
    let held = f.host.held_results();
    assert!(matches!(&held[..], [used] if used.id == view.id && used.pending == Some(nodecraft_engine::run_host::HeldAction::Use)), "{held:?}");
    for command in ["run.held_place", "run.held_discard", "run.held_retry"] {
        assert!(f.session.dispatch(command, &json!({"id": view.id})).is_err(), "{command}");
    }
    f.host.shut_down();
    drop(f);

    let mut f = relaunch(|| on_a_batch("a fox\nan owl"), &store, &MemoryJournal::default());
    only_held(&f, 1);
    // This project wasn't saved with the fox on its card.
    assert_eq!(run(&mut f, PLACED), 3, "the owl isn't written again");
    assert_eq!(answers(&f, PLACED), [edited("a fox"), edited("an owl")]);
    assert!(f.host.held_results().is_empty() && store.list().unwrap().records.is_empty());
}

#[test]
fn a_nested_techniques_inner_results_are_held_and_taken_up_too() {
    let mut f = nested("a fox\nan owl");
    *f.canned.fails.lock().unwrap() = Some("draft: an owl".into());
    assert_eq!(run(&mut f, OUTER), 4);
    assert_eq!(answers(&f, OUTER), [edited("a fox"), None]);
    assert_eq!(only_held(&f, 1).node, OUTER);
    *f.canned.fails.lock().unwrap() = None;
    assert_eq!(run(&mut f, OUTER), 1);
    assert_eq!(answers(&f, OUTER), [edited("a fox"), edited("an owl")]);
    assert!(f.host.held_results().is_empty());
}

#[test]
fn only_a_job_that_asks_for_exactly_the_same_takes_a_held_result() {
    let mut f = on_a_batch("a fox\nan owl");
    *f.canned.fails.lock().unwrap() = Some("draft: an owl".into());
    run(&mut f, PLACED);
    *f.canned.fails.lock().unwrap() = None;
    f.session.dispatch("node.param_set", &json!({"canvas": C, "id": BATCH, "name": "text", "value": Value::Text("a fox\na hen".into())})).unwrap();
    assert_eq!(run(&mut f, PLACED), 4, "another batch, another run");
    only_held(&f, 1);
    f.session.dispatch("run.held_discard", &json!({"id": only_held(&f, 1).id})).unwrap();
    assert!(f.host.held_results().is_empty());
    f.session.dispatch("node.param_set", &json!({"canvas": C, "id": BATCH, "name": "text", "value": Value::Text("a fox\\nan owl".into())})).unwrap();
    assert_eq!(run(&mut f, PLACED), 2, "discarded, so the owl is bought; the fox is still there");
}

/// Two cards side by side, one of which fails for an item: what the other made for it is held.
#[test]
fn a_branch_of_an_unfinished_item_is_held_and_taken_up() {
    let mut f = batch_into(fixture_with(true), PLACED, "a fox\nan owl");
    *f.canned.fails.lock().unwrap() = Some("canned-aside|an owl".into());
    assert_eq!(run(&mut f, PLACED), 4);
    let view = only_held(&f, 1);
    assert_eq!((view.model.as_str(), &view.items[..]), ("canned-text", &[1][..]));
    *f.canned.fails.lock().unwrap() = None;
    assert_eq!(run(&mut f, PLACED), 1);
    assert!(f.host.held_results().is_empty());
    let made = f.session.document().canvases()[&C].nodes()[&PLACED].history.last().unwrap().clone();
    assert!(made.incomplete.is_none() && made.outputs.len() == 2, "{made:?}");
}

/// A card that every item shares made what the finished items are made with, so it isn't held.
#[test]
fn what_finished_items_share_was_used() {
    const SHARED: CanvasId = CanvasId::from_bytes([41; 16]);
    const CARD: NodeId = NodeId::from_bytes([42; 16]);
    const FIXED: NodeId = NodeId::from_bytes([43; 16]);
    let mut f = fixture_with(true);
    let fixed = f.session.document().canvases()[&C].nodes()[&SOURCE].clone();
    f.session.dispatch("node.add", &json!({"canvas": C, "node": nodecraft_graph::Node { id: FIXED, ..fixed }})).unwrap();
    f.session.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([10; 16])})).unwrap();
    let edge = json!({"id": EdgeId::from_bytes([44; 16]), "from": {"node": FIXED, "port": "out"}, "to": {"node": WRITER, "port": "prompt"}, "order": 0});
    f.session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
    let publish = json!({"canvas": C, "published": SHARED, "seed": NodeId::from_bytes([45; 16]), "technique": TechniqueId::from_bytes([46; 16]), "name": "Shared",
        "inputs": [{"node": SOURCE, "name": "Subject"}], "outputs": [{"node": WRITER, "name": "Answer"}, {"node": EDITOR, "name": "Aside"}]});
    f.session.dispatch("technique.publish", &publish).unwrap();
    f.session.dispatch("technique.place", &json!({"canvas": C, "version": SHARED, "id": CARD, "pos": {"x": 900.0, "y": 0.0}})).unwrap();
    let canvas = f.session.document().canvases().get(&C).unwrap();
    let inner: Vec<NodeId> =
        nodecraft_exec::technique::expand(f.session.document().canvases(), canvas, f.session.kinds()).unwrap().inner.keys().copied().collect();
    let routing = routing(&f.canned, &inner);
    f.session.set_provider_routing(routing).unwrap();
    let mut f = batch_into(f, CARD, "a fox\nan owl");
    *f.canned.fails.lock().unwrap() = Some("canned-aside|an owl".into());
    assert_eq!(run(&mut f, CARD), 3, "the shared one, and one for each item");
    assert!(f.session.document().canvases()[&C].nodes()[&CARD].history.last().unwrap().incomplete.is_some());
    assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
    // Such a technique runs in full again, and its price says so.
    assert_eq!(quote(&mut f, CARD)["totals"]["USD"]["micros"], 30_000);
}

/// Quits while the provider is at what `node` asks it for the owl, a job that needs others' results.
/// With `older`, the journal says of it only what a NodeCraft before this wrote down.
fn quit_at_the_owl(make: impl Fn() -> Fixture, node: NodeId, older: bool) -> (MemoryHeld, MemoryJournal) {
    let (store, journal) = (MemoryHeld::default(), MemoryJournal::default());
    let mut f = make();
    f.host.open_held(Box::new(store.clone())).unwrap();
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    *f.canned.stuck.lock().unwrap() = Some("an owl".into());
    start_node(&mut f, node);
    // The fox is written by then. Nothing is edited before both are.
    pump_until(&mut f, "the owl was never asked for", |f| {
        f.canned.requests() == 2
            && journal.saved().is_some_and(|saved| saved.submitted.iter().map(|job| job.handle.remote_id.as_str()).eq(["canned-text|an owl"]))
    });
    f.host.shut_down();
    if older {
        let mut saved: serde_json::Value = serde_json::from_slice(&journal.saved().unwrap().to_bytes().unwrap()).unwrap();
        let job = saved["submitted"][0].as_object_mut().unwrap();
        job.remove("recipe");
        job.remove("technique");
        journal.save(&Journal::from_bytes(&serde_json::to_vec(&saved).unwrap()).unwrap()).unwrap();
    }
    (store, journal)
}

/// The owl among what is held after the next launch, `meanwhile` something happened to the project.
fn owl_after(make: impl Fn() -> Fixture, store: &MemoryHeld, journal: &MemoryJournal, meanwhile: impl FnOnce(&mut Fixture)) -> (Fixture, HeldView) {
    let mut f = make();
    f.host.open_held(Box::new(store.clone())).unwrap();
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    let binding = ProviderRouting::new().bind_default(Arc::new(f.canned.clone())).unwrap();
    f.host.resume(&f.session, &binding);
    meanwhile(&mut f);
    pump_until(&mut f, "the owl never came", |f| !f.host.is_busy());
    let view = f.host.held_results().into_iter().find(|view| view.reason != "NodeCraft stopped before the rest of its step finished");
    (f, view.expect("the owl is held"))
}

/// What is known of a job that another NodeCraft saved is read off its card; a plain card's next run
/// never uses a held result, so nobody is told that it does.
#[test]
fn only_what_is_known_to_be_a_techniques_waits_for_its_next_run() {
    let of_technique = || on_a_batch("a fox\nan owl");
    let of_card = || batch_into(fixture(), WRITER, "a fox\nan owl");
    // A plain batch card's.
    let (store, journal) = quit_at_the_owl(of_card, WRITER, true);
    let (f, owl) = owl_after(of_card, &store, &journal, |_| {});
    assert!(owl.node == WRITER && owl.paid && !owl.reuse && !owl.retry, "{owl:?}");
    let holds = nodecraft_engine::sheet_cmds::batch::RetryHolds::of(C, &[], &f.host.held_results(), &Default::default());
    assert_eq!(holds.held, [WRITER].into(), "it waits for a person's decision");
    assert_eq!(f.host.held_results().iter().filter(|view| view.reuse).count(), 0);
    // A technique's, whether or not the journal says so.
    for older in [true, false] {
        let (store, journal) = quit_at_the_owl(of_technique, PLACED, older);
        let (mut f, owl) = owl_after(of_technique, &store, &journal, |_| {});
        assert!(owl.node == PLACED && owl.paid && owl.reuse, "{older}: {owl:?}");
        assert_eq!(run(&mut f, PLACED), 2, "{older}: both are only edited");
        assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
    }
    // Its project isn't open, or its card is gone.
    let closed = |f: &mut Fixture| {
        let project = Project::new(ProjectId::from_bytes([0x77; 16]), "Another").unwrap();
        f.session = Session::new(project).unwrap();
    };
    let deleted = |f: &mut Fixture| {
        f.session.dispatch("node.remove", &json!({"canvas": C, "id": PLACED})).unwrap();
    };
    for older in [true, false] {
        for (meanwhile, what) in [(&closed as &dyn Fn(&mut Fixture), "closed"), (&deleted, "deleted")] {
            let (store, journal) = quit_at_the_owl(of_technique, PLACED, older);
            let (_, owl) = owl_after(of_technique, &store, &journal, meanwhile);
            assert_eq!(owl.reuse, !older, "{what}: {owl:?}");
        }
    }
}

/// The result came after a restart, but its card is gone. It is held, so nobody is told that it may still
/// be billed: it was, whatever it cost, and it is there.
#[test]
fn a_result_that_no_longer_fits_its_card_after_a_restart_is_billed_and_not_in_doubt() {
    for pricing in [r#"type = "per_call", price = "0.01 USD""#, r#"type = "by_usage", currency = "USD""#] {
        let of_technique = || batch_into(fixture_of(false, false, pricing), PLACED, "a fox\nan owl");
        let (store, journal) = quit_at_the_owl(of_technique, PLACED, false);
        let (mut f, owl) = owl_after(of_technique, &store, &journal, |f| {
            f.session.dispatch("node.remove", &json!({"canvas": C, "id": PLACED})).unwrap();
        });
        assert!(owl.paid, "{pricing}: {owl:?}");
        f.host.pump(&mut f.session);
        let jobs = f.host.jobs();
        let [job] = jobs.as_slice() else { panic!("{jobs:?}") };
        assert!(matches!(&job.state, nodecraft_engine::run_jobs::JobState::Failed { reason, .. } if reason.contains("paid result is held")), "{job:?}");
        assert_eq!(job.billed(), nodecraft_engine::run_jobs::Billed::Yes, "{pricing}: {job:?}");
        assert!(f.host.open_charges().is_empty(), "{pricing}: nobody has to settle it");
        assert!(f.host.possibly_charged().contains(&(C, PLACED)), "and a bulk retry leaves it alone");
    }
}

/// A result its provider cut short is a person's to judge, also when it comes after a restart.
#[test]
fn a_result_cut_short_is_never_given_to_the_next_run() {
    let make = || on_a_batch("a fox\nan owl");
    let cut = |f: &Fixture| *f.canned.cuts.lock().unwrap() = Some("an owl".into());
    let mut f = make();
    cut(&f);
    run(&mut f, PLACED);
    let held = f.host.held_results();
    assert!(held.iter().any(|view| view.reason.contains("token limit")), "{held:?}");
    assert!(held.iter().filter(|view| view.reason.contains("token limit")).all(|view| !view.reuse), "{held:?}");

    let (store, journal) = quit_at_the_owl(make, PLACED, false);
    let (mut f, owl) = owl_after(make, &store, &journal, |f| cut(f));
    assert!(owl.reason.contains("token limit") && !owl.reuse, "{owl:?}");
    *f.canned.cuts.lock().unwrap() = None;
    assert_eq!(run(&mut f, PLACED), 3, "the owl is written again, and both are edited");
    assert_eq!(answers(&f, PLACED), [edited("a fox"), edited("an owl")]);
    let held = f.host.held_results();
    assert!(matches!(&held[..], [left] if left.id == owl.id), "it still waits: {held:?}");

    // Nor after one more.
    let mut f = make();
    f.host.open_held(Box::new(store)).unwrap();
    assert!(f.host.held_results().iter().all(|view| !view.reuse));
}

#[path = "calls_sent.rs"]
mod calls_sent;
