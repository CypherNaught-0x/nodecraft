use super::*;
use crate::{Session, commands::Registry};
use nodecraft_graph::{Project, TechniquePort};
use nodecraft_types::{CanvasId, NodeId, PortType, ProjectId};

fn version(technique: u8, number: u32) -> Canvas {
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let node = kinds.get("source.text").unwrap().instantiate_instance(NodeId::from_bytes([technique; 16]), Default::default(), &Default::default()).unwrap();
    let info = Technique {
        id: TechniqueId::from_bytes([technique; 16]),
        version: number,
        name: "Say".into(),
        description: String::new(),
        category: String::new(),
        tags: Vec::new(),
        inputs: Vec::new(),
        outputs: vec![TechniquePort {
            name: "Out".into(),
            description: String::new(),
            node: node.id,
            port: "out".into(),
            port_type: PortType { modality: nodecraft_types::Modality::Text, many: false },
            key: None,
        }],
        params: Vec::new(),
        source: None,
        retired: false,
    };
    Canvas::technique(CanvasId::from_bytes([technique; 16]), "Say v1", info, vec![node], Vec::new()).unwrap()
}

fn request(op: &str, canvas: &Canvas) -> Json {
    json!({"op": op, "canvas": serde_json::to_string(canvas).unwrap()})
}

#[test]
fn the_library_file_round_trips_and_hostile_files_are_refused() {
    let mut library = Library::default();
    assert!(library.insert(version(1, 1)));
    assert!(library.insert(version(1, 2)));
    assert!(!library.insert(version(1, 2)), "one version once");
    let bytes = library.to_bytes().unwrap();
    assert_eq!(Library::from_bytes(&bytes).unwrap(), library);
    assert!(Library::from_bytes(b"{").is_err());
    assert!(Library::from_bytes(br#"{"version":3,"techniques":[]}"#).is_err());
    assert!(Library::from_bytes(br#"{"version":1,"techniques":[],"extra":1}"#).is_err());
    assert!(Library::from_bytes(&vec![b' '; MAX_LIBRARY_BYTES + 1]).is_err());
    let twice = json!({"version": 1, "techniques": [version(1, 1), version(1, 1)]});
    assert!(Library::from_bytes(&serde_json::to_vec(&twice).unwrap()).is_err());
    let plain = json!({"version": 1, "techniques": [Canvas::new(CanvasId::from_bytes([3; 16]), "Plain")]});
    assert!(Library::from_bytes(&serde_json::to_vec(&plain).unwrap()).is_err());
    let retired = json!({"version": 1, "techniques": [version(1, 1).retired_technique().unwrap()]});
    assert!(Library::from_bytes(&serde_json::to_vec(&retired).unwrap()).is_err());
}

/// NodeCraft 0.6.0 refuses any number but 1. It would run, and bill, a card that is bypassed in a version
/// (#1258), so only a library holding one gets another number.
#[test]
fn only_a_library_with_a_bypassed_card_needs_a_newer_build() {
    let declared = |bytes: &[u8]| serde_json::from_slice::<Json>(bytes).unwrap()["version"].as_u64().unwrap();
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let holding = |switch: Option<nodecraft_types::Value>| {
        // The version's text, a card between, and one that makes its output.
        let plain = version(1, 1);
        let text = plain.nodes().keys().copied().next().unwrap();
        let replace =
            |n: u8| kinds.get("text.replace").unwrap().instantiate_instance(NodeId::from_bytes([n; 16]), Default::default(), &Default::default()).unwrap();
        let (mut between, last) = (replace(8), replace(9));
        between.config.extend(switch.map(|value| (nodecraft_graph::BYPASS_CONFIG.to_owned(), value)));
        let edges = [(1, text, between.id), (2, between.id, last.id)].map(|(n, from, to)| nodecraft_graph::Edge {
            id: nodecraft_types::EdgeId::from_bytes([n; 16]),
            from: nodecraft_graph::Endpoint { node: from, port: "out".into() },
            to: nodecraft_graph::Endpoint { node: to, port: "text".into() },
            order: 0,
        });
        let mut info = plain.technique_info().unwrap().clone();
        info.outputs[0].node = last.id;
        let nodes = plain.nodes().values().cloned().chain([between, last]).collect();
        let mut library = Library::default();
        assert!(library.insert(version(2, 1)));
        assert!(library.insert(Canvas::technique(plain.id(), "Say v1", info, nodes, edges.to_vec()).unwrap()));
        library
    };
    for (switch, number) in [(None, 1), (Some(nodecraft_types::Value::Bool(false)), 1), (Some(nodecraft_types::Value::Bool(true)), 2)] {
        let library = holding(switch);
        let bytes = library.to_bytes().unwrap();
        assert_eq!(declared(&bytes), number);
        assert_eq!(Library::from_bytes(&bytes).unwrap(), library, "read back whole");
    }
    // A bypassed card under the earlier number is no damage.
    let library = holding(Some(nodecraft_types::Value::Bool(true)));
    let mut low: Json = serde_json::from_slice(&library.to_bytes().unwrap()).unwrap();
    low["version"] = json!(1);
    assert_eq!(Library::from_bytes(&serde_json::to_vec(&low).unwrap()).unwrap(), library);
}

#[test]
fn the_service_reads_before_each_change_and_shelves_what_it_read() {
    let store = MemoryLibrary::default();
    let shelf = Shelf(Rc::new(RefCell::new(Ok(Library::default()))));
    assert_eq!(handle(&store, &shelf, &request("add", &version(1, 1))).unwrap()["added"], json!(true));
    // Another process adds a version: the next change keeps it.
    let mut elsewhere = store.saved().unwrap();
    elsewhere.insert(version(2, 1));
    store.save(&elsewhere.to_bytes().unwrap()).unwrap();
    handle(&store, &shelf, &request("add", &version(1, 2))).unwrap();
    let saved = store.saved().unwrap();
    assert_eq!(saved.versions().count(), 3);
    assert_eq!(shelf.with(|library| Ok(library.versions().count())).unwrap(), 3);
    // Listing reads it again too.
    store.save(&Library::default().to_bytes().unwrap()).unwrap();
    assert_eq!(handle(&store, &shelf, &json!({"op": "list"})).unwrap()["techniques"], json!([]));
    assert_eq!(shelf.with(|library| Ok(library.versions().count())).unwrap(), 0);
    // Malformed requests and versions are refused.
    for bad in [
        json!({"op": "drop"}),
        json!({"op": "add", "canvas": "{"}),
        json!({"op": "list", "extra": 1}),
        request("add", &Canvas::new(CanvasId::from_bytes([3; 16]), "Plain")),
    ] {
        assert!(handle(&store, &shelf, &bad).is_err(), "{bad}");
    }
}

#[test]
fn a_damaged_library_is_reported_and_left_as_it_is() {
    let store = MemoryLibrary::default();
    store.save(b"not json").unwrap();
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let mut s = Session::with_registries(Project::new(ProjectId::from_bytes([1; 16]), "P").unwrap(), Registry::builtins().unwrap(), kinds).unwrap();
    install(&mut s, Box::new(store.clone())).unwrap();
    let error = s.dispatch("library.list", &json!({})).unwrap_err();
    assert!(error.message.contains("damaged"), "{}", error.message);
    assert!(s.dispatch("library.remove", &json!({"technique": TechniqueId::from_bytes([1; 16]), "version": 1})).is_err());
    // Nothing overwrote it.
    assert_eq!(store.load().unwrap().as_deref(), Some(&b"not json"[..]));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_file_library_survives_and_one_change_at_a_time_holds_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileLibrary::new(dir.path().join("library"));
    assert_eq!(store.load().unwrap(), None);
    let shelf = Shelf(Rc::new(RefCell::new(Ok(Library::default()))));
    handle(&store, &shelf, &request("add", &version(1, 1))).unwrap();
    let again = FileLibrary::new(dir.path().join("library"));
    assert_eq!(read(&again).unwrap().versions().count(), 1);
    let held = store.lock().unwrap();
    assert_eq!(handle(&again, &shelf, &request("add", &version(1, 2))).unwrap_err().kind, ErrorKind::Busy);
    drop(held);
    handle(&again, &shelf, &request("add", &version(1, 2))).unwrap();
    assert_eq!(read(&store).unwrap().versions().count(), 2);
}

#[test]
fn a_file_holding_what_adding_refuses_is_refused() {
    let file = |canvas: Canvas| serde_json::to_vec(&json!({"version": 1, "techniques": [canvas]})).unwrap();
    let rebuilt = |edit: &dyn Fn(&mut nodecraft_graph::Node, &mut Technique)| {
        let canvas = version(1, 1);
        let mut info = canvas.technique_info().unwrap().clone();
        let mut node = canvas.nodes().values().next().unwrap().clone();
        edit(&mut node, &mut info);
        Canvas::technique(canvas.id(), canvas.title(), info, vec![node], Vec::new()).unwrap()
    };
    assert!(Library::from_bytes(&file(version(1, 1))).is_ok());
    let result = nodecraft_graph::Generation::new(nodecraft_types::GenerationId::from_bytes([5; 16]), vec![Value::Text("hi".into())]);
    // A result on a node that isn't an input.
    let ran = rebuilt(&|node, _| {
        node.active = Some(result.id);
        node.history.push(result.clone());
    });
    assert!(Library::from_bytes(&file(ran)).is_err());
    let sourced = rebuilt(&|_, info| info.source = Some(CanvasId::from_bytes([9; 16])));
    assert!(Library::from_bytes(&file(sourced)).is_err());
    let media = Value::Media(nodecraft_types::AssetRef {
        hash: nodecraft_types::Blake3::from_bytes([7; 32]),
        mime: "image/png".parse().unwrap(),
        meta: Default::default(),
    });
    let with_media = rebuilt(&|node, _| {
        node.params.insert("text".into(), media.clone());
    });
    assert_eq!(Library::from_bytes(&file(with_media)).unwrap_err().kind, ErrorKind::Unsupported);
}

/// Two versions with the same cards, of which one runs a card once for two uses and one twice.
#[test]
fn cards_that_look_alike_are_told_apart_by_what_they_are_wired_to() {
    use nodecraft_graph::{Edge, Endpoint};
    use nodecraft_types::EdgeId;
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let id = |n: u8| NodeId::from_bytes([n; 16]);
    let made = |first: u8, wires: [(u8, u8); 3]| {
        let node = |n: u8, kind: &str, title: &str| {
            let mut node = kinds.get(kind).unwrap().instantiate_instance(id(first + n), Default::default(), &Default::default()).unwrap();
            node.title = title.into();
            node
        };
        let nodes = vec![
            node(0, "source.text", ""),
            node(1, "source.text", ""),
            node(2, "text.replace", "x"),
            node(3, "text.replace", "y"),
            node(4, "text.replace", "z"),
        ];
        let edges = wires.iter().zip(0u8..).map(|((from, to), n)| Edge {
            id: EdgeId::from_bytes([first + n; 16]),
            from: Endpoint { node: id(first + from), port: "out".into() },
            to: Endpoint { node: id(first + to), port: "text".into() },
            order: 0,
        });
        let base = version(1, 1);
        let mut info = base.technique_info().unwrap().clone();
        let out = info.outputs[0].clone();
        info.outputs = [2, 3, 4].map(|n| TechniquePort { name: format!("Out {n}"), node: id(first + n), ..out.clone() }).into();
        Canvas::technique(CanvasId::from_bytes([first; 16]), "Say v1", info, nodes, edges.collect()).unwrap()
    };
    let one = made(10, [(0, 2), (0, 3), (1, 4)]);
    assert_eq!(content(&one), content(&made(50, [(1, 2), (1, 3), (0, 4)])), "the same, with other ids");
    assert_ne!(content(&one), content(&made(10, [(0, 2), (1, 3), (1, 4)])));
}

/// Two chains that are the same but for what their cards are exposed as.
#[test]
fn cards_that_look_alike_are_told_apart_by_what_they_are_exposed_as() {
    use nodecraft_graph::{Edge, Endpoint, TechniqueParam};
    use nodecraft_types::EdgeId;
    let kinds = nodecraft_nodes::Registry::builtins().unwrap();
    let id = |n: u8| NodeId::from_bytes([n; 16]);
    let port_type = PortType { modality: nodecraft_types::Modality::Text, many: false };
    // Cards 0 and 1 are texts, which 2 and 3 change. `given` is the input and `set` has the setting. `turned`
    // gives the cards their ids in the other order.
    let made = |first: u8, turned: bool, given: usize, set: usize| {
        let places = if turned { [3, 2, 1, 0] } else { [0, 1, 2, 3] };
        let at = |n: usize| id(first + places[n]);
        let nodes = [(0, "source.text"), (1, "source.text"), (2, "text.replace"), (3, "text.replace")]
            .map(|(n, kind)| kinds.get(kind).unwrap().instantiate_instance(at(n), Default::default(), &Default::default()).unwrap());
        let wire = |n: usize, from: usize, to: usize| Edge {
            id: EdgeId::from_bytes([first + places[n]; 16]),
            from: Endpoint { node: at(from), port: "out".into() },
            to: Endpoint { node: at(to), port: "text".into() },
            order: 0,
        };
        let port =
            |name: &str, n: usize| TechniquePort { name: name.into(), description: String::new(), node: at(n), port: "out".into(), port_type, key: None };
        let info = Technique {
            inputs: vec![port("Text", given)],
            outputs: vec![port("One", 2), port("Two", 3)],
            params: vec![TechniqueParam { name: "Find".into(), description: String::new(), node: at(set), param: "find".into(), key: None }],
            ..version(1, 1).technique_info().unwrap().clone()
        };
        Canvas::technique(CanvasId::from_bytes([first; 16]), "Say v1", info, nodes.into(), vec![wire(0, 0, 2), wire(1, 1, 3)]).unwrap()
    };
    let one = content(&made(10, false, 0, 2));
    let others = [(0, 3), (1, 2), (1, 3)].map(|(given, set)| content(&made(10, false, given, set)));
    assert!(!others.contains(&one), "the input or the setting is about the other output");
    assert_eq!(others.iter().collect::<BTreeSet<_>>().len(), 3);
    assert_eq!(one, content(&made(50, false, 0, 2)), "a copy has ids of its own");
    assert_eq!(one, content(&made(50, true, 0, 2)), "in any order");
}

/// A backup from a project that holds a copy of a version kept here has nothing else to restore.
#[test]
fn a_copy_in_a_backup_is_kept_not_different() {
    let ours = version(1, 1);
    let info = ours.technique_info().unwrap().clone();
    let mut node = ours.nodes().values().next().unwrap().clone();
    node.id = NodeId::from_bytes([0x44; 16]);
    let outputs = vec![TechniquePort { node: node.id, ..info.outputs[0].clone() }];
    let theirs = Canvas::technique(CanvasId::from_bytes([0x45; 16]), ours.title(), Technique { outputs, ..info }, vec![node], Vec::new()).unwrap();
    let store = MemoryLibrary::default();
    store.save(&serde_json::to_vec(&json!({"version": 1, "techniques": [ours]})).unwrap()).unwrap();
    let merged = restore(&store, &serde_json::to_vec(&json!({"version": 1, "techniques": [theirs]})).unwrap()).unwrap();
    assert_eq!((merged.added, merged.kept, merged.different), (0, 1, Vec::<String>::new()));
}
