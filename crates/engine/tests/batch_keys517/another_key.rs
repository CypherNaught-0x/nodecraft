//! A card whose request may have been billed is switched to another of its provider's keys (#1272): the job is
//! at the account it was sent to, so the other one buys it anew, and says so first.
use super::*;
use nodecraft_types::ProviderInstanceId;

/// The painter runs on the named key of `account` from here on; the main one is still set up.
fn pick_key(f: &mut Fixture, account: u32) {
    let main = f.keeper.with_key_of(0);
    f.keeper = f.keeper.with_key_of(account);
    let mut routing = ProviderRouting::new();
    routing.bind(main.binding()).unwrap();
    let adapter: Arc<dyn Provider> = Arc::new(f.keeper.clone());
    let made = Made::new(Arc::clone(&adapter), Some(KeyMark::numbered(account)));
    let named = RegisteredProvider::named(adapter, ProviderInstanceId::from_bytes([7; 16])).unwrap().with_keys(Keyed::new(made));
    let binding = routing.bind(named).unwrap();
    routing.select(PAINTER, "mock", binding.target()).unwrap();
    f.session.set_provider_routing(routing).unwrap();
    f.binding = binding;
}

fn quote(f: &mut Fixture) -> (serde_json::Value, serde_json::Value) {
    let quote = f.session.dispatch("run.quote", &json!({"canvas": C, "mode": "selected", "nodes": [PAINTER]})).unwrap();
    (quote["may_pay_again"].clone(), quote["asked_again"].clone())
}

#[test]
fn a_card_whose_reply_was_lost_is_bought_again_on_another_key_with_a_warning() {
    // One whose reply was lost, and one the provider took but that couldn't be followed.
    for mode in [Mode::LoseReply, Mode::LockedOut] {
        let keeper = Keeper::default();
        let mut f = fixture_on(&keeper, "a fox");
        keeper.set("a fox", mode);
        failure(&run(&mut f));
        keeper.set("a fox", Mode::Answer);
        f.host.pump(&mut f.session);
        assert_eq!(quote(&mut f), (json!([]), json!([PAINTER])), "{mode:?}: on its own key it is only asked for");
        pick_key(&mut f, 1);
        assert_eq!(quote(&mut f), (json!([{"node": PAINTER, "requests": 1}]), json!([])), "{mode:?}");
        run(&mut f);
        let sent = keeper.sent();
        assert!(matches!(sent.as_slice(), [first, again] if first != again), "{mode:?}: {sent:?}");
        assert_eq!((keeper.billed(), made(&f)), (2, 1), "{mode:?}");
    }
}

#[test]
fn a_batch_items_key_isnt_used_at_another_account() {
    for pricing in [PER_CALL, r#"type = "by_usage", currency = "USD""#] {
        let mut f = fixture_of(catalog(pricing));
        f.keeper.set("an owl", Mode::LoseReply);
        run(&mut f);
        f.keeper.set("an owl", Mode::Answer);
        f.host.pump(&mut f.session);
        let (_, keys) = missing_owl(&f);
        pick_key(&mut f, 1);
        assert_eq!(quote(&mut f), (json!([{"node": PAINTER, "requests": 1}]), json!([])), "{pricing}");
        run(&mut f);
        assert!(active(&f).incomplete.is_none(), "{pricing}");
        let sent = f.keeper.sent();
        assert!(sent.len() == 3 && !keys.contains(&sent[2]), "{pricing}: only the owl, under a key of its own: {sent:?}");
        assert_eq!(f.keeper.billed(), 3, "{pricing}");
    }
}
