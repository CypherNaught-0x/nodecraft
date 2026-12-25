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

/// How often each request in the usage log is charged, and how.
fn charges(f: &Fixture) -> BTreeMap<String, Vec<Charge>> {
    let mut charges: BTreeMap<String, Vec<Charge>> = BTreeMap::new();
    for entry in f.budget.log.lock().unwrap().entries() {
        charges.entry(entry.idempotency_key.clone()).or_default().push(entry.status);
    }
    charges
}

/// How many charges the person can still decide, as Spending counts them.
fn undecided(f: &mut Fixture) -> serde_json::Value {
    f.session.dispatch("usage.unresolved", &json!({})).unwrap()["total"].clone()
}

/// That the two requests of [`both_lost`] were bought anew, `first` being their keys: four jobs at the
/// provider, each with one charge, of which the first two are open.
fn bought_anew(f: &mut Fixture, first: &[String], case: &str) {
    let sent = f.keeper.sent();
    assert!(sent.len() == 4 && sent[2..].iter().all(|key| !first.contains(key)), "{case}: {sent:?}");
    assert_eq!((f.keeper.billed(), undecided(f)), (4, json!(2)), "{case}");
    let charges = charges(f);
    assert_eq!(charges.len(), 4, "{case}: {charges:?}");
    for (key, charged) in charges {
        let expected = if first.contains(&key) { Charge::Unresolved } else { Charge::Actual };
        assert_eq!(charged, [expected], "{case}: {key}");
    }
    assert!(made(f) == 1 && active(f).incomplete.is_none(), "{case}");
    assert_eq!(again(f), json!([]), "{case}: what it made is there now");
}

/// The old keys mean something only to the account they were sent to, and the new key may be another's
/// (#1264). So the next run doesn't ask under them: it buys each again under a key and a charge of its own,
/// and what the first one may have cost stays open. It doesn't matter when the key was changed, nor whether
/// anybody here saw that.
#[test]
fn after_the_providers_key_was_replaced_the_next_run_buys_them_again_with_charges_of_their_own() {
    for case in ["no restart", "restart, then the new key", "the new key, then a restart", "another key at the next start"] {
        let journal = MemoryJournal::default();
        let mut f = both_lost(false, PER_CALL, &journal);
        let first = f.keeper.sent();
        if case == "restart, then the new key" {
            f.host.shut_down();
            f = restarted(&f, PER_CALL, &journal);
        }
        assert_eq!((again(&mut f), undecided(&mut f)), (json!([]), json!(2)), "{case}: with the key they were sent with");
        if case == "another key at the next start" {
            f.keeper = f.keeper.with_key_of(1);
        } else {
            use_key(&mut f, 1);
        }
        if ["the new key, then a restart", "another key at the next start"].contains(&case) {
            f.host.pump(&mut f.session);
            f.host.shut_down();
            f = restarted(&f, PER_CALL, &journal);
            let told = drive(&mut f);
            assert!(told.is_empty(), "{case}: how they ended was told before: {told:?}");
            assert_eq!(f.keeper.sent().len(), 2, "{case}: nothing is sent by itself");
        }
        assert_eq!((again(&mut f), undecided(&mut f)), (json!([{"node": PAINTER, "requests": 2}]), json!(2)), "{case}");
        run(&mut f);
        bought_anew(&mut f, &first, case);
    }
}

/// A key that is saved again unchanged isn't another one, and one that is put back is the first again: its
/// account has the requests, whatever was in use between.
#[test]
fn the_key_they_were_sent_with_asks_for_them_again_however_often_it_was_saved() {
    for (keys, restart) in [(&[0][..], false), (&[0], true), (&[1, 0], false), (&[1, 0], true), (&[1, 2, 0], true)] {
        let case = format!("{keys:?}, restart {restart}");
        let journal = MemoryJournal::default();
        let mut f = both_lost(false, PER_CALL, &journal);
        for account in keys {
            if restart {
                f.host.shut_down();
                f.keeper = f.keeper.with_key_of(*account);
                f = restarted(&f, PER_CALL, &journal);
                let told = drive(&mut f);
                assert!(told.is_empty(), "{case}: {told:?}");
            } else {
                use_key(&mut f, *account);
            }
            let expected = if *account == 0 { json!([]) } else { json!([{"node": PAINTER, "requests": 2}]) };
            assert_eq!((again(&mut f), undecided(&mut f)), (expected, json!(2)), "{case}, with {account}");
        }
        run(&mut f);
        let sent = f.keeper.sent();
        let (mut first, mut second) = (sent[..2].to_vec(), sent[2..].to_vec());
        first.sort();
        second.sort();
        assert_eq!((&first, f.keeper.billed(), undecided(&mut f)), (&second, 2, json!(0)), "{case}");
        assert_eq!(statuses(&f), [Charge::Actual, Charge::Actual], "{case}");
    }
}

/// NodeCraft didn't save with which key a request went out before it kept marks: nobody knows whether it is
/// the one in use, so a person is asked, and told that.
#[test]
fn requests_saved_without_the_mark_of_a_key_are_bought_again_after_a_question_that_says_so() {
    for account in [0, 1] {
        let case = format!("key {account}");
        let journal = MemoryJournal::default();
        let mut f = both_lost(false, PER_CALL, &journal);
        let first = f.keeper.sent();
        f.host.shut_down();
        let mut saved = journal.saved().unwrap();
        saved.submitted.iter_mut().for_each(|entry| entry.sent_with = None);
        let text = serde_json::to_string(&saved).unwrap();
        assert!(!text.contains("sent_with") && !text.contains("elsewhere"), "as an earlier version saved it: {text}");
        journal.save(&serde_json::from_str(&text).unwrap()).unwrap();
        f.keeper = f.keeper.with_key_of(account);
        f = restarted(&f, PER_CALL, &journal);
        let told = drive(&mut f);
        assert!(told.is_empty() && f.keeper.sent().len() == 2, "{case}: {told:?}");
        assert_eq!((again(&mut f), undecided(&mut f)), (json!([{"node": PAINTER, "requests": 2, "account_unknown": 2}]), json!(2)), "{case}");
        run(&mut f);
        bought_anew(&mut f, &first, &case);
    }
}

/// What is lost with the new key is asked for with it: the replaced one no longer matters.
#[test]
fn a_request_lost_with_the_new_key_is_asked_for_under_its_own() {
    let mut f = both_lost(false, PER_CALL, &MemoryJournal::default());
    use_key(&mut f, 1);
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
        use_key(&mut f, 1);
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

/// A single card, whose request was out when NodeCraft stopped, and whose provider has another key at the next
/// start, or one nobody can compare. Nobody was told yet that it ended.
#[test]
fn a_request_that_was_out_is_not_sent_to_another_account_by_a_launch() {
    for unknown in [false, true] {
        let keeper = Keeper::default();
        let journal = MemoryJournal::default();
        let mut f = fixture_on(&keeper, "a fox");
        f.host.open_journal(Box::new(journal.clone())).unwrap();
        keeper.set("a fox", Mode::LoseReply);
        failure(&run(&mut f));
        // As it is saved while the request is out.
        let mut saved = journal.saved().unwrap();
        saved.submitted[0].ended = false;
        if unknown {
            saved.submitted[0].sent_with = None;
        }
        journal.save(&saved).unwrap();
        keeper.set("a fox", Mode::Answer);
        let mut f = relaunched(&keeper.with_key_of(1), &journal, PER_CALL);
        let reason = failure(&drive(&mut f));
        let why = if unknown {
            "NodeCraft can't tell whether it was sent from the account whose key is in use now"
        } else {
            "its provider's key or address was changed since it was sent"
        };
        assert!(reason.contains(why) && reason.ends_with("; it may have been charged"), "{reason}");
        assert_eq!((keeper.sent().len(), statuses(&f)), (1, vec![Charge::Unresolved]), "nothing is sent by itself");
        assert!(f.host.possibly_charged().contains(&(C, PAINTER)));
        f.host.install(&mut f.session);
        let expected = if unknown { json!([{"node": PAINTER, "requests": 1, "account_unknown": 1}]) } else { json!([{"node": PAINTER, "requests": 1}]) };
        assert_eq!((again(&mut f), undecided(&mut f)), (expected, json!(1)));
        run(&mut f);
        assert_eq!((keeper.billed(), statuses(&f)), (2, vec![Charge::Unresolved, Charge::Actual]));
        assert_eq!(undecided(&mut f), json!(1));
    }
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

/// The usage log has the owl's charge open, but what was sent for it isn't kept, as after an earlier version or
/// without the recovery file. Nobody knows which key it was sent with, so it is bought again, and said before.
#[test]
fn an_item_whose_request_isnt_kept_any_more_is_bought_again_with_a_warning() {
    let mut f = fixture();
    f.keeper.set("an owl", Mode::LoseReply);
    run(&mut f);
    let (_, keys) = missing_owl(&f);
    let usage = f.budget.log.lock().unwrap().clone();
    let mut f = fixture_with(&f.keeper.after_a_quit(), f.session.document().clone(), usage, catalog(PER_CALL), 1);
    f.host.install(&mut f.session);
    f.keeper.set("an owl", Mode::Answer);
    assert_eq!(again(&mut f), json!([{"node": PAINTER, "requests": 1}]));
    assert_eq!(f.keeper.billed(), 2, "nothing was sent yet");
    run(&mut f);
    assert!(active(&f).incomplete.is_none());
    let sent = f.keeper.sent();
    assert_eq!((sent.len(), f.keeper.billed()), (3, 3), "only the owl");
    assert_ne!(sent.last(), keys.first());
    let open = statuses(&f).iter().filter(|status| **status == Charge::Unresolved).count();
    assert_eq!((statuses(&f).len(), open), (3, 1), "each possible charge once");
}
