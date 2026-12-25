use super::*;
use crate::technique_cmds::{self, TechniqueIssue, TechniquePart, TechniqueSuggestion};

const PLACED: NodeId = NodeId::from_bytes([0x50; 16]);

fn draft(s: &mut Session, params: Json) -> TechniqueSuggestion {
    let said: TechniqueSuggestion = serde_json::from_value(s.dispatch("technique.draft", &params).unwrap()).unwrap();
    let nodes = params.get("nodes").map(|nodes| serde_json::from_value(nodes.clone()).unwrap()).unwrap_or_default();
    assert_eq!(technique_cmds::suggestion(s, said.draft.canvas, nodes, said.draft.technique).unwrap(), said, "the app is told what the command says");
    said
}

/// Sends a draft on as it is.
fn check_draft(s: &mut Session, draft: &TechniqueSuggestion) -> Json {
    let said = s.dispatch("technique.check", &serde_json::to_value(&draft.draft).unwrap()).unwrap();
    let found = technique_cmds::check(s, &draft.draft, &Default::default()).unwrap();
    let price = found.price.as_ref().map(|price| (price.totals.len(), price.complete, price.up_to));
    let priced = |price: &Json| (price["totals"].as_object().unwrap().len(), price["complete"] == json!(true), price["up_to"] == json!(true));
    assert_eq!(price, said["price"].is_object().then(|| priced(&said["price"])));
    let found = json!({
        "problems": found.problems, "issues": found.issues, "nodes": found.nodes, "jobs": found.jobs, "version": found.version,
        "since": found.since, "changes": found.changes, "uses": found.uses,
    });
    for (field, value) in found.as_object().unwrap() {
        assert_eq!(value, &said[field], "the app is told what the command says of {field}");
    }
    said
}

fn publish_draft(s: &mut Session, draft: &TechniqueSuggestion, technique: TechniqueId, published: CanvasId, seed: u8) -> Json {
    let mut params = serde_json::to_value(&draft.draft).unwrap();
    params["technique"] = json!(technique);
    params["published"] = json!(published);
    params["seed"] = json!(id(seed));
    s.dispatch("technique.publish", &params).unwrap()
}

fn issues(checked: &Json) -> Vec<TechniqueIssue> {
    serde_json::from_value(checked["issues"].clone()).unwrap()
}

fn titled(mut node: Node, title: &str) -> Node {
    node.title = title.into();
    node
}

fn place(s: &mut Session, version: CanvasId) {
    s.dispatch("technique.place", &json!({"canvas": C, "version": version, "id": PLACED, "pos": {"x": 900.0, "y": 0.0}})).unwrap();
}

/// The last step is bypassed: it makes nothing, so the step before it is the result (#1258).
#[test]
fn a_draft_ends_before_a_bypassed_last_step() {
    let mut s = session_with(Vec::new());
    s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [id(3)], "bypassed": true})).unwrap();
    let suggested = draft(&mut s, json!({"canvas": C, "nodes": [id(2), id(3)]}));
    assert_eq!(suggested.draft.outputs.iter().map(|port| port.node).collect::<Vec<_>>(), [id(2)]);
    let checked = check_draft(&mut s, &suggested);
    assert_eq!((checked["ok"].clone(), checked["jobs"].clone()), (json!(true), json!(1)), "{checked}");
    // Bypassed in the middle, it is no step of the check either.
    s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [id(3)], "bypassed": false})).unwrap();
    s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [id(2)], "bypassed": true})).unwrap();
    let suggested = draft(&mut s, json!({"canvas": C, "nodes": [id(2), id(3)]}));
    let checked = check_draft(&mut s, &suggested);
    assert_eq!((checked["ok"].clone(), checked["jobs"].clone()), (json!(true), json!(1)), "{checked}");
}

#[test]
fn a_draft_of_a_selection_can_be_published_as_it_is() {
    let kinds = kinds();
    let mut s = session_with(vec![Change::SetNode { canvas: C, node: titled(text(&kinds, 1, "a fox\nin snow"), "Subject") }]);
    let revision = s.revision();
    // The two write steps are selected; the text that feeds them comes along as the input.
    let suggested = draft(&mut s, json!({"canvas": C, "nodes": [id(2), id(3)]}));
    let named: Vec<(NodeId, &str)> = suggested.draft.inputs.iter().map(|port| (port.node, port.name.as_str())).collect();
    assert_eq!(named, vec![(id(1), "Subject")]);
    let named: Vec<(NodeId, &str)> = suggested.draft.outputs.iter().map(|port| (port.node, port.name.as_str())).collect();
    assert_eq!(named, vec![(id(3), "Write 3")], "only the last step is a result");
    assert_eq!(suggested.draft.name, "Write 3", "called after what it makes");
    assert_eq!((suggested.version, suggested.missing.len()), (None, 0));
    let input = suggested.inputs.iter().find(|choice| choice.node == id(1)).unwrap();
    assert_eq!((input.card.as_str(), input.example.as_deref(), input.fillable), ("Subject", Some("a fox in snow"), true));
    assert!(suggested.outputs.iter().any(|choice| choice.node == id(2)), "the step before can be picked too");
    assert!(suggested.params.iter().any(|choice| choice.node == id(2) && choice.param == "style" && choice.card == "Write 2"));
    let checked = check_draft(&mut s, &suggested);
    assert_eq!((checked["ok"].clone(), checked["jobs"].clone(), checked["version"].clone()), (json!(true), json!(2), json!(1)), "{checked}");
    assert_eq!(checked["price"], Json::Null, "this host has no catalog");
    assert_eq!(s.revision(), revision, "nothing changed yet");
    publish_draft(&mut s, &suggested, T, V1, 40);
    assert_eq!(s.document().canvases().get(&V1).unwrap().technique_info().unwrap().name, "Write 3");
}

#[test]
fn a_draft_names_things_a_person_would_recognise() {
    let kinds = kinds();
    let mut s = session_with(vec![
        // Titles that only say which file was dropped, or nothing at all, aren't names.
        Change::SetNode { canvas: C, node: titled(text(&kinds, 1, "one"), "IMG_2041.txt") },
        Change::SetNode { canvas: C, node: text(&kinds, 5, "two") },
        Change::Disconnect { canvas: C, id: EdgeId::from_bytes([11; 16]) },
        wire(20, 5, "out", 3),
    ]);
    let suggested = draft(&mut s, json!({"canvas": C}));
    let names = |ports: &[crate::technique_cmds::TechniqueDraftPort]| ports.iter().map(|port| port.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&suggested.draft.inputs), vec!["Text", "Text 2"], "each has a name of its own");
    assert_eq!(names(&suggested.draft.outputs).len(), 3, "Write 2, Write 3 and Write 8 end here");
    // All of a project that has a name of its own is called after it; a part is not.
    assert_eq!(suggested.draft.name, "Techniques", "the fixture's project");
    assert_eq!(draft(&mut s, json!({"canvas": C, "nodes": [id(2)]})).draft.name, "Write 2");
}

#[test]
fn a_draft_needs_cards_that_make_something() {
    let empty = Project::new(ProjectId::from_bytes([9; 16]), "Empty").unwrap();
    let mut project = empty;
    Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
    let mut s = Session::with_registries(project, Registry::builtins().unwrap(), kinds()).unwrap();
    let params = json!({"canvas": C});
    assert_eq!(s.enabled("technique.draft", &params).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(s.dispatch("technique.draft", &params).unwrap_err().kind, ErrorKind::Conflict);
    let mut s = session();
    assert_eq!(s.dispatch("technique.draft", &json!({"canvas": C, "nodes": [id(99)]})).unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(s.dispatch("technique.draft", &json!({"canvas": C, "technique": T})).unwrap_err().kind, ErrorKind::NotFound);
    // A source alone means what is made from it.
    let led = draft(&mut s, json!({"canvas": C, "nodes": [id(1)]}));
    assert_eq!(led.draft.inputs.iter().map(|port| port.node).collect::<Vec<_>>(), vec![id(1)]);
    assert!(issues(&check_draft(&mut s, &led)).is_empty() && !led.draft.outputs.is_empty(), "{:?}", led.draft);
    // One that leads nowhere makes nothing, but it can still be picked.
    let lone = draft(&mut s, json!({"canvas": C, "nodes": [id(5)]}));
    assert!(lone.draft.outputs.is_empty() && lone.outputs.len() == 1);
    assert_eq!(issues(&check_draft(&mut s, &lone)).first().map(|issue| issue.part), Some(TechniquePart::Outputs));
}

#[test]
fn an_issue_says_which_field_it_is_about() {
    let kinds = kinds();
    let mut s = session_with(vec![
        Change::SetNode { canvas: C, node: titled(text(&kinds, 5, "calm"), "Mood") },
        Change::Disconnect { canvas: C, id: EdgeId::from_bytes([11; 16]) },
        wire(20, 5, "out", 3),
    ]);
    let ask = |s: &mut Session, inputs: Json, params: Json| {
        issues(
            &s.dispatch(
                "technique.check",
                &json!({"canvas": C, "name": "Fox", "inputs": inputs, "outputs": [{"node": id(3), "name": "Answer"}, {"node": id(2)}], "params": params}),
            )
            .unwrap(),
        )
    };
    let found = ask(&mut s, json!([{"node": id(1), "name": "Answer"}, {"node": id(5), "name": " "}]), json!([]));
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!((found[0].part, found[0].index), (TechniquePart::Inputs, Some(1)));
    assert_eq!((found[1].part, found[1].index), (TechniquePart::Outputs, Some(0)), "the later of two alike has to change");
    assert!(!found[1].message.contains("port"), "in a person's words: {}", found[1].message);
    let found = ask(&mut s, json!([]), json!([{"node": id(2), "param": "style"}, {"node": id(3), "param": "style"}]));
    assert_eq!((found[0].part, found[0].index), (TechniquePart::Params, Some(1)), "{found:?}");
}

#[test]
fn an_empty_card_is_named_where_it_is_shown() {
    let kinds = kinds();
    let make = |kind: &str, n: u8| kinds.get(kind).unwrap().instantiate_instance(id(n), Default::default(), &Default::default()).unwrap();
    let blur = make("image.blur", 21);
    let edge = Edge {
        id: EdgeId::from_bytes([33; 16]),
        from: Endpoint { node: id(20), port: "out".into() },
        to: Endpoint { node: id(21), port: blur.inputs[0].name.clone() },
        order: 0,
    };
    let mut s = session_with(vec![
        Change::AddNode { canvas: C, node: make("source.image", 20) },
        Change::AddNode { canvas: C, node: blur },
        Change::Connect { canvas: C, edge },
    ]);
    let mut suggested = draft(&mut s, json!({"canvas": C, "nodes": [id(21)]}));
    assert_eq!((suggested.draft.name.as_str(), suggested.draft.inputs[0].name.as_str()), ("Image Technique", "Image"));
    let found = issues(&check_draft(&mut s, &suggested));
    assert_eq!((found[0].part, found[0].index, found[0].node), (TechniquePart::Inputs, Some(0), Some(id(20))), "{found:?}");
    assert!(found[0].message.contains("empty"), "{found:?}");
    suggested.draft.inputs.clear();
    let found = issues(&check_draft(&mut s, &suggested));
    assert_eq!((found[0].part, found[0].index, found[0].node), (TechniquePart::Cards, None, Some(id(20))), "{found:?}");
    assert!(found[0].message.starts_with("Image is empty."), "{found:?}");
}

/// The fixture published once from its draft with a setting, and placed with something wired into
/// its input, a wire on its output and a value of its own.
fn published_and_used() -> Session {
    let kinds = kinds();
    let mut s = session_with(vec![Change::SetNode { canvas: C, node: titled(text(&kinds, 1, "a fox"), "Subject") }]);
    s.dispatch("technique.publish", &publish_params(V1, 40)).unwrap();
    place(&mut s, V1);
    s.dispatch("edge.connect", &json!({"canvas": C, "edge": {"id": EdgeId::from_bytes([30; 16]), "from": {"node": id(5), "port": "out"}, "to": {"node": PLACED, "port": "subject"}, "order": 0}}))
        .unwrap();
    s.dispatch("node.param_set", &json!({"canvas": C, "id": PLACED, "name": "style", "value": {"type": "text", "value": "terse"}})).unwrap();
    s
}

#[test]
fn the_next_version_keeps_the_wires_of_what_was_renamed() {
    let mut s = published_and_used();
    let mut next = draft(&mut s, json!({"canvas": C, "technique": T}));
    assert_eq!(next.version, Some(1));
    assert!(next.missing.is_empty(), "{:?}", next.missing);
    // Everything is on the cards the first version was made from, not on its copies.
    assert_eq!((next.draft.inputs[0].node, next.draft.inputs[0].name.as_str()), (id(1), "Subject"));
    assert_eq!(next.draft.inputs[0].description, "What to write about");
    assert_eq!((next.draft.params[0].node, next.draft.params[0].name.as_str()), (id(2), "Style"));
    assert_eq!((next.draft.category.as_str(), next.draft.tags.len()), ("Text", 1));
    let same = check_draft(&mut s, &next);
    assert_eq!((same["changes"].clone(), same["since"].clone(), same["version"].clone()), (json!([]), json!(1), json!(2)), "{same}");
    assert_eq!(same["uses"], json!([{"canvas": C, "node": PLACED, "version": 1}]));

    next.draft.inputs[0].name = "What to write about".into();
    next.draft.params[0].name = "Tone".into();
    let renamed = check_draft(&mut s, &next);
    let said: Vec<&str> = renamed["changes"].as_array().unwrap().iter().filter_map(|change| change["message"].as_str()).collect();
    assert_eq!(
        said,
        vec!["The input “Subject” is called “What to write about” now. Its wires stay.", "The setting “Style” is called “Tone” now. Its value stays."]
    );
    publish_draft(&mut s, &next, T, V2, 41);
    let upgraded = s.dispatch("technique.upgrade", &json!({"canvas": C, "node": PLACED, "version": V2})).unwrap();
    assert_eq!((upgraded["disconnected"].clone(), upgraded["dropped_params"].clone()), (json!(0), json!([])), "{upgraded}");
    let node = s.document().canvases().get(&C).unwrap().nodes().get(&PLACED).unwrap().clone();
    let pinned = nodecraft_nodes::technique::interface(&node).unwrap();
    assert_eq!((pinned.inputs[0].port.as_str(), pinned.inputs[0].name.as_str()), ("subject", "What to write about"));
    assert_eq!(node.params.get("style"), Some(&Value::Text("terse".into())), "the setting kept its value under its new name");
    assert!(s.document().canvases().get(&C).unwrap().edges().values().any(|edge| edge.to.node == PLACED));

    // A third version, drafted from the second, still has the first name's key.
    let mut third = draft(&mut s, json!({"canvas": C, "technique": T}));
    assert_eq!(third.version, Some(2));
    third.draft.inputs[0].name = "Topic".into();
    let published = CanvasId::from_bytes([0x73; 16]);
    publish_draft(&mut s, &third, T, published, 42);
    let info = s.document().canvases().get(&published).unwrap().technique_info().unwrap().clone();
    assert_eq!((info.inputs[0].name.as_str(), info.inputs[0].key.as_deref()), ("Topic", Some("subject")));
}

#[test]
fn removing_what_placed_cards_use_is_said_before_publishing() {
    let mut s = published_and_used();
    let mut next = draft(&mut s, json!({"canvas": C, "technique": T}));
    next.draft.inputs.clear();
    next.draft.params.clear();
    let checked = check_draft(&mut s, &next);
    assert_eq!(checked["ok"], json!(true), "it is a warning, not a problem");
    let changes = checked["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2, "{checked}");
    for (change, says) in changes
        .iter()
        .zip(["“Subject” is gone. 1 card using this Technique has a wire on it", "“Style” is gone. 1 card using this Technique has another value"])
    {
        assert_eq!((change["affected"].clone(), change["change"].clone()), (json!(1), json!("removed")));
        assert!(change["message"].as_str().unwrap().contains(says), "{change}");
    }
    // A card the last version was made from that is gone is said, and left out.
    s.dispatch("node.remove", &json!({"canvas": C, "id": id(1)})).unwrap();
    let next = draft(&mut s, json!({"canvas": C, "technique": T}));
    assert_eq!((next.missing.clone(), next.draft.inputs.len()), (vec!["Subject".to_owned()], 0));
}

#[test]
fn what_changed_inside_is_counted() {
    let mut s = published_and_used();
    s.dispatch("node.param_set", &json!({"canvas": C, "id": id(3), "name": "style", "value": {"type": "text", "value": "warm"}})).unwrap();
    let next = draft(&mut s, json!({"canvas": C, "technique": T}));
    assert_eq!(check_draft(&mut s, &next)["changes"][0]["message"], json!("Inside: 1 card changed."));
    s.dispatch("edge.disconnect", &json!({"canvas": C, "id": EdgeId::from_bytes([11; 16])})).unwrap();
    s.dispatch("edge.connect", &json!({"canvas": C, "edge": {"id": EdgeId::from_bytes([32; 16]), "from": {"node": id(1), "port": "out"}, "to": {"node": id(3), "port": "in"}, "order": 0}}))
        .unwrap();
    let mut next = draft(&mut s, json!({"canvas": C, "technique": T}));
    next.draft.params.clear();
    let checked = check_draft(&mut s, &next);
    let last = checked["changes"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["message"], json!("Inside: 1 card taken out, 1 changed."), "{checked}");
}

#[test]
fn a_version_published_before_origins_were_kept_is_matched_by_its_cards() {
    let mut s = session_with(vec![Change::SetNode { canvas: C, node: titled(text(&kinds(), 1, "a fox"), "Subject") }]);
    s.dispatch("technique.publish", &publish_params(V1, 40)).unwrap();
    // The same version with ids that say nothing, as an older build made them.
    let made = s.document().canvases().get(&V1).unwrap().clone();
    let fresh: std::collections::BTreeMap<NodeId, NodeId> = made.nodes().keys().zip(0x81u8..).map(|(old, n)| (*old, id(n))).collect();
    let nodes = made.nodes().values().cloned().map(|mut node| {
        node.id = fresh[&node.id];
        node
    });
    let edges = made.edges().values().cloned().map(|mut edge| {
        (edge.from.node, edge.to.node) = (fresh[&edge.from.node], fresh[&edge.to.node]);
        edge
    });
    let mut info = made.technique_info().unwrap().clone();
    for port in info.inputs.iter_mut().chain(&mut info.outputs) {
        port.node = fresh[&port.node];
    }
    info.params[0].node = fresh[&info.params[0].node];
    let old = Canvas::technique(V1, made.title(), info, nodes.collect(), edges.collect()).unwrap();
    let mut project = s.document().clone();
    Changeset::new(vec![Change::RemoveCanvas { id: V1 }, Change::AddCanvas { canvas: old }]).apply(&mut project).unwrap();
    let mut s = Session::with_registries(project, Registry::builtins().unwrap(), kinds()).unwrap();
    let next = draft(&mut s, json!({"canvas": C, "technique": T}));
    assert_eq!((next.missing.len(), next.draft.inputs[0].node, next.draft.outputs[0].node), (0, id(1), id(3)));
    assert_eq!(check_draft(&mut s, &next)["changes"], json!([]));
}

#[test]
fn a_setting_that_is_hidden_now_is_still_one_in_the_next_version() {
    let mut s = session();
    let set = |s: &mut Session, name: &str, value: &str| {
        s.dispatch("node.param_set", &json!({"canvas": C, "id": id(6), "name": name, "value": {"type": "text", "value": value}})).unwrap();
    };
    set(&mut s, "text", "fox | dog");
    set(&mut s, "split", "separator");
    set(&mut s, "separator", "|");
    let mut params = publish_params(V1, 40);
    params["inputs"] = json!([]);
    params["outputs"] = json!([{"node": id(8)}]);
    params["params"] = json!([{"node": id(6), "param": "split", "name": "Split"}, {"node": id(6), "param": "separator", "name": "Between"}]);
    s.dispatch("technique.publish", &params).unwrap();
    // The card shows its separator only while it splits at one.
    set(&mut s, "split", "line");
    let next = draft(&mut s, json!({"canvas": C, "technique": T}));
    assert!(next.missing.is_empty(), "{:?}", next.missing);
    let kept: Vec<(&str, Option<&str>)> = next.draft.params.iter().map(|param| (param.name.as_str(), param.key.as_deref())).collect();
    assert_eq!(kept, [("Split", Some("split")), ("Between", Some("between"))]);
    let offered = next.params.iter().find(|choice| choice.node == id(6) && choice.param == "separator").unwrap();
    assert_eq!(offered.example.as_deref(), Some("|"), "and it can be put back once it is taken out");
    let checked = check_draft(&mut s, &next);
    assert_eq!(checked["ok"], json!(true), "{checked}");
    assert!(checked["changes"].as_array().unwrap().iter().all(|change| change["change"] == json!("edited")), "{checked}");
    // A setting nobody chose is still not suggested while it is hidden.
    let fresh = draft(&mut s, json!({"canvas": C}));
    assert!(!fresh.params.iter().any(|choice| choice.param == "separator"));
}

#[test]
fn settings_inputs_and_outputs_far_down_a_large_canvas_are_kept() {
    let kinds = kinds();
    let far = |n: u16, mut node: Node| {
        let [high, low] = n.to_be_bytes();
        let mut bytes = [0xee; 16];
        (bytes[0], bytes[1]) = (high, low);
        node.id = NodeId::from_bytes(bytes);
        node.pos.y = f32::from(n) * 100.0;
        (node.id, Change::AddNode { canvas: C, node })
    };
    let (source, fox) = far(900, text(&kinds, 1, "far down"));
    let (last, end) = far(901, write(&kinds, 2));
    let mut changes: Vec<Change> = (100..350).map(|n| far(n, write(&kinds, 2)).1).collect();
    changes.extend((400..650).map(|n| far(n, text(&kinds, 1, "a text")).1));
    let edge = Edge {
        id: EdgeId::from_bytes([0x35; 16]),
        from: Endpoint { node: source, port: "out".into() },
        to: Endpoint { node: last, port: "in".into() },
        order: 0,
    };
    changes.extend([fox, end, Change::Connect { canvas: C, edge }]);
    let mut s = session_with(changes);
    let mut params = publish_params(V1, 40);
    params["inputs"] = json!([{"node": source, "name": "Subject"}]);
    params["outputs"] = json!([{"node": last, "name": "Caption"}]);
    params["params"] = json!([{"node": last, "param": "style", "name": "Tone"}]);
    s.dispatch("technique.publish", &params).unwrap();
    let next = draft(&mut s, json!({"canvas": C, "technique": T}));
    assert!(next.missing.is_empty(), "{:?}", next.missing);
    assert_eq!(next.draft.params.iter().map(|param| (param.node, param.name.as_str())).collect::<Vec<_>>(), [(last, "Tone")]);
    assert_eq!(next.params.len(), 201, "the others end somewhere");
    assert!(next.params.iter().any(|choice| choice.node == last) && next.inputs.iter().any(|choice| choice.node == source));
    assert!(next.outputs.iter().any(|choice| choice.node == last));
    assert_eq!(check_draft(&mut s, &next)["changes"], json!([]));
}

/// Its users have keys of their own, and couldn't change it (#1272).
#[test]
fn a_version_doesnt_say_which_key_its_cards_ran_on() {
    let kinds = kinds();
    let mut write = session_with(vec![]).document().canvases().get(&C).unwrap().nodes().get(&id(2)).unwrap().clone();
    write.config.insert(crate::named_keys::KEY_CONFIG.into(), Value::Text("openai:studio".into()));
    let mut s =
        session_with(vec![Change::SetNode { canvas: C, node: titled(text(&kinds, 1, "a fox"), "Subject") }, Change::SetNode { canvas: C, node: write }]);
    let suggested = draft(&mut s, json!({"canvas": C, "nodes": [id(2), id(3)]}));
    publish_draft(&mut s, &suggested, T, V1, 40);
    let named = |canvas: CanvasId| {
        s.document().canvases().get(&canvas).unwrap().nodes().values().filter(|n| n.config.contains_key(crate::named_keys::KEY_CONFIG)).count()
    };
    assert_eq!((named(C), named(V1)), (1, 0));
    let again = draft(&mut s, json!({"canvas": C, "nodes": [id(2), id(3)], "technique": T}));
    let checked = check_draft(&mut s, &again);
    assert_eq!(checked["changes"], json!([]), "the choice of a key is no edit: {checked}");
}
