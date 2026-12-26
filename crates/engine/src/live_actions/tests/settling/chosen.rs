//! A result a person chose on a card that recomputes by itself stays until the card reads something
//! else (#1285).
use super::*;
use nodecraft_exec::chosen::{CHOSEN_CONFIG, entry};
use nodecraft_exec::planner::{Planned, RunMode, plan};
use nodecraft_nodes::element;
use nodecraft_types::GenerationId;

fn canvas(s: &Session) -> &Canvas {
    s.document().canvases().get(&CANVAS).unwrap()
}

fn active(s: &Session, id: NodeId) -> GenerationId {
    node(s, id).active.unwrap()
}

fn choose(s: &mut Session, id: NodeId, generation: GenerationId) {
    s.dispatch("history.select", &json!({"canvas": CANVAS, "id": id, "generation": generation})).unwrap();
}

fn remembers(s: &Session, id: NodeId) -> bool {
    node(s, id).config.contains_key(CHOSEN_CONFIG)
}

/// The cards a run of `asked` with what it needs would run.
fn planned(s: &Session, asked: NodeId) -> Vec<NodeId> {
    let stale = nodecraft_exec::staleness::stale(canvas(s), s.kinds()).unwrap();
    match plan(canvas(s), s.kinds(), &RunMode::WithUpstream, &[asked].into(), &stale).unwrap() {
        Planned::Ready(plan) => plan.steps.iter().map(|step| step.node).collect(),
        Planned::Blocked(blockers) => panic!("{blockers:?}"),
    }
}

/// The project saved and opened again.
fn reopened(s: &Session) -> Session {
    let saved = nodecraft_format::Snapshot { project: s.document().clone(), assets: s.assets().clone(), epoch: 0 };
    let opened = nodecraft_format::decode(&nodecraft_format::encode(&saved).unwrap()).unwrap();
    Session::with_registries(opened.project, crate::commands::Registry::builtins().unwrap(), kinds()).unwrap()
}

/// Words → FIRST (swaps "a " for "x ") → SECOND (joins) and a model card. FIRST has a result for "a cat"
/// and then one for "a dog", which the words say now.
fn two_results() -> (Session, [GenerationId; 2]) {
    let mut s = empty();
    create(&mut s, WORDS, "source.text");
    set(&mut s, WORDS, "text", &text("a cat"));
    replace(&mut s, FIRST, (WORDS, "out"));
    create(&mut s, SECOND, "text.concat");
    wire(&mut s, (FIRST, "out"), (SECOND, "texts"));
    create(&mut s, HEAD, MODEL);
    wire(&mut s, (FIRST, "out"), (HEAD, "text"));
    rest(&mut s);
    let cat = active(&s, FIRST);
    set(&mut s, WORDS, "text", &text("a dog"));
    rest(&mut s);
    let dog = active(&s, FIRST);
    assert_ne!(cat, dog);
    (s, [cat, dog])
}

#[test]
fn an_older_result_stays_and_feeds_what_follows() {
    for by in ["history.select", "history.previous"] {
        let (mut s, [cat, _]) = two_results();
        ran(&mut s, HEAD, vec![text("about a dog")]);
        if by == "history.select" {
            choose(&mut s, FIRST, cat);
        } else {
            s.dispatch(by, &json!({"canvas": CANVAS, "id": FIRST})).unwrap();
        }
        assert!(!marked_stale(&s, FIRST), "{by}");
        rest(&mut s);
        assert_eq!((active(&s, FIRST), node(&s, FIRST).history.len()), (cat, 2), "{by}");
        assert_eq!(outputs(&s, SECOND), vec![text("x cat")], "the live card after it reads what was chosen");
        assert!(!marked_stale(&s, SECOND));
        // The model card says that it was made from another one, and a run leaves the chosen one (that a run
        // of a paid card does is tested with `run.quote`).
        assert!(marked_stale(&s, HEAD));
        assert_eq!(planned(&s, SECOND), [SECOND]);
        assert_eq!(s.dispatch("run.reuse", &json!({"canvas": CANVAS})).unwrap(), json!({"reused": []}));
        assert_eq!(s.dispatch("run.reuse", &json!({"canvas": CANVAS, "nodes": [FIRST, HEAD]})).unwrap(), json!({"reused": []}));
        assert_eq!(active(&s, FIRST), cat);
    }
}

#[test]
fn a_choice_is_kept_in_the_file_and_by_undo_and_redo() {
    let (mut s, [cat, dog]) = two_results();
    choose(&mut s, FIRST, cat);
    rest(&mut s);
    let mut again = reopened(&s);
    assert_eq!(rest(&mut again), 0, "nothing to do after opening it");
    assert_eq!(active(&again, FIRST), cat);
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!((active(&s, FIRST), remembers(&s, FIRST)), (dog, false), "one step takes the choice back");
    assert_eq!(outputs(&s, SECOND), vec![text("x dog")]);
    s.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(rest(&mut s), 0);
    assert_eq!((active(&s, FIRST), outputs(&s, SECOND)), (cat, vec![text("x cat")]));
}

#[test]
fn a_change_of_what_it_reads_ends_the_choice() {
    let (mut s, [cat, dog]) = two_results();
    choose(&mut s, FIRST, cat);
    rest(&mut s);
    set(&mut s, WORDS, "text", &text("a hen"));
    assert!(marked_stale(&s, FIRST));
    rest(&mut s);
    assert_eq!(outputs(&s, FIRST), vec![text("x hen")]);
    // Back at what it was chosen for, it isn't chosen any more: nobody chose since.
    set(&mut s, WORDS, "text", &text("a dog"));
    rest(&mut s);
    assert_eq!(active(&s, FIRST), dog);
    // Its own setting ends it too.
    choose(&mut s, FIRST, cat);
    set(&mut s, FIRST, "replacement", &text("y "));
    rest(&mut s);
    assert_eq!(outputs(&s, FIRST), vec![text("y dog")]);
}

/// The words go back and forth over what the chosen result was made from: it is the right one there, and
/// that ends the choice.
#[test]
fn going_back_and_forth_selects_the_result_that_matches() {
    let (mut s, [cat, dog]) = two_results();
    let word = |s: &mut Session, word: &str| {
        set(s, WORDS, "text", &text(word));
        rest(s);
        active(s, FIRST)
    };
    for _ in 0..2 {
        assert_eq!([word(&mut s, "a cat"), word(&mut s, "a dog")], [cat, dog], "nothing chosen");
    }
    choose(&mut s, FIRST, cat);
    rest(&mut s);
    for _ in 0..2 {
        assert_eq!([word(&mut s, "a cat"), word(&mut s, "a dog")], [cat, dog], "chosen before");
    }
    assert!(!remembers(&s, FIRST));
    assert_eq!(node(&s, FIRST).history.len(), 2, "nothing was made again");
}

#[test]
fn choosing_the_current_result_or_refreshing_the_card_alone_ends_it() {
    let (mut s, [cat, dog]) = two_results();
    choose(&mut s, FIRST, cat);
    assert!(remembers(&s, FIRST));
    s.dispatch("history.next", &json!({"canvas": CANVAS, "id": FIRST})).unwrap();
    assert_eq!((active(&s, FIRST), remembers(&s, FIRST)), (dog, false));
    choose(&mut s, FIRST, cat);
    assert_eq!(s.dispatch("run.reuse", &json!({"canvas": CANVAS, "nodes": [FIRST]})).unwrap(), json!({"reused": [FIRST]}));
    assert_eq!((active(&s, FIRST), remembers(&s, FIRST)), (dog, false));
    // Deleted or cleared, nothing of it is left.
    choose(&mut s, FIRST, cat);
    s.dispatch("history.delete", &json!({"canvas": CANVAS, "id": FIRST, "generation": cat})).unwrap();
    assert_eq!((active(&s, FIRST), remembers(&s, FIRST)), (dog, false));
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(remembers(&s, FIRST) && !marked_stale(&s, FIRST));
    s.dispatch("history.clear", &json!({"canvas": CANVAS, "id": FIRST})).unwrap();
    assert!(!remembers(&s, FIRST));
}

/// What waits for a run before a card doesn't change what was chosen on it, and goes no further.
#[test]
fn a_model_card_out_of_date_before_it_leaves_a_choice_alone() {
    let mut s = empty();
    create(&mut s, WORDS, "source.text");
    set(&mut s, WORDS, "text", &text("one"));
    create(&mut s, HEAD, MODEL);
    wire(&mut s, (WORDS, "out"), (HEAD, "text"));
    replace(&mut s, FIRST, (HEAD, "out"));
    replace(&mut s, SECOND, (FIRST, "out"));
    ran(&mut s, HEAD, vec![text("a cat")]);
    rest(&mut s);
    let cat = active(&s, FIRST);
    ran(&mut s, HEAD, vec![text("a dog")]);
    rest(&mut s);
    choose(&mut s, FIRST, cat);
    rest(&mut s);
    set(&mut s, WORDS, "text", &text("two"));
    assert_eq!(rest(&mut s), 0);
    assert_eq!(active(&s, FIRST), cat);
    assert_eq!([HEAD, FIRST, SECOND].map(|id| marked_stale(&s, id)), [true, false, false]);
    assert_eq!(planned(&s, SECOND), [SECOND], "neither the model card nor the chosen one runs");
    // The model card's new result is another input.
    ran(&mut s, HEAD, vec![text("a hen")]);
    rest(&mut s);
    assert_eq!(outputs(&s, FIRST), vec![text("x hen")]);
}

/// A local card before it whose setting changed is made again for nothing, so what was chosen after it is about
/// to go: until then it says so, and a run makes the whole chain (#1285).
#[test]
fn a_local_card_out_of_date_before_it_goes_past_a_choice() {
    let (mut s, _) = two_results();
    let third = NodeId::from_bytes([76; 16]);
    create(&mut s, third, "text.concat");
    wire(&mut s, (FIRST, "out"), (third, "texts"));
    wire(&mut s, (SECOND, "out"), (third, "texts"));
    let dog = active(&s, SECOND);
    set(&mut s, WORDS, "text", &text("a hen"));
    rest(&mut s);
    choose(&mut s, SECOND, dog);
    rest(&mut s);
    let made = |s: &Session| -> Vec<String> { node(s, third).history.iter().map(|made| format!("{:?}", made.outputs)).collect() };
    let before = made(&s);
    // The same comes of it: the choice stays, and the card that reads both isn't made in between.
    set(&mut s, FIRST, "find", &text("a"));
    set(&mut s, FIRST, "replacement", &text("x"));
    assert_eq!([FIRST, SECOND, third].map(|id| marked_stale(&s, id)), [true; 3]);
    assert_eq!(planned(&s, third), [FIRST, SECOND, third]);
    rest(&mut s);
    assert_eq!((active(&s, SECOND), made(&s)), (dog, before.clone()));
    assert_eq!([FIRST, SECOND, third].map(|id| marked_stale(&s, id)), [false; 3]);
    // Something else does: the choice ends, and nothing was made from the new and the old together.
    set(&mut s, FIRST, "replacement", &text("y"));
    rest(&mut s);
    assert_eq!(outputs(&s, SECOND), vec![text("y hen")]);
    let after = made(&s);
    assert_eq!(after.len(), before.len() + 1, "{after:?}");
    assert_eq!(after.last().unwrap().matches("y hen").count(), 2, "{after:?}");
}

/// A result that lacks an item can't be read by the cards after it, so it is recomputed as before.
#[test]
fn a_partial_result_is_not_kept() {
    let mut s = empty();
    let sources = [90, 91].map(|n| NodeId::from_bytes([n; 16]));
    let picture = |s: &mut Session, id: NodeId, bytes: &[u8]| {
        let hash = s.import_asset(bytes).unwrap();
        set(s, id, "asset", &Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() }));
    };
    let config = [("modality".to_owned(), text("image"))].into();
    let batch = s.kinds().get(nodecraft_nodes::batch::ID).unwrap().instantiate_instance(BATCH, config, &Default::default()).unwrap();
    s.dispatch("node.add", &json!({"canvas": CANVAS, "node": batch})).unwrap();
    for id in sources {
        create(&mut s, id, "source.image");
        wire(&mut s, (id, "out"), (BATCH, "in"));
    }
    picture(&mut s, sources[0], &png(16, 12));
    picture(&mut s, sources[1], b"not a picture");
    create(&mut s, FIRST, "image.flip");
    wire(&mut s, (BATCH, "item"), (FIRST, "image"));
    rest(&mut s);
    let partial = active(&s, FIRST);
    assert!(node(&s, FIRST).history.iter().any(|made| made.id == partial && made.is_partial()));
    picture(&mut s, sources[1], &png(8, 6));
    rest(&mut s);
    let whole = active(&s, FIRST);
    choose(&mut s, FIRST, partial);
    assert!(!remembers(&s, FIRST) && marked_stale(&s, FIRST));
    rest(&mut s);
    assert_eq!(active(&s, FIRST), whole);
}

/// An older result of a model card is out of date as ever, and stays without a run.
#[test]
fn a_model_card_keeps_saying_it_is_out_of_date() {
    let (mut s, _) = two_results();
    ran(&mut s, HEAD, vec![text("about a dog")]);
    let first = active(&s, HEAD);
    set(&mut s, WORDS, "text", &text("a hen"));
    rest(&mut s);
    ran(&mut s, HEAD, vec![text("about a hen")]);
    choose(&mut s, HEAD, first);
    assert!(marked_stale(&s, HEAD) && !remembers(&s, HEAD));
    assert_eq!(rest(&mut s), 0);
    assert_eq!(active(&s, HEAD), first);
    // Nor does a file that says otherwise change that.
    let mut head = node(&s, HEAD).clone();
    let now = nodecraft_exec::staleness::input_hash(canvas(&s), s.kinds(), HEAD).unwrap();
    head.config.insert(CHOSEN_CONFIG.into(), entry(first, now));
    s.apply_remote(Changeset::new(vec![Change::SetNode { canvas: CANVAS, node: head }])).unwrap();
    assert!(marked_stale(&s, HEAD));
}

/// Anything may stand in a file: it is read as no choice, and never as an input.
#[test]
fn a_damaged_choice_is_ignored() {
    let (mut s, [cat, dog]) = two_results();
    let hash = nodecraft_exec::staleness::input_hash(canvas(&s), s.kinds(), FIRST).unwrap();
    let nowhere = GenerationId::from_bytes([77; 16]);
    let values = [Value::Bool(true), text(""), text("a b"), text(&format!("{cat}")), Value::List(vec![entry(cat, hash)]), entry(nowhere, hash)];
    for value in values {
        let mut first = node(&s, FIRST).clone();
        first.config.insert(CHOSEN_CONFIG.into(), value.clone());
        first.active = Some(cat);
        s.apply_remote(Changeset::new(vec![Change::SetNode { canvas: CANVAS, node: first }])).unwrap();
        assert_eq!(nodecraft_exec::staleness::input_hash(canvas(&s), s.kinds(), FIRST).unwrap(), hash);
        assert!(marked_stale(&s, FIRST), "{value:?}");
        rest(&mut s);
        assert_eq!((active(&s, FIRST), remembers(&s, FIRST)), (dog, false), "{value:?}");
    }
}

/// Bypassing a card before it and switching that back brings the choice back with what it was made for.
#[test]
fn a_bypass_and_back_keeps_a_choice() {
    let (mut s, _) = two_results();
    let dog = active(&s, SECOND);
    set(&mut s, WORDS, "text", &text("a hen"));
    rest(&mut s);
    choose(&mut s, SECOND, dog);
    for _ in 0..2 {
        for bypassed in [true, false] {
            s.dispatch("node.bypass_set", &json!({"canvas": CANVAS, "nodes": [FIRST], "bypassed": bypassed})).unwrap();
            rest(&mut s);
            assert_eq!(outputs(&s, SECOND), vec![text(if bypassed { "a hen" } else { "x dog" })]);
        }
        assert_eq!(active(&s, SECOND), dog);
    }
}

/// A copy of the canvas shows the same, and nothing is made again there.
#[test]
fn a_copied_canvas_keeps_a_choice() {
    let copy = CanvasId::from_bytes([9; 16]);
    let (mut s, [cat, _]) = two_results();
    choose(&mut s, FIRST, cat);
    rest(&mut s);
    s.dispatch("canvas.duplicate", &json!({"canvas": CANVAS, "copy": copy})).unwrap();
    assert!(pending(&s, copy, &BTreeMap::new()).unwrap().is_none());
    let copied = s.document().canvases().get(&copy).unwrap();
    let first = copied.nodes().values().find(|node| node.kind == "text.replace").unwrap();
    assert_eq!(first.active, Some(first.history[0].id));
    assert!(nodecraft_exec::chosen::under(s.kinds(), first).is_some());
}

/// While a setting before it is dragged, the preview shows what the card will be, not what was chosen.
#[test]
fn a_draft_before_it_is_previewed() {
    let (mut s, _) = two_results();
    let dog = active(&s, SECOND);
    set(&mut s, WORDS, "text", &text("a hen"));
    rest(&mut s);
    choose(&mut s, SECOND, dog);
    let draft = Draft { node: FIRST, name: "replacement".into(), value: text("y ") };
    let shown = compute(preview(&s, CANVAS, &draft).unwrap().unwrap()).unwrap().into_preview().unwrap();
    assert_eq!(shown.results.get(&SECOND).unwrap().outputs, vec![text("y hen")]);
    assert_eq!(active(&s, SECOND), dog);
}

/// As reported: an Element whose wired picture was made twice.
#[test]
fn an_element_keeps_the_picture_it_was_set_back_to() {
    let mut s = empty();
    let hero = NodeId::from_bytes([92; 16]);
    create(&mut s, WORDS, "source.text");
    create(&mut s, HEAD, PAINTER);
    wire(&mut s, (WORDS, "out"), (HEAD, "text"));
    create(&mut s, hero, element::ID);
    wire(&mut s, (HEAD, "out"), (hero, element::IMAGES));
    let paint = |s: &mut Session, width: u32| {
        let hash = s.import_asset(&png(width, 6)).unwrap();
        let picture = Value::Media(AssetRef { hash, mime: "image/png".parse().unwrap(), meta: MediaMeta::default() });
        ran(s, HEAD, vec![Value::List(vec![picture])]);
        rest(s);
        outputs(s, hero)
    };
    let first = paint(&mut s, 8);
    assert_ne!(paint(&mut s, 10), first);
    assert_eq!(node(&s, hero).history.len(), 2);
    s.dispatch("history.previous", &json!({"canvas": CANVAS, "id": hero})).unwrap();
    assert_eq!(rest(&mut s), 0);
    assert_eq!(outputs(&s, hero), first);
    assert!(!marked_stale(&s, hero));
    let third = paint(&mut s, 12);
    assert_ne!(third, first);
    assert_eq!(node(&s, hero).history.len(), 3, "it follows its picture again");
}
