//! `canvas.create`, `canvas.rename`, `canvas.duplicate` and `canvas.remove`.
use super::*;
use crate::commands::Services;
use crate::session::Session;
use nodecraft_exec::{fanout, staleness};
use nodecraft_graph::{
    CanvasContents, CardLayout, Comment, CommentReply, Edge, Endpoint, Field, Generation, Incomplete, JobSettings, Missing, MissingItem, Node, Position,
    SentKey, Tag, Technique,
};
use nodecraft_types::{CommentId, EdgeId, FieldId, GenerationId, NodeId, ProjectId, TagId, Value};
use std::cell::Cell;
use std::rc::Rc;

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const D: CanvasId = CanvasId::from_bytes([2; 16]);
const COPY: CanvasId = CanvasId::from_bytes([9; 16]);

fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}

fn canvas_id(n: u8) -> CanvasId {
    CanvasId::from_bytes([n; 16])
}

fn kinds() -> nodecraft_nodes::Registry {
    crate::generation_catalog::default_registry().unwrap().0
}

fn node(kinds: &nodecraft_nodes::Registry, n: u8, kind: &str, params: &[(&str, &str)]) -> Node {
    let params = params.iter().map(|(name, value)| ((*name).to_owned(), Value::Text((*value).into()))).collect();
    kinds.get(kind).unwrap().instantiate_instance(id(n), Default::default(), &params).unwrap()
}

fn wire(n: u8, from: (u8, &str), to: (u8, &str), order: u32) -> Edge {
    let end = |(n, port): (u8, &str)| Endpoint { node: id(n), port: port.into() };
    Edge { id: EdgeId::from_bytes([n; 16]), from: end(from), to: end(to), order }
}

fn session_of(canvases: Vec<Canvas>) -> Session {
    let mut project = Project::new(ProjectId::from_bytes([8; 16]), "Canvases").unwrap();
    Changeset::new(canvases.into_iter().map(|canvas| Change::AddCanvas { canvas }).collect()).apply(&mut project).unwrap();
    Session::new(project).unwrap()
}

fn session() -> Session {
    session_of(vec![Canvas::new(C, "Canvas")])
}

fn titles(s: &Session) -> Vec<&str> {
    s.document().canvases().values().map(Canvas::title).collect()
}

fn refused(s: &mut Session, id: &str, params: Json) -> Error {
    let before = s.document().clone();
    let enabled = s.enabled(id, &params).unwrap_err();
    let error = s.dispatch(id, &params).unwrap_err();
    assert_eq!((error.kind, &error.message), (enabled.kind, &enabled.message), "available and refused agree");
    assert_eq!(s.document(), &before);
    error
}

/// Text 1 → uppercase 2, whose result is up to date, in a group with a tag and a discussion; a
/// Generate card 3 that mentions 1 and 2; a batch 4 of two texts feeding 5, which has a partly
/// failed result.
fn busy_canvas() -> Canvas {
    let (kinds, catalog) = crate::generation_catalog::default_registry().unwrap();
    let model = catalog.models(nodecraft_nodes::generation::TEXT_KIND).next().unwrap().id.clone();
    let (group, tag) = (FieldId::from_bytes([0x31; 16]), TagId::from_bytes([0x41; 16]));
    let mut upper = node(&kinds, 2, "text.replace", &[("find", "cat"), ("replacement", "dog")]);
    upper.field = Some(group);
    upper.tag = Some(tag);
    upper.pos = Position { x: 320.0, y: 40.0 };
    let mention = format!("Like {} but {}", nodecraft_nodes::mention::token("Brief", id(1)), nodecraft_nodes::mention::token("Elsewhere", id(0x77)));
    let writer = node(&kinds, 3, nodecraft_nodes::generation::TEXT_KIND, &[("model", &model), ("prompt", &mention)]);
    let batch = node(&kinds, 4, nodecraft_nodes::batch::ID, &[]);
    let fanned = node(&kinds, 5, "text.replace", &[("find", "a"), ("replacement", "b")]);
    let mut root = Comment::new(CommentId::from_bytes([0x51; 16]), "Too dark", Position { x: 4.0, y: 5.0 });
    root.node = Some(id(2));
    root.replies = vec![CommentReply::new(CommentId::from_bytes([0x52; 16]), "Fixed")];
    let contents = CanvasContents {
        nodes: vec![node(&kinds, 1, "source.text", &[("text", "a cat")]), upper, writer, batch, fanned],
        edges: vec![wire(10, (1, "out"), (2, "text"), 0)],
        fields: vec![Field::new(group, "Shots")],
        comments: vec![root],
        tags: vec![Tag { id: tag, title: "Keep".into(), color: None }],
        private: true,
        variation_cards: true,
        card_layout: CardLayout::Roomy,
    };
    let bare = Canvas::holding(C, "Mood board", CanvasKind::Canvas, contents.clone()).unwrap();
    let mut nodes = contents.nodes.clone();
    let mut result = Generation::new(GenerationId::from_bytes([0x61; 16]), vec![Value::Text("a dog".into())]);
    result.input_hash = Some(staleness::input_hash(&bare, &kinds, id(2)).unwrap());
    let mut earlier = Generation::new(GenerationId::from_bytes([0x60; 16]), vec![Value::Text("a cow".into())]);
    earlier.settings = vec![settings(&format!("as {}", nodecraft_nodes::mention::token("Brief", id(1))))];
    nodes[1].active = Some(result.id);
    nodes[1].history = vec![earlier, result];
    let mut mentioned = Generation::new(GenerationId::from_bytes([0x62; 16]), vec![Value::Text("a poem".into())]);
    mentioned.input_hash = Some(staleness::input_hash(&bare, &kinds, id(3)).unwrap());
    nodes[2].active = Some(mentioned.id);
    nodes[2].history = vec![mentioned];
    let values = [Value::Text("a".into()), Value::Text("c".into())];
    let mut partial = Generation::new(GenerationId::from_bytes([0x63; 16]), vec![Value::List(vec![Value::Text("b".into()), Value::Text(String::new())])]);
    partial.items = fanout::batch_tags(id(4), &values);
    let sent = SentKey { job: 0, key: "nodecraft:one".into(), seeds: Default::default() };
    partial.incomplete = Some(Incomplete { missing: vec![MissingItem { item: 1, why: Missing::Failed, keys: vec![sent] }] });
    nodes[4].active = Some(partial.id);
    nodes[4].history = vec![partial];
    Canvas::holding(C, "Mood board", CanvasKind::Canvas, CanvasContents { nodes, ..contents }).unwrap()
}

fn settings(prompt: &str) -> JobSettings {
    serde_json::from_value(json!({"provider": "mock", "model": "m", "params": {"prompt": {"type": "text", "value": prompt}}})).unwrap()
}

#[test]
fn a_canvas_is_created_with_the_next_free_name_and_one_undo_takes_it_back() {
    let mut s = session();
    let made = s.dispatch("canvas.create", &json!({"canvas": D})).unwrap();
    assert_eq!(made, json!({"canvas": D, "title": "Canvas 2"}));
    assert_eq!(s.dispatch("canvas.create", &json!({"canvas": canvas_id(3)})).unwrap()["title"], "Canvas 3");
    assert_eq!(s.dispatch("canvas.create", &json!({"canvas": canvas_id(4), "title": "  Mood  "})).unwrap()["title"], "Mood");
    assert_eq!(titles(&s), ["Canvas", "Canvas 2", "Canvas 3", "Mood"]);
    for _ in 0..3 {
        s.dispatch("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(titles(&s), ["Canvas"]);
    s.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(titles(&s), ["Canvas", "Canvas 2"]);

    assert_eq!(refused(&mut s, "canvas.create", json!({"canvas": C})).kind, ErrorKind::Conflict);
    for title in ["", "   ", "two\nlines", &"x".repeat(257)] {
        assert_eq!(refused(&mut s, "canvas.create", json!({"canvas": canvas_id(5), "title": title})).kind, ErrorKind::InvalidInput);
    }
}

/// A new canvas has room for cards as tall as what they show. One from before keeps its low cards: so does
/// its copy, whose cards are placed as they were, and it is saved as it was after going and coming back.
#[test]
fn a_new_canvas_is_roomy_and_a_copy_or_an_undo_keeps_the_card_heights() {
    let layouts = |s: &Session| s.document().canvases().values().map(|canvas| (canvas.id(), canvas.card_layout())).collect::<Vec<_>>();
    let mut s = session();
    let old = serde_json::to_vec(s.document()).unwrap();
    assert!(!String::from_utf8_lossy(&old).contains("card_layout"));
    s.dispatch("canvas.create", &json!({"canvas": D})).unwrap();
    s.dispatch("canvas.duplicate", &json!({"canvas": C, "copy": COPY})).unwrap();
    s.dispatch("canvas.duplicate", &json!({"canvas": D, "copy": canvas_id(10)})).unwrap();
    let (compact, roomy) = (CardLayout::Compact, CardLayout::Roomy);
    let all = [(C, compact), (D, roomy), (COPY, compact), (canvas_id(10), roomy)];
    assert_eq!(layouts(&s), all);
    for id in [C, D] {
        s.dispatch("canvas.remove", &json!({"canvas": id})).unwrap();
        s.dispatch("edit.undo", &json!({})).unwrap();
        assert_eq!(layouts(&s), all);
    }
    for _ in 0..3 {
        s.dispatch("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(serde_json::to_vec(s.document()).unwrap(), old, "the same bytes as before");

    let (project, canvas) = crate::starter::project(&kinds(), ProjectId::from_bytes([7; 16])).unwrap();
    assert_eq!(project.canvases()[&canvas].card_layout(), roomy, "a new project's too");
}

#[test]
fn canvases_and_sheets_are_renamed_and_a_technique_version_is_not() {
    let mut s = session_of(vec![Canvas::new(C, "Canvas"), Canvas::sheet(D, "Mugs"), version(3, 1, false)]);
    for canvas in [C, D] {
        assert_eq!(s.dispatch("canvas.rename", &json!({"canvas": canvas, "title": " Autumn "})).unwrap(), json!({"canvas": canvas, "title": "Autumn"}));
        assert_eq!(s.document().canvases()[&canvas].title(), "Autumn");
    }
    let revision = s.revision();
    s.dispatch("canvas.rename", &json!({"canvas": C, "title": "Autumn"})).unwrap();
    assert_eq!(s.revision(), revision, "the same name changes nothing");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document().canvases()[&D].title(), "Mugs");
    assert_eq!(refused(&mut s, "canvas.rename", json!({"canvas": canvas_id(3), "title": "Else"})).kind, ErrorKind::Conflict);
    assert_eq!(refused(&mut s, "canvas.rename", json!({"canvas": COPY, "title": "Else"})).kind, ErrorKind::NotFound);
}

#[test]
fn a_copy_has_everything_under_ids_of_its_own() {
    let original = busy_canvas();
    let mut s = session_of(vec![original.clone()]);
    let made = s.dispatch("canvas.duplicate", &json!({"canvas": C, "copy": COPY})).unwrap();
    assert_eq!(made, json!({"canvas": COPY, "title": "Mood board copy", "nodes": 5, "results": 4}));
    let copy = &s.document().canvases()[&COPY];
    assert_eq!(s.document().canvases()[&C], original, "the original is as it was");
    assert!(copy.is_private(), "a copy of a private canvas is private too");
    assert!(copy.variation_cards());
    assert_eq!(copy.card_layout(), CardLayout::Roomy);

    // In id order, as the originals: 1 to 5.
    let old: Vec<&Node> = original.nodes().values().collect();
    let new: Vec<&Node> = copy.nodes().values().collect();
    assert!(new.iter().all(|node| !original.nodes().contains_key(&node.id)));
    for (old, new) in old.iter().zip(&new) {
        assert_eq!((&old.kind, &old.title, old.pos), (&new.kind, &new.title, new.pos));
        assert_eq!(old.history.len(), new.history.len());
        assert_eq!(old.active.is_some(), new.active.is_some());
    }
    let wire = copy.edges().values().next().unwrap();
    assert_eq!((wire.from.node, wire.to.node), (new[0].id, new[1].id));
    assert_eq!(new[1].field, copy.fields().keys().next().copied());
    assert_eq!(new[1].tag, copy.tags().keys().next().copied());
    let root = copy.comments().values().next().unwrap();
    assert_eq!((root.node, root.text.as_str(), root.replies.len()), (Some(new[1].id), "Too dark", 1));

    // A mention names the copy; one of a card that isn't on the canvas stays as it is.
    let Some(Value::Text(prompt)) = new[2].params.get("prompt") else { panic!("no prompt") };
    assert_eq!(nodecraft_nodes::mention::ids(prompt), vec![new[0].id, id(0x77)]);
    let Some(Value::Text(ran)) = new[1].history[0].settings[0].params.get("prompt") else { panic!("no settings") };
    assert_eq!(nodecraft_nodes::mention::ids(ran), vec![new[0].id]);
}

#[test]
fn a_copys_results_are_as_current_as_the_originals_and_its_failed_items_forget_the_old_jobs() {
    let kinds = kinds();
    let mut s = session_of(vec![busy_canvas()]);
    s.dispatch("canvas.duplicate", &json!({"canvas": C, "copy": COPY})).unwrap();
    let copy = &s.document().canvases()[&COPY];
    let new: Vec<&Node> = copy.nodes().values().collect();
    for node in [new[1], new[2]] {
        let active = node.history.iter().find(|generation| Some(generation.id) == node.active).unwrap();
        assert_eq!(active.input_hash, Some(staleness::input_hash(copy, &kinds, node.id).unwrap()), "{} would run again", node.kind);
    }
    let partial = &new[4].history[0];
    assert!(partial.items.iter().flatten().all(|key| key.batch == new[3].id), "its items are the copied batch's");
    let missing = &partial.incomplete.as_ref().unwrap().missing[0];
    assert!(missing.keys.is_empty(), "a copy never asks for the original's job");
    let kept = s.document().canvases()[&C].nodes()[&id(5)].history[0].incomplete.as_ref().unwrap().missing[0].keys.len();
    assert_eq!(kept, 1, "the original still can");
}

/// What a result cost was paid for the card that ran. The copy's result is made the same way, but
/// neither the charge nor the provider's time is its own; the original keeps both, also after its
/// canvas went and came back.
#[test]
fn a_copys_results_know_their_settings_and_claim_no_charge() {
    const KEY: &str = "nodecraft:07070707070707070707070707070707:1";
    let canvas = busy_canvas();
    let mut nodes: Vec<Node> = canvas.nodes().values().cloned().collect();
    let paid = &mut nodes[1].history[0];
    paid.job_keys = Some(vec![KEY.into()]);
    paid.settings[0].execution_ms = Some(900);
    paid.settings[0].billable_units = Some(serde_json::from_value(json!("2")).unwrap());
    // A Technique's that called no model: that is as true of the copy.
    nodes[2].history[0].job_keys = Some(Vec::new());
    (nodes[1].field, nodes[1].tag) = (None, None);
    let canvas = Canvas::holding(C, "Mood board", CanvasKind::Canvas, CanvasContents { nodes, ..Default::default() }).unwrap();
    let mut s = session_of(vec![canvas, Canvas::new(D, "Other")]);
    let before = s.document().clone();
    s.dispatch("canvas.duplicate", &json!({"canvas": C, "copy": COPY})).unwrap();
    let copy: Vec<Node> = s.document().canvases()[&COPY].nodes().values().cloned().collect();
    let copied = &copy[1].history[0];
    assert_eq!(copied.job_keys, None);
    assert_eq!((copied.settings[0].execution_ms, copied.settings[0].billable_units), (None, None));
    assert_eq!(copied.settings[0].model, "m", "what it was made with is known");
    assert_eq!(copy[2].history[0].job_keys, Some(Vec::new()));
    let at = crate::result_settings::Recorded { canvas: COPY, id: copy[1].id, generation: copied.id, call: 0 };
    let cost = s.result_settings(at).unwrap().cost;
    assert!(!cost.traced && cost.amounts.is_empty() && cost.says.starts_with("Not known: "), "{cost:?}");

    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before);
    s.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before, "with the keys its charges are found by");
}

#[test]
fn a_batchs_items_keep_their_place_in_the_copy() {
    let kinds = kinds();
    let texts: Vec<Node> = [(1, "a"), (2, "c")].into_iter().map(|(n, text)| node(&kinds, n, "source.text", &[("text", text)])).collect();
    let batch = node(&kinds, 3, nodecraft_nodes::batch::ID, &[]);
    let input = batch.inputs[0].name.clone();
    let mut fanned = node(&kinds, 4, "text.replace", &[("find", "a"), ("replacement", "b")]);
    let mut result = Generation::new(GenerationId::from_bytes([0x63; 16]), vec![Value::List(vec![Value::Text("b".into()), Value::Text("c".into())])]);
    let contents = |nodes: Vec<Node>| CanvasContents {
        nodes,
        edges: vec![wire(10, (1, "out"), (3, &input), 0), wire(11, (2, "out"), (3, &input), 1)],
        ..Default::default()
    };
    let mut nodes = texts;
    nodes.extend([batch, fanned.clone()]);
    let bare = Canvas::holding(C, "Batch", CanvasKind::Canvas, contents(nodes.clone())).unwrap();
    let items = nodecraft_exec::planner::batch_items(&bare, &kinds, id(3)).unwrap();
    assert_eq!(items.len(), 2);
    result.items = items.iter().map(|(item, _)| vec![nodecraft_graph::ItemKey { batch: id(3), item: *item }]).collect();
    fanned.active = Some(result.id);
    fanned.history = vec![result];
    nodes[3] = fanned;
    let mut s = session_of(vec![Canvas::holding(C, "Batch", CanvasKind::Canvas, contents(nodes)).unwrap()]);
    s.dispatch("canvas.duplicate", &json!({"canvas": C, "copy": COPY})).unwrap();
    let copy = &s.document().canvases()[&COPY];
    let batch = copy.nodes().values().find(|node| node.kind == nodecraft_nodes::batch::ID).unwrap().id;
    let now: Vec<_> = nodecraft_exec::planner::batch_items(copy, &kinds, batch).unwrap().into_iter().map(|(item, _)| item).collect();
    let recorded: Vec<_> = copy.nodes().values().find(|node| !node.history.is_empty()).unwrap().history[0].items.iter().map(|tag| tag[0].item).collect();
    assert_eq!(recorded, now, "each result belongs to the item it was made from");
}

#[test]
fn a_copy_and_its_undo_are_one_step_each_and_a_copy_of_a_copy_gets_another_name() {
    let mut s = session_of(vec![busy_canvas()]);
    let before = s.document().clone();
    s.dispatch("canvas.duplicate", &json!({"canvas": C, "copy": COPY})).unwrap();
    let copied = s.document().clone();
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before);
    s.dispatch("edit.redo", &json!({})).unwrap();
    assert_eq!(s.document(), &copied);
    assert_eq!(s.dispatch("canvas.duplicate", &json!({"canvas": C, "copy": canvas_id(10)})).unwrap()["title"], "Mood board copy 2");
    assert_eq!(s.dispatch("canvas.duplicate", &json!({"canvas": COPY, "copy": canvas_id(11), "title": "Third"})).unwrap()["title"], "Third");
    assert_eq!(refused(&mut s, "canvas.duplicate", json!({"canvas": C, "copy": COPY})).kind, ErrorKind::Conflict);
    assert_eq!(refused(&mut s, "canvas.duplicate", json!({"canvas": canvas_id(77), "copy": canvas_id(78)})).kind, ErrorKind::NotFound);
}

#[test]
fn a_sheet_is_copied_with_its_rows_in_order() {
    let mut s = session();
    s.dispatch("sheet.create", &json!({"canvas": D, "title": "Mugs"})).unwrap();
    s.dispatch("sheet.rows_add", &json!({"canvas": D, "seed": id(0x20), "prompts": ["red", "green", "blue"]})).unwrap();
    s.dispatch("canvas.duplicate", &json!({"canvas": D, "copy": COPY})).unwrap();
    let prompts = |s: &mut Session, canvas: CanvasId| -> Vec<Json> {
        s.dispatch("sheet.rows", &json!({"canvas": canvas})).unwrap()["rows"].as_array().unwrap().iter().map(|row| row["prompt"].clone()).collect()
    };
    assert_eq!(prompts(&mut s, COPY), ["red", "green", "blue"]);
    assert_eq!(prompts(&mut s, D), ["red", "green", "blue"]);
    assert_eq!(s.document().canvases()[&COPY].kind(), CanvasKind::Sheet);
}

#[test]
fn a_removed_canvas_comes_back_whole_and_the_last_one_stays() {
    let mut s = session_of(vec![busy_canvas(), Canvas::new(D, "Other"), Canvas::sheet(canvas_id(3), "Mugs")]);
    let before = s.document().clone();
    let removed = s.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    assert_eq!(removed, json!({"canvas": C, "title": "Mood board", "nodes": 5}));
    assert_eq!(titles(&s), ["Other", "Mugs"]);
    let error = refused(&mut s, "canvas.remove", json!({"canvas": D}));
    assert_eq!((error.kind, error.message.contains("at least one canvas")), (ErrorKind::Conflict, true), "{}", error.message);
    s.dispatch("canvas.remove", &json!({"canvas": canvas_id(3)})).unwrap();
    s.dispatch("edit.undo", &json!({})).unwrap();
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before, "cards, results, wires, groups, tags, discussions and places");
    assert_eq!(refused(&mut s, "canvas.remove", json!({"canvas": COPY})).kind, ErrorKind::NotFound);
}

#[test]
fn a_canvas_the_run_host_still_needs_stays_and_says_why() {
    let used = Rc::new(Cell::new(None));
    let seen = Rc::clone(&used);
    let mut services = Services::default();
    services.register_run_host_canvas(move |project, canvas| seen.get().filter(|_| (project, canvas) == (ProjectId::from_bytes([8; 16]), C))).unwrap();
    let mut s = session_of(vec![Canvas::new(C, "Canvas"), Canvas::new(D, "Other")]).with_services(services);
    for (still, says) in
        [(CanvasUse::Running, "a run is still going"), (CanvasUse::Followed, "still followed"), (CanvasUse::Held, "keep, place or discard them")]
    {
        used.set(Some(still));
        let error = refused(&mut s, "canvas.remove", json!({"canvas": C}));
        assert_eq!(error.kind, ErrorKind::Busy);
        assert!(error.message.contains(says), "{}", error.message);
        s.enabled("canvas.remove", &json!({"canvas": D})).unwrap();
    }
    used.set(None);
    s.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
}

/// Version `number` of the Technique named by `technique`, on canvas `n`.
fn version(n: u8, number: u32, retired: bool) -> Canvas {
    version_of(canvas_id(n), 0x7e, number, retired)
}

fn version_of(canvas: CanvasId, technique: u8, number: u32, retired: bool) -> Canvas {
    let info = Technique {
        id: TechniqueId::from_bytes([technique; 16]),
        version: number,
        name: "Swap".into(),
        description: String::new(),
        category: String::new(),
        tags: Vec::new(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        params: Vec::new(),
        source: None,
        retired: true,
    };
    let stub = Canvas::technique(canvas, "Swap", info.clone(), Vec::new(), Vec::new()).unwrap();
    if retired {
        return stub;
    }
    let kinds = kinds();
    let mut card = node(&kinds, 1, "source.text", &[("text", "a cat")]);
    let mut bytes = *canvas.as_bytes();
    bytes[0] ^= 0x80;
    card.id = NodeId::from_bytes(bytes);
    let output = nodecraft_graph::TechniquePort {
        name: "Out".into(),
        description: String::new(),
        node: card.id,
        port: card.outputs[0].name.clone(),
        port_type: card.outputs[0].port_type,
        key: None,
    };
    Canvas::technique(canvas, "Swap", Technique { outputs: vec![output], retired: false, ..info }, vec![card], Vec::new()).unwrap()
}

fn place(s: &mut Session, on: CanvasId, version: CanvasId, card: u8) {
    s.dispatch("technique.place", &json!({"canvas": on, "version": version, "id": id(card), "pos": {"x": 0.0, "y": 0.0}})).unwrap();
}

#[test]
fn a_technique_version_stays_while_a_card_uses_it_and_leaves_its_number_behind() {
    let v1 = canvas_id(3);
    let mut s = session_of(vec![Canvas::new(C, "Canvas"), version(3, 1, false)]);
    place(&mut s, C, v1, 0x20);
    let error = refused(&mut s, "canvas.remove", json!({"canvas": v1}));
    assert!(error.message.starts_with("a card uses this Technique version"), "{}", error.message);
    s.dispatch("edit.undo", &json!({})).unwrap();
    let before = s.document().clone();
    s.dispatch("canvas.remove", &json!({"canvas": v1})).unwrap();
    assert!(s.document().canvases()[&v1].technique_info().unwrap().retired);
    assert_eq!(refused(&mut s, "canvas.remove", json!({"canvas": v1})).kind, ErrorKind::Conflict);
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before);
}

#[test]
fn a_canvas_a_technique_was_published_from_can_go_and_the_technique_stays() {
    let mut published = version(3, 1, false);
    let info = Technique { source: Some(C), ..published.technique_info().unwrap().clone() };
    published = Canvas::technique(published.id(), "Swap", info, published.nodes().values().cloned().collect(), Vec::new()).unwrap();
    let mut s = session_of(vec![Canvas::new(C, "Canvas"), Canvas::new(D, "Other"), published.clone()]);
    place(&mut s, D, published.id(), 0x20);
    s.dispatch("canvas.remove", &json!({"canvas": C})).unwrap();
    assert_eq!(s.document().canvases()[&published.id()], published);
    assert_eq!(s.document().canvases()[&D].nodes().len(), 1);
}

/// A project full of canvases, `stubs` of them the remains of removed versions 1, 2, ... of one
/// Technique whose highest version is a stub too.
fn full(stubs: u8) -> Session {
    let limit = u8::try_from(MAX_CANVASES).unwrap();
    let mut canvases = vec![Canvas::new(C, "Canvas")];
    canvases.extend((1..=stubs).map(|n| version(0x80 + n, u32::from(n), true)));
    canvases.extend((0..limit - 1 - stubs).map(|n| Canvas::new(canvas_id(0x10 + n), format!("Filler {n}"))));
    session_of(canvases)
}

#[test]
fn a_full_project_makes_room_from_the_remains_of_removed_versions_and_undo_brings_them_back() {
    let mut s = full(3);
    assert_eq!(s.document().canvases().len(), MAX_CANVASES);
    let before = s.document().clone();
    s.dispatch("canvas.create", &json!({"canvas": D})).unwrap();
    s.dispatch("sheet.create", &json!({"canvas": COPY, "title": "Mugs"})).unwrap();
    let stubs = |s: &Session| -> Vec<u32> { s.document().canvases().values().filter_map(Canvas::technique_info).map(|info| info.version).collect() };
    assert_eq!(stubs(&s), [3], "the highest number stays taken");
    let error = refused(&mut s, "canvas.create", json!({"canvas": canvas_id(5)}));
    assert_eq!(error.kind, ErrorKind::Overflow);
    assert!(error.message.contains("at most 64") && error.message.contains("remove a canvas"), "{}", error.message);
    assert_eq!(refused(&mut s, "canvas.duplicate", json!({"canvas": C, "copy": canvas_id(5)})).kind, ErrorKind::Overflow);
    s.dispatch("edit.undo", &json!({})).unwrap();
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(s.document(), &before);
}

#[test]
fn remains_a_card_names_or_a_shared_project_holds_are_left_alone() {
    let mut s = full(2);
    let stub = canvas_id(0x81);
    // A card from before its version was removed: it says so as long as the stub is there.
    let mut card = Node::new(id(0x20), nodecraft_nodes::technique::ID);
    let interface =
        json!({"technique": TechniqueId::from_bytes([0x7e; 16]), "version": 1, "canvas": stub, "name": "Swap", "inputs": [], "outputs": [], "params": []});
    card.config.insert(nodecraft_nodes::technique::CONFIG.into(), Value::Text(interface.to_string()));
    nodecraft_nodes::technique::interface(&card).unwrap();
    s.apply_remote(Changeset::new(vec![Change::AddNode { canvas: C, node: card }])).unwrap();
    assert_eq!(refused(&mut s, "canvas.create", json!({"canvas": D})).kind, ErrorKind::Overflow);

    let mut s = full(2);
    s.swap_resource(Some(SharedLive));
    assert_eq!(refused(&mut s, "canvas.create", json!({"canvas": D})).kind, ErrorKind::Overflow);
    s.swap_resource::<SharedLive>(None);
    s.dispatch("canvas.create", &json!({"canvas": D})).unwrap();
}

/// With the remains of version 1 gone, upgrading and numbering go by the versions there are.
#[test]
fn making_room_changes_nothing_for_upgrades_and_numbers() {
    let technique = TechniqueId::from_bytes([0x7e; 16]);
    let (v1, v2, v3) = (canvas_id(0x81), canvas_id(0x82), canvas_id(0x83));
    let limit = u8::try_from(MAX_CANVASES).unwrap();
    let mut canvases = vec![Canvas::new(C, "Canvas"), version(0x81, 1, true), version(0x82, 2, false), version(0x83, 3, false)];
    canvases.extend((0..limit - 4).map(|n| Canvas::new(canvas_id(0x10 + n), format!("Filler {n}"))));
    let mut s = session_of(canvases);
    place(&mut s, C, v2, 0x20);
    s.dispatch("node.create", &json!({"canvas": C, "id": id(0x21), "kind": "source.text", "pos": {"x": 0.0, "y": 0.0}})).unwrap();

    let next = canvas_id(0x84);
    let publish = json!({"canvas": C, "published": next, "seed": id(0x22), "technique": technique, "name": "Swap", "outputs": [{"node": id(0x21)}]});
    assert_eq!(s.dispatch("technique.publish", &publish).unwrap()["version"], 4, "the next number, in the place of version 1's remains");
    let there = |s: &Session, canvas| s.document().canvases().contains_key(&canvas);
    assert!(!there(&s, v1) && there(&s, v2) && there(&s, v3) && s.document().canvases().len() == MAX_CANVASES);

    let made = s.dispatch("technique.upgrade_all", &json!({"version": v3})).unwrap();
    assert_eq!((made["nodes"].as_array().unwrap().len(), &made["left"]), (1, &json!(0)));
    let pinned = |s: &Session| nodecraft_nodes::technique::interface(&s.document().canvases()[&C].nodes()[&id(0x20)]).unwrap().version;
    assert_eq!(pinned(&s), 3);

    // Undone, the remains are back in their place and the number is free again.
    s.dispatch("edit.undo", &json!({})).unwrap();
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(there(&s, v1) && !there(&s, next) && pinned(&s) == 2);
    assert_eq!(s.dispatch("technique.publish", &publish).unwrap()["version"], 4);
}

#[test]
fn a_canvas_undo_could_not_hold_is_neither_copied_nor_removed() {
    let kinds = kinds();
    let text = "x".repeat(1024 * 1024 - 1);
    let contents = CanvasContents { nodes: (0..17).map(|n| node(&kinds, 0x20 + n, "source.text", &[("text", &text)])).collect(), ..Default::default() };
    let mut s = session_of(vec![Canvas::holding(C, "Huge", CanvasKind::Canvas, contents).unwrap(), Canvas::new(D, "Other")]);
    for (command, params) in [("canvas.duplicate", json!({"canvas": C, "copy": COPY})), ("canvas.remove", json!({"canvas": C}))] {
        let error = s.dispatch(command, &params).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Overflow, "{}", error.message);
        assert!(error.message.contains("can be undone"), "{}", error.message);
    }
    assert_eq!(s.document().canvases().len(), 2);
}

#[test]
fn a_viewer_changes_no_canvas() {
    let mut s = session_of(vec![Canvas::new(C, "Canvas"), Canvas::new(D, "Other")]);
    s.set_access(crate::access::Access::new(nodecraft_sync::Role::View, None).unwrap());
    for (command, params) in [
        ("canvas.create", json!({"canvas": COPY})),
        ("canvas.rename", json!({"canvas": C, "title": "Else"})),
        ("canvas.duplicate", json!({"canvas": C, "copy": COPY})),
        ("canvas.remove", json!({"canvas": C})),
    ] {
        assert_eq!(refused(&mut s, command, params).kind, ErrorKind::Forbidden, "{command}");
    }
}
