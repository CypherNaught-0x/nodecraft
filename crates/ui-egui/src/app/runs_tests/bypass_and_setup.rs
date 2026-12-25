//! Bypassed cards and Run from here (#1258) where a provider isn't set up (#1261): who is asked for a key,
//! what the question says beside it, and what is asked for once the key is there. The sea's picture goes
//! through an OpenAI edit into a Runway film.
use super::guide::{LOCAL, RUNWAY, SEA, at, set_up, shot, type_key, until};
use super::*;
use crate::app::generate::RunKind;

const EDIT: NodeId = NodeId::from_bytes([86; 16]);
const WINDOW: Vec2 = Vec2::new(1100.0, 760.0);
const LONG: u32 = u32::MAX;

/// Sea → Warmer (OpenAI) → By moonlight (`last`), with a key for `accounts`.
fn film(last: &str, accounts: &[&str], size: Vec2) -> Harness<'static, NodeCraftApp> {
    let (mut h, _) = at(last, accounts, LONG, size);
    let session = &mut h.state_mut().session;
    let values = [("model".into(), Value::Text("openai-images.sunburst".into())), ("prompt".into(), Value::Text("The same, warmer".into()))].into();
    let mut edit = session.kinds().get("generation.image").unwrap().instantiate_instance(EDIT, Default::default(), &values).unwrap();
    edit.title = "Warmer".into();
    edit.pos = nodecraft_graph::Position { x: 345.0, y: 460.0 };
    session.dispatch("node.add", &json!({"canvas": C, "node": edit})).unwrap();
    wire(&mut h, 1, SEA, EDIT);
    if last == RUNWAY {
        wire(&mut h, 2, EDIT, N);
    }
    h.run_steps(8);
    h
}

fn wire(h: &mut Harness<'static, NodeCraftApp>, n: u8, from: NodeId, to: NodeId) {
    let nodes = h.state().session.document().canvases()[&C].nodes().clone();
    let port = nodes[&to].inputs.iter().find(|input| input.port_type.modality == nodecraft_types::Modality::Image).unwrap().name.clone();
    let edge =
        json!({"id": EdgeId::from_bytes([n; 16]), "from": {"node": from, "port": nodes[&from].outputs[0].name}, "to": {"node": to, "port": port}, "order": 0});
    h.state_mut().session.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
}

fn bypass(h: &mut Harness<'static, NodeCraftApp>, on: bool) {
    h.state_mut().session.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [EDIT], "bypassed": on})).unwrap();
    h.run_steps(4);
}

fn ask(h: &mut Harness<'static, NodeCraftApp>, nodes: Vec<NodeId>, kind: RunKind) {
    h.state_mut().run_confirm = None;
    h.state_mut().request_runs(nodes, kind).unwrap();
    until(h, |app| app.run_confirm.is_some());
}

fn count(h: &Harness<'static, NodeCraftApp>, words: &str) -> usize {
    h.query_all_by_label_contains(words).count()
}

fn unsent(h: &Harness<'static, NodeCraftApp>) -> bool {
    h.state().runs.as_ref().unwrap().jobs().is_empty()
}

/// The question names the cards and their models as the cards do, and leaves the bypassed one out: it
/// needs no key either, also when the run starts from it.
#[test]
fn nobody_is_asked_for_the_key_that_only_a_bypassed_card_needs() {
    let mut h = film(RUNWAY, &["bfl", "runway"], WINDOW);
    let named = count(&h, "Runway Gen-4.5");
    bypass(&mut h, true);
    for (nodes, kind) in [
        (vec![EDIT], RunKind::FromHere),
        (vec![SEA, EDIT, N], RunKind::FromHere),
        (vec![N], RunKind::FromHere),
        (vec![N], RunKind::Generate),
        (vec![N], RunKind::Refresh),
        (vec![], RunKind::Changed),
        (vec![], RunKind::Workflow),
        (vec![EDIT, N], RunKind::Continue),
    ] {
        ask(&mut h, nodes.clone(), kind);
        assert_eq!((count(&h, "OpenAI"), count(&h, "API key")), (0, 0), "{kind:?} of {nodes:?}");
        assert!(!h.state().run_confirm.as_ref().unwrap().steps().contains(&EDIT));
        assert!(count(&h, " for 0.60 USD") + count(&h, " for 0.63 USD") > 0, "{kind:?} of {nodes:?}: {:?}", h.state().run_confirm.as_ref().unwrap().told());
        assert_eq!(count(&h, "Runway Gen-4.5"), named + 1, "{kind:?}: by the name on its card");
        assert_eq!(count(&h, RUNWAY), 0);
    }
    // Without a host that runs anything the question goes by the settings alone.
    let app = h.state_mut();
    (app.runs, app.key_accounts, app.run_confirm) = (None, Default::default(), None);
    app.request_runs(vec![EDIT], RunKind::FromHere).unwrap();
    h.run_steps(4);
    assert_eq!((count(&h, "Runway needs an API key before this can run"), count(&h, "OpenAI")), (1, 0));
}

/// More cards than a question lists are counted: the ones that run, not the ones that were chosen.
#[test]
fn a_long_run_from_here_counts_the_cards_that_run() {
    let mut h = film(RUNWAY, &["bfl", "runway"], WINDOW);
    bypass(&mut h, true);
    let mut chosen = vec![SEA, EDIT, N];
    for n in 110..115 {
        let id = NodeId::from_bytes([n; 16]);
        let values = [("model".into(), Value::Text(super::guide::FLUX.into())), ("prompt".into(), Value::Text("A dune".into()))].into();
        let session = &mut h.state_mut().session;
        let node = session.kinds().get("generation.image").unwrap().instantiate_instance(id, Default::default(), &values).unwrap();
        session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
        chosen.push(id);
    }
    ask(&mut h, chosen, RunKind::FromHere);
    h.get_by_label("7 cards");
    assert_eq!(count(&h, "Runs 7 cards: "), 1);
}

/// The run that waits for a key is the same run once it is there, on the canvas as it is then.
#[test]
fn a_run_from_here_that_waited_for_a_key_goes_past_a_card_that_was_bypassed_meanwhile() {
    let mut h = film(RUNWAY, &["bfl"], WINDOW);
    ask(&mut h, vec![EDIT], RunKind::FromHere);
    assert_eq!((count(&h, "OpenAI needs an API key before this can run"), count(&h, "Runway needs one too.")), (1, 1));
    let told = h.state().run_confirm.as_ref().unwrap().told();
    assert_eq!(count(&h, "in the way"), 0, "there is nothing else: {told:?}");
    set_up(&mut h, "Add a key for OpenAI");
    assert_eq!(count(&h, "The run from “Warmer” waits for this key."), 1);
    bypass(&mut h, true);
    type_key(&mut h);
    until(&mut h, |app| app.keys.typed_account() == "runway");
    assert!(h.state().run_confirm.is_none() && h.state().keys.open);
    assert_eq!(count(&h, "The run from “Warmer” waits for this key."), 1);
    type_key(&mut h);
    until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_role_and_label(Role::Button, "Run from here for 0.60 USD");
    h.get_by_label("Runs 1 card: By moonlight.");
    assert!(unsent(&h), "saving a key starts nothing");

    // Switched back while a run waits, the card is in it again, with the key that it needs.
    let mut h = film(RUNWAY, &["bfl"], WINDOW);
    bypass(&mut h, true);
    ask(&mut h, vec![EDIT, N], RunKind::FromHere);
    assert_eq!((count(&h, "Runway needs an API key before this can run"), count(&h, "OpenAI")), (1, 0));
    set_up(&mut h, "Add a key for Runway");
    assert_eq!(count(&h, "The run from 2 cards waits for this key."), 1);
    bypass(&mut h, false);
    type_key(&mut h);
    until(&mut h, |app| app.keys.typed_account() == "openai");
    type_key(&mut h);
    until(&mut h, |app| app.run_confirm.is_some());
    h.get_by_label("Runs 2 cards: Warmer, By moonlight.");
    assert!(unsent(&h));
}

/// Going on after a failure keeps the cards between, and leaves out one that was bypassed while it waited.
#[test]
fn a_run_that_goes_on_keeps_its_cards_between_while_it_waits_for_a_key() {
    for bypassed in [false, true] {
        let mut h = film(RUNWAY, &["bfl", "openai"], WINDOW);
        ask(&mut h, vec![EDIT, N], RunKind::Continue);
        assert_eq!(count(&h, "Runway needs an API key before this can run"), 1);
        set_up(&mut h, "Add a key for Runway");
        if bypassed {
            bypass(&mut h, true);
        }
        type_key(&mut h);
        until(&mut h, |app| app.run_confirm.is_some());
        let runs = h.state().run_confirm.as_ref().unwrap().steps().to_vec();
        assert_eq!(runs, if bypassed { vec![N] } else { vec![EDIT, N] });
        assert!(count(&h, crate::app::generate::CONTINUE) > 0 && unsent(&h));
    }
}

/// What a person has to do is all said, once each: the key with the way there, the rest by the names of
/// the cards, and nothing of a provider that isn't chosen.
#[test]
fn a_missing_key_and_a_missing_result_are_both_told_and_neither_twice() {
    let needs = "“By moonlight” needs a result from “Warmer”, which has none. Run “Warmer” first.";
    for kind in [RunKind::FromHere, RunKind::Generate] {
        let mut h = film(RUNWAY, &["bfl"], WINDOW);
        ask(&mut h, vec![N], kind);
        assert_eq!((count(&h, "Runway needs an API key before this can run"), count(&h, "OpenAI")), (1, 0), "{kind:?}");
        assert_eq!((count(&h, "This is in the way as well:"), count(&h, needs)), (1, 1), "{kind:?}");
        assert_eq!((count(&h, "provider endpoint"), count(&h, "This run can't start:")), (0, 0), "{kind:?}");
        // The canvas moves on under the question: what was wrong with it may be put right.
        bypass(&mut h, true);
        assert_eq!((count(&h, "Runway needs an API key before this can run"), count(&h, needs), count(&h, "in the way")), (1, 0, 0), "{kind:?}");
        bypass(&mut h, false);
        set_up(&mut h, "Add a key for Runway");
        type_key(&mut h);
        until(&mut h, |app| app.run_confirm.is_some());
        assert_eq!((count(&h, "This run can't start:"), count(&h, needs)), (1, 1), "{kind:?}");
        assert_eq!((count(&h, "API key"), count(&h, "provider endpoint"), count(&h, "in the way")), (0, 0, 0), "{kind:?}");
        assert!(count(&h, " for 0.60 USD") == 0 && unsent(&h));
    }
}

/// A missing key is one thing to do, for one card or for more than a quote lists.
#[test]
fn a_key_that_many_cards_lack_is_told_once() {
    let mut h = film(RUNWAY, &[], WINDOW);
    let mut chosen = vec![SEA];
    let mut changes = Vec::new();
    for n in 0..120u8 {
        let id = NodeId::from_bytes([n, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]);
        let values = [("model".into(), Value::Text(super::guide::FLUX.into())), ("prompt".into(), Value::Text("A dune".into()))].into();
        changes.push(h.state().session.kinds().get("generation.image").unwrap().instantiate_instance(id, Default::default(), &values).unwrap());
        chosen.push(id);
    }
    for node in changes {
        h.state_mut().session.dispatch("node.add", &json!({"canvas": C, "node": node})).unwrap();
    }
    for kind in [RunKind::Generate, RunKind::FromHere] {
        ask(&mut h, chosen.clone(), kind);
        assert_eq!(count(&h, "Black Forest Labs needs an API key before this can run"), 1, "{kind:?}");
        assert_eq!((count(&h, "in the way"), count(&h, "blockers")), (0, 0), "{kind:?}: {:?}", h.state().run_confirm.as_ref().unwrap().told());
    }
    // What else is wrong is still said, although it is the last card's.
    chosen.push(N);
    ask(&mut h, chosen, RunKind::Generate);
    assert_eq!((count(&h, "in the way"), count(&h, "blockers")), (1, 0));
    assert_eq!(count(&h, "“By moonlight” needs a result from “Warmer”, which has none. Run “Warmer” first."), 1);
}

/// With every paid card bypassed the rest is free, and says so; the bypassed card says that it isn't run.
#[test]
fn a_run_whose_only_paid_card_is_bypassed_is_free() {
    let mut h = film(LOCAL, &["bfl"], WINDOW);
    let dir = tempfile::tempdir().unwrap();
    let mut store = nodecraft_engine::settings::open(nodecraft_engine::settings::Location::Dir(dir.path().to_path_buf())).0;
    store.update(|settings| {
        settings.providers = nodecraft_engine::settings::ProviderSettings::with_comfyui(nodecraft_engine::provider_guide::LOCAL_COMFY, "test");
        settings.runs = nodecraft_engine::settings::RunSettings { start_without_asking: true, at_most_usd_cents: 0 };
    });
    h.state_mut().start_at_once.settings = store.get().runs.clone();
    h.state_mut().store = Some(store);
    let bar = |h: &mut Harness<'static, NodeCraftApp>| {
        until(h, |app| app.prices.settled());
        h.state().prices.changed().price().map(str::to_owned)
    };
    assert_ne!(bar(&mut h).as_deref(), Some("Free"));
    bypass(&mut h, true);
    assert_eq!(bar(&mut h).as_deref(), Some("Free"));
    h.state_mut().selection.only(EDIT);
    h.run_steps(8);
    let off: Vec<_> = h.get_all_by_role_and_label(Role::Button, "Generate").filter(|key| key.accesskit_node().is_disabled()).collect();
    assert_eq!(off.iter().map(|key| key.accesskit_node().value()).collect::<Vec<_>>(), [Some("Not run".to_owned())]);
    ask(&mut h, vec![EDIT, N], RunKind::FromHere);
    h.get_by_label("Runs 1 card: By moonlight.");
    assert!(count(&h, "Free") > 0 && count(&h, "0.00 USD") == 0);
    h.get_by_role_and_label(Role::Button, "Run from here now");
    // Only free runs start at the press here, and Run changed is one now.
    h.state_mut().run_confirm = None;
    h.state_mut().press_run(Vec::new(), RunKind::Changed).unwrap();
    until(&mut h, |app| app.run_confirm.is_some() || !app.runs.as_ref().unwrap().jobs().is_empty());
    assert!(h.state().run_confirm.is_none(), "{:?}", h.state().start_at_once.asks);
    assert_eq!(h.state().runs.as_ref().unwrap().jobs().iter().map(|job| (job.node, job.priced)).collect::<Vec<_>>(), [(N, false)]);
}

#[test]
#[ignore = "pictures to look at; NODECRAFT_SHOTS names the folder"]
fn pictures_of_run_from_here_without_a_key() {
    for (size, small) in [(WINDOW, ""), (super::guide::SMALL, "-small")] {
        let mut h = film(RUNWAY, &["bfl"], size);
        ask(&mut h, vec![N], RunKind::FromHere);
        shot(&mut h, &format!("run-from-here-without-key{small}"));
        bypass(&mut h, true);
        ask(&mut h, vec![EDIT], RunKind::FromHere);
        set_up(&mut h, "Add a key for Runway");
        type_key(&mut h);
        until(&mut h, |app| app.run_confirm.is_some());
        shot(&mut h, &format!("run-from-here-asked-again{small}"));
    }
}
