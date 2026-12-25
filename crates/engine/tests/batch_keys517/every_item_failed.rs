//! A batch none of whose items came back has no result to keep anything in (#1264). Where the provider
//! answers a key it knows with the job it has, the next run asks under the old keys, after a restart too.
//! Where it doesn't, the next run buys them again, and says so before anything is sent.
use super::*;
use nodecraft_engine::run_journal::{JournalStore, MemoryJournal};

const BY_USAGE: &str = r#"type = "by_usage", currency = "USD""#;

/// A batch of two whose replies are both lost, after its run.
fn both_lost(ignores_keys: bool, pricing: &str, journal: &MemoryJournal) -> Fixture {
    let mut f = fixture_of(catalog(pricing));
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    f.keeper.ignores_keys.store(ignores_keys, std::sync::atomic::Ordering::SeqCst);
    let keeper = f.keeper.clone();
    let both = |mode| ["a fox", "an owl"].into_iter().for_each(|prompt| keeper.set(prompt, mode));
    both(Mode::LoseReply);
    let reason = failure(&run(&mut f));
    let says = if ignores_keys { "running this card again buys a new one" } else { "to get its result without paying twice" };
    assert!(reason.contains("it may have been charged") && reason.ends_with(says), "{reason}");
    assert_eq!((made(&f), f.keeper.billed()), (0, 2));
    both(Mode::Answer);
    f
}

/// The same project in the next session, with what the last one saved.
fn restarted(f: &Fixture, pricing: &str, journal: &MemoryJournal) -> Fixture {
    let mut next = fixture_with(&f.keeper.after_a_quit(), f.session.document().clone(), UsageLog::default(), catalog(pricing), 1);
    next.host.open_journal(Box::new(journal.clone())).unwrap();
    next.host.install(&mut next.session);
    let binding = next.binding.clone();
    next.host.resume(&next.session, &binding);
    next
}

/// What a run of the painter would buy although it may have been paid for.
fn again(f: &mut Fixture) -> serde_json::Value {
    f.host.pump(&mut f.session);
    f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]})).unwrap()["may_pay_again"].clone()
}

#[test]
fn a_provider_that_keeps_keys_is_asked_for_every_item_again() {
    for pricing in [PER_CALL, BY_USAGE] {
        for restart in [false, true] {
            let case = format!("{pricing}, restart {restart}");
            let journal = MemoryJournal::default();
            let mut f = both_lost(false, pricing, &journal);
            let keys = f.keeper.sent();
            if restart {
                f.host.shut_down();
                f = restarted(&f, pricing, &journal);
                let told = drive(&mut f);
                assert!(told.is_empty(), "{case}: how they ended was told before: {told:?}");
                assert_eq!(f.keeper.sent().len(), 2, "{case}: nothing is sent by itself");
                assert_eq!(journal.saved().unwrap().submitted.len(), 2, "{case}: and they are still kept");
            }
            assert_eq!(again(&mut f), json!([]), "{case}: nothing is bought again");
            run(&mut f);
            let sent = f.keeper.sent();
            let (mut first, mut second) = (sent[..2].to_vec(), sent[2..].to_vec());
            first.sort();
            second.sort();
            assert_eq!((&first, sent.len(), f.keeper.billed()), (&second, 4, 2), "{case}: {keys:?}");
            assert!(made(&f) == 1 && active(&f).incomplete.is_none(), "{case}");
            assert!(statuses(&f).iter().all(|status| *status == Charge::Actual) || pricing == BY_USAGE, "{case}: {:?}", statuses(&f));
            assert!(journal.saved().unwrap().submitted.is_empty(), "{case}: nothing is left to ask for");
        }
    }
}

#[test]
fn at_a_provider_that_ignores_keys_the_next_run_says_that_it_buys_them_again() {
    for pricing in [PER_CALL, BY_USAGE] {
        for restart in [false, true] {
            let case = format!("{pricing}, restart {restart}");
            let journal = MemoryJournal::default();
            let mut f = both_lost(true, pricing, &journal);
            if restart {
                f.host.shut_down();
                f = restarted(&f, pricing, &journal);
            }
            assert_eq!(again(&mut f), json!([{"node": PAINTER, "requests": 2}]), "{case}");
            run(&mut f);
            assert_eq!(f.keeper.billed(), 4, "{case}: they are bought again, each with a charge of its own");
            assert!(made(&f) == 1 && active(&f).incomplete.is_none(), "{case}");
            // What it made is there now: a run after this one buys nothing that is owed.
            assert_eq!(again(&mut f), json!([]), "{case}");
        }
    }
}

const OURS: &str = "mock";

/// `provider`'s key is replaced, as by a person who saved another one.
fn new_key(f: &mut Fixture, provider: &str) {
    f.host.keys_replaced(&mut f.session, Some(&[provider.to_owned()]));
}

/// How often each request in the usage log is charged, and how.
fn charges(f: &Fixture) -> BTreeMap<String, Vec<Charge>> {
    let mut charges: BTreeMap<String, Vec<Charge>> = BTreeMap::new();
    for entry in f.budget.log.lock().unwrap().entries() {
        charges.entry(entry.idempotency_key.clone()).or_default().push(entry.status);
    }
    charges
}

/// The old keys mean something only to the account they were sent to, and the new key may be another's
/// (#1264). So the next run doesn't ask under them: it buys each again under a key and a charge of its own,
/// and what the first one may have cost stays open. Nobody else's key changes that, and a restart keeps it.
#[test]
fn after_the_providers_key_was_replaced_the_next_run_buys_them_again_with_charges_of_their_own() {
    for restart in ["no", "before the new key", "after the new key"] {
        let journal = MemoryJournal::default();
        let mut f = both_lost(false, PER_CALL, &journal);
        let first = f.keeper.sent();
        if restart == "before the new key" {
            f.host.shut_down();
            f = restarted(&f, PER_CALL, &journal);
        }
        new_key(&mut f, "openai");
        assert_eq!(again(&mut f), json!([]), "restart: {restart}");
        new_key(&mut f, OURS);
        if restart == "after the new key" {
            f.host.pump(&mut f.session);
            f.host.shut_down();
            f = restarted(&f, PER_CALL, &journal);
            let told = drive(&mut f);
            assert!(told.is_empty(), "how they ended was told before: {told:?}");
        }
        assert_eq!(again(&mut f), json!([{"node": PAINTER, "requests": 2}]), "restart: {restart}");
        run(&mut f);
        let sent = f.keeper.sent();
        assert!(sent.len() == 4 && sent[2..].iter().all(|key| !first.contains(key)), "restart: {restart}: {sent:?}");
        assert_eq!(f.keeper.billed(), 4, "restart: {restart}");
        let charges = charges(&f);
        assert_eq!(charges.len(), 4, "restart: {restart}: {charges:?}");
        for (key, charged) in charges {
            let expected = if first.contains(&key) { Charge::Unresolved } else { Charge::Actual };
            assert_eq!(charged, [expected], "restart: {restart}: {key}");
        }
        assert!(made(&f) == 1 && active(&f).incomplete.is_none(), "restart: {restart}");
        assert_eq!(again(&mut f), json!([]), "restart: {restart}: what it made is there now");
    }
}

/// What is lost with the new key is asked for with it: the replaced one no longer matters.
#[test]
fn a_request_lost_with_the_new_key_is_asked_for_under_its_own() {
    let mut f = both_lost(false, PER_CALL, &MemoryJournal::default());
    new_key(&mut f, OURS);
    let keeper = f.keeper.clone();
    let both = |mode| ["a fox", "an owl"].into_iter().for_each(|prompt| keeper.set(prompt, mode));
    both(Mode::LoseReply);
    failure(&run(&mut f));
    assert_eq!((f.keeper.sent().len(), f.keeper.billed()), (4, 4));
    both(Mode::Answer);
    assert_eq!(again(&mut f), json!([]), "nothing is bought again");
    run(&mut f);
    let sent = f.keeper.sent();
    let (mut second, mut third) = (sent[2..4].to_vec(), sent[4..].to_vec());
    second.sort();
    third.sort();
    assert_eq!((&second, f.keeper.billed()), (&third, 4));
    let mut statuses = statuses(&f);
    statuses.sort_by_key(|status| *status == Charge::Actual);
    assert_eq!(statuses, [Charge::Unresolved, Charge::Unresolved, Charge::Actual, Charge::Actual]);
}

/// A partial result keeps the lost item's key, which the new account doesn't know either.
#[test]
fn a_lost_item_of_a_partial_result_is_bought_under_a_key_of_its_own_after_the_providers_key_was_replaced() {
    for restart in [false, true] {
        let journal = MemoryJournal::default();
        let mut f = fixture();
        f.host.open_journal(Box::new(journal.clone())).unwrap();
        f.keeper.set("an owl", Mode::LoseReply);
        run(&mut f);
        let (_, keys) = missing_owl(&f);
        assert_eq!(keys.len(), 1, "its key is kept");
        f.keeper.set("an owl", Mode::Answer);
        new_key(&mut f, OURS);
        if restart {
            f.host.pump(&mut f.session);
            f.host.shut_down();
            f = restarted(&f, PER_CALL, &journal);
            drive(&mut f);
        }
        assert_eq!(again(&mut f), json!([{"node": PAINTER, "requests": 1}]), "restart {restart}");
        run(&mut f);
        assert!(active(&f).incomplete.is_none(), "restart {restart}");
        let sent = f.keeper.sent();
        assert!(sent.len() == 3 && sent[2] != keys[0], "restart {restart}: {sent:?}");
        let charges = charges(&f);
        assert_eq!((charges.len(), &charges[&keys[0]]), (3, &vec![Charge::Unresolved]), "restart {restart}: {charges:?}");
    }
}

/// A single card, whose request was out when NodeCraft stopped and whose provider's key was replaced after.
#[test]
fn a_request_that_was_out_is_not_sent_to_another_account_by_a_launch() {
    let keeper = Keeper::default();
    let journal = MemoryJournal::default();
    let mut f = fixture_on(&keeper, "a fox");
    f.host.open_journal(Box::new(journal.clone())).unwrap();
    keeper.set("a fox", Mode::LoseReply);
    failure(&run(&mut f));
    // As it is saved while the request is out: nobody was told yet that it ended.
    let mut saved = journal.saved().unwrap();
    saved.submitted[0].ended = false;
    saved.submitted[0].key_replaced = true;
    journal.save(&saved).unwrap();
    keeper.set("a fox", Mode::Answer);
    let mut f = relaunched(&keeper, &journal, PER_CALL);
    let reason = failure(&drive(&mut f));
    assert!(reason.contains("its provider's key was replaced since it was sent") && reason.ends_with("; it may have been charged"), "{reason}");
    assert_eq!((keeper.sent().len(), statuses(&f)), (1, vec![Charge::Unresolved]), "nothing is sent by itself");
    assert!(f.host.possibly_charged().contains(&(C, PAINTER)));
    f.host.install(&mut f.session);
    assert_eq!(again(&mut f), json!([{"node": PAINTER, "requests": 1}]));
    run(&mut f);
    assert_eq!((keeper.billed(), statuses(&f)), (2, vec![Charge::Unresolved, Charge::Actual]));
}

/// A person who found that they were never billed, or were, knows: there is nothing left to warn of.
#[test]
fn a_decided_charge_isnt_warned_of_any_more() {
    let mut f = both_lost(true, PER_CALL, &MemoryJournal::default());
    for left in [1, 0] {
        let page = f.session.dispatch("usage.unresolved", &json!({})).unwrap();
        let charge = &page["charges"][0];
        let decision = json!({"provider": charge["provider"], "key": charge["key"], "token": charge["token"], "outcome": "released"});
        f.session.dispatch("usage.resolve_unresolved", &decision).unwrap();
        let expected = if left == 0 { json!([]) } else { json!([{"node": PAINTER, "requests": left}]) };
        assert_eq!(again(&mut f), expected);
    }
}
