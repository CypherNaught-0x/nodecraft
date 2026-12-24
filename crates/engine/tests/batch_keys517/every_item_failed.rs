//! A batch none of whose items came back has no result to keep anything in (#1264). Where the provider
//! answers a key it knows with the job it has, the next run asks under the old keys, after a restart too.
//! Where it doesn't, the next run buys them again, and says so before anything is sent.
use super::*;
use nodecraft_engine::run_journal::MemoryJournal;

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

/// The old keys mean something only to the account they were sent to, and the new key may be another's
/// (#1264). Nobody else's key changes that.
#[test]
fn after_the_providers_key_was_replaced_the_next_run_says_that_it_may_buy_them_again() {
    for restart in [false, true] {
        let journal = MemoryJournal::default();
        let mut f = both_lost(false, PER_CALL, &journal);
        if restart {
            f.host.shut_down();
            f = restarted(&f, PER_CALL, &journal);
        }
        let theirs = ["openai".to_owned()];
        f.host.keys_replaced(&mut f.session, Some(&theirs));
        assert_eq!(again(&mut f), json!([]));
        let ours = ["mock".to_owned()];
        f.host.keys_replaced(&mut f.session, Some(&ours));
        assert_eq!(again(&mut f), json!([{"node": PAINTER, "requests": 2}]), "restart {restart}");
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
