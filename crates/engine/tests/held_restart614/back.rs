//! Batch items that finished before or after a restart go into a partial result of their card
//! (#1239), each once, so running the card again makes only what is missing. One whose card changed
//! or is gone stays held.
use super::*;

/// Stopped with the fox saved and the owl with the provider, or `lost` with it.
fn stopped(lost: bool) -> (MemoryHeld, MemoryJournal) {
    let (store, journal) = (MemoryHeld::default(), MemoryJournal::default());
    let mut f = mid_batch(Box::new(store.clone()), &journal);
    pump_until(&mut f, "the fox was never saved", |_| saved(&store).len() == 1);
    f.host.shut_down();
    if lost {
        return (store, MemoryJournal::default());
    }
    assert_eq!(followed(&journal), ["an owl"]);
    (store, journal)
}

/// What the app does each frame once it is settled which project is open.
fn back(f: &mut Fixture) -> Vec<RunNotice> {
    f.host.put_back(&f.session);
    let mut notices = drive(f);
    notices.extend(pump_until(f, "it never settled", |f| f.host.held_results().iter().all(|view| view.pending.is_none())));
    notices
}

/// Everything there is of `f`'s card: one result, whole or lacking `lacks`.
fn only_result(f: &Fixture, lacks: &[u32]) -> Generation {
    let history = history(f);
    let [result] = &history[..] else { panic!("{history:?}") };
    assert_eq!(result.items.len(), 2);
    let missing: Vec<u32> = result.incomplete.iter().flat_map(|incomplete| &incomplete.missing).map(|missing| missing.item).collect();
    assert_eq!(missing, lacks, "{result:?}");
    result.clone()
}

/// `f`'s project as saved, opened by the next launch on `store`.
fn reopen(f: Fixture, store: &MemoryHeld) -> Fixture {
    let project = f.session.document().clone();
    drop(f);
    let f = fixture_of(project, Box::new(store.clone()));
    f.canned.answer("a fox", vec![image()]);
    f.canned.answer("an owl", vec![image()]);
    f
}

#[test]
fn a_batch_cut_off_by_a_restart_is_whole_on_its_card() {
    let (store, journal) = stopped(false);
    let mut f = relaunch(&store, &journal);
    let notices = back(&mut f);
    assert!(notices.contains(&RunNotice::Recorded { canvas: C, node: PAINTER }), "{notices:?}");
    let whole = only_result(&f, &[]);
    assert_eq!(whole.settings.iter().map(|job| job.item).collect::<Vec<_>>(), [Some(0), Some(1)], "in item order");
    assert!(f.host.held_results().is_empty() && saved(&store).is_empty() && followed(&journal).is_empty());
    assert_eq!(f.canned.requests(), 0, "nothing is bought again");

    let mut f = reopen(f, &store);
    back(&mut f);
    only_result(&f, &[]);
}

#[test]
fn running_the_card_again_makes_only_what_is_missing() {
    let (store, _) = stopped(true);
    let mut f = relaunch(&store, &MemoryJournal::default());
    back(&mut f);
    let partial = only_result(&f, &[1]);
    assert_eq!(f.session.document().canvases()[&C].nodes()[&PAINTER].active, Some(partial.id));
    let quote = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]})).unwrap();
    assert_eq!(quote["totals"]["USD"]["micros"], 10_000, "one picture: {quote}");
    start(&mut f);
    drive(&mut f);
    assert_eq!((f.canned.requests(), charges(&f)), (1, 1), "the owl alone is bought");
    let history = history(&f);
    assert!(history.last().is_some_and(|result| result.incomplete.is_none()), "{history:?}");
}

#[test]
fn an_item_whose_batch_changed_stays_held_until_it_fits_again() {
    let (store, journal) = stopped(false);
    let mut f = relaunch(&store, &journal);
    f.session.dispatch("node.param_set", &json!({"canvas": C, "id": BATCH, "name": "text", "value": Value::Text("a fox\na hen".into())})).unwrap();
    let notices = back(&mut f);
    assert!(history(&f).is_empty());
    let held = f.host.held_results();
    assert_eq!(held.iter().map(|view| view.outputs).sum::<usize>(), 2, "{held:?}");
    assert!(held.iter().all(|view| view.saved && view.retry && view.reason.contains("its card or its batch changed since it was sent")), "{held:?}");
    let failed = notices.iter().filter(|notice| matches!(notice, RunNotice::Failed { .. })).count();
    assert_eq!(failed, 1, "only the owl, which came just now, is news: {notices:?}");
    // It isn't tried over and over.
    f.host.put_back(&f.session);
    assert!(f.host.held_results().iter().all(|view| view.pending.is_none()));

    f.session.dispatch("edit.undo", &json!({})).unwrap();
    for view in held {
        act(&mut f, "run.held_retry", view.id);
    }
    only_result(&f, &[]);
    assert!(f.host.held_results().is_empty() && saved(&store).is_empty());
    assert_eq!(f.canned.requests(), 0);
}

#[test]
fn an_item_whose_card_is_gone_stays_held_until_it_is_back() {
    let (store, journal) = stopped(false);
    let mut f = relaunch(&store, &journal);
    f.session.dispatch("node.remove", &json!({"canvas": C, "id": PAINTER})).unwrap();
    back(&mut f);
    let held = f.host.held_results();
    assert_eq!(held.iter().map(|view| view.outputs).sum::<usize>(), 2, "{held:?}");
    f.session.dispatch("edit.undo", &json!({})).unwrap();
    for view in held {
        act(&mut f, "run.held_retry", view.id);
    }
    only_result(&f, &[]);
    assert!(f.host.held_results().is_empty() && saved(&store).is_empty());
}

#[test]
fn an_item_of_another_project_waits_for_that_project() {
    let (store, _) = stopped(true);
    let mut other = Project::new(ProjectId::from_bytes([75; 16]), "Another").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut other).unwrap();
    let mut f = fixture_of(other, Box::new(store.clone()));
    back(&mut f);
    let held = f.host.held_results();
    assert!(matches!(held.as_slice(), [view] if view.reason == "NodeCraft stopped before the rest of its step finished"), "{held:?}");
    drop(f);
    let mut f = relaunch(&store, &MemoryJournal::default());
    back(&mut f);
    only_result(&f, &[1]);
}

/// The batch was run again meanwhile: what it made stays, and the older picture isn't lost.
#[test]
fn an_item_never_replaces_one_made_since() {
    let (store, _) = stopped(true);
    let mut f = relaunch(&store, &MemoryJournal::default());
    f.canned.answers.lock().unwrap().clear();
    f.canned.answer("a fox", vec![picture(9)]);
    f.canned.answer("an owl", vec![picture(9)]);
    start(&mut f);
    // Not while its card runs either.
    f.host.put_back(&f.session);
    drive(&mut f);
    let made = only_result(&f, &[]);
    back(&mut f);
    assert_eq!(only_result(&f, &[]), made);
    let held = f.host.held_results();
    assert!(matches!(held.as_slice(), [view] if view.saved && view.reason.contains("its card has another result for that item by now")), "{held:?}");
}

#[test]
fn an_item_that_a_crash_left_saved_after_it_landed_goes_nowhere() {
    let (store, _) = stopped(true);
    let (id, _) = store.list().unwrap().records[0];
    let record = store.read(id).unwrap();
    let mut f = relaunch(&store, &MemoryJournal::default());
    back(&mut f);
    let landed = only_result(&f, &[1]);
    // As if NodeCraft had stopped between the two.
    store.put_raw(id, record);
    let mut f = reopen(f, &store);
    back(&mut f);
    assert_eq!(only_result(&f, &[1]), landed);
    assert!(f.host.held_results().is_empty() && saved(&store).is_empty());
}

#[test]
fn an_item_waits_while_its_card_runs() {
    let (store, journal) = stopped(false);
    let mut f = relaunch(&store, &journal);
    f.canned.gated.store(true, Ordering::SeqCst);
    f.host.put_back(&f.session);
    start(&mut f);
    // The owl is still followed, so only the fox is asked for.
    pump_until(&mut f, "the card's run never sent anything", |f| f.canned.requests() == 1);
    assert!(history(&f).is_empty() && f.host.held_results().len() == 1, "{:?}", f.host.held_results());
    f.canned.gated.store(false, Ordering::SeqCst);
    drive(&mut f);
    pump_until(&mut f, "it never settled", |f| f.host.held_results().iter().all(|view| view.pending.is_none()));
    // The run's fox is the same file as the earlier one, which is then there already; the owl goes
    // into the run's result, which lacks it.
    only_result(&f, &[]);
    assert_eq!(f.canned.requests(), 1);
    assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
}

#[test]
fn place_all_puts_every_held_result_of_the_project_beside_its_card() {
    let store = MemoryHeld::default();
    let mut f = fixture(true, &store);
    hold_one(&mut f);
    hold_one(&mut f);
    f.canned.answer("a fox", vec![image()]);
    f.canned.answer("an owl", vec![image()]);
    run_then_remove_the_card(&mut f, 4);
    assert_eq!(f.host.held_results().len(), 3);
    let asked = f.session.dispatch("run.held_place_all", &json!({})).unwrap();
    assert_eq!(asked, json!({"placing": 3, "in_other_projects": 0}));
    pump_until(&mut f, "they were never placed", |f| f.host.held_results().is_empty());
    assert_eq!(placed(&f).len(), 4);
    let mut at: Vec<(i64, i64)> = f.session.document().canvases()[&C].nodes().values().map(|node| (node.pos.x as i64, node.pos.y as i64)).collect();
    let cards = at.len();
    at.sort_unstable();
    at.dedup();
    assert!(at.len() >= cards - 1, "none hides another (the batch and the card were made at one spot): {at:?}");
    assert!(saved(&store).is_empty());
    assert_eq!(f.session.dispatch("run.held_place_all", &json!({})).unwrap()["placing"], 0);
    assert!(f.session.dispatch("run.held_place_all", &json!({"id": 1})).is_err());

    // Those of another project stay where they are.
    f.session.dispatch("run.held_place_all", &json!({})).unwrap();
    let mut f = fixture(false, &store);
    hold_one(&mut f);
    drop(f);
    let mut other = Project::new(ProjectId::from_bytes([75; 16]), "Another").unwrap();
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut other).unwrap();
    let mut f = fixture_of(other, Box::new(store.clone()));
    assert_eq!(f.session.dispatch("run.held_place_all", &json!({})).unwrap(), json!({"placing": 0, "in_other_projects": 1}));
    f.host.pump(&mut f.session);
    assert_eq!((f.host.held_results().len(), saved(&store).len()), (1, 1));
}

/// Variations that finished before the stop come back by themselves too, each as its own result.
#[test]
fn variations_that_finished_before_a_stop_are_recorded_once() {
    let store = MemoryHeld::default();
    let mut f = fixture(false, &store);
    f.host.open_journal(Box::<MemoryJournal>::default()).unwrap();
    f.canned.answer("a fox", vec![image()]);
    f.session.dispatch("node.variations_set", &json!({"canvas": C, "id": PAINTER, "count": 3})).unwrap();
    *f.canned.late_from.lock().unwrap() = Some(2);
    start(&mut f);
    pump_until(&mut f, "the finished variations were never saved", |_| saved(&store).len() == 2);
    f.host.shut_down();
    let records: Vec<_> = saved(&store).into_iter().map(|id| (id, store.read(id).unwrap())).collect();
    let mut f = reopen(f, &store);
    back(&mut f);
    let made = history(&f);
    assert_eq!((made.len(), f.host.held_results().len(), saved(&store).len()), (2, 0, 0));
    for (id, record) in records {
        store.put_raw(id, record);
    }
    let mut f = reopen(f, &store);
    back(&mut f);
    assert_eq!((history(&f), f.host.held_results().len(), saved(&store).len()), (made, 0, 0), "they are there already");
}

/// A picture other than [`image`]'s.
fn picture(tint: u8) -> Output {
    let pixels = [tint, 40, 90, 255].repeat(16);
    Output::Bytes { mime: "image/png".into(), bytes: Arc::from(nodecraft_media::encode_png(4, 4, &pixels, &nodecraft_media::Limits::default()).unwrap()) }
}

/// What `history.settings` says the card's newest result cost, and the keys it was charged under.
fn cost(f: &Fixture) -> (nodecraft_engine::result_settings::Cost, Vec<String>) {
    let result = history(f).last().unwrap().clone();
    let at = nodecraft_engine::result_settings::Recorded { canvas: C, id: PAINTER, generation: result.id, call: 0 };
    (f.session.result_settings(at).unwrap().cost, result.job_keys.expect("every call behind it is known"))
}

/// A result put together out of what finished before and after a restart, and one that goes on from
/// it, name every call they were charged for (#1232).
#[test]
fn a_batch_put_together_after_a_restart_knows_what_it_cost() {
    for lost in [false, true] {
        let (store, journal) = (MemoryHeld::default(), MemoryJournal::default());
        let mut f = mid_batch(Box::new(store.clone()), &journal);
        pump_until(&mut f, "the fox was never saved", |_| saved(&store).len() == 1);
        f.host.shut_down();
        let log = f.budget.log.lock().unwrap().clone();
        drop(f);
        let mut f = relaunch(&store, &if lost { MemoryJournal::default() } else { journal });
        *f.budget.log.lock().unwrap() = log;
        f.host.install(&mut f.session);
        back(&mut f);
        if lost {
            let (paid, keys) = cost(&f);
            assert_eq!((paid.calls, keys.len(), paid.traced), (1, 1, true), "{paid:?}");
            assert_eq!(paid.says, "0.01 USD, estimated");
            start(&mut f);
            drive(&mut f);
        }
        let (paid, mut keys) = cost(&f);
        keys.dedup();
        assert_eq!((paid.calls, paid.sent, keys.len(), paid.traced), (2, 2, 2, true), "lost {lost}: {paid:?} {keys:?}");
        assert_eq!(paid.amounts, [nodecraft_types::Money::new(nodecraft_types::Currency::USD, 20_000)], "lost {lost}: {paid:?}");
    }
}
