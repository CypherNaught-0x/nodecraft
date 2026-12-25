use super::*;
use crate::Session;
use nodecraft_graph::Project;
use nodecraft_types::ProjectId;

const CANVAS: CanvasId = CanvasId::from_bytes([1; 16]);
fn id(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}
fn edge(n: u8) -> EdgeId {
    EdgeId::from_bytes([n; 16])
}
fn session(cards: &[(u8, &str)], wires: &[(u8, u8, &str)]) -> Session {
    let mut project = Project::new(ProjectId::from_bytes([75; 16]), "Media").unwrap();
    Change::AddCanvas { canvas: Canvas::new(CANVAS, "Canvas") }.apply(&mut project).unwrap();
    let mut s = Session::new(project).unwrap();
    for (n, kind) in cards {
        s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id(*n), "kind": kind, "pos": {"x": 0, "y": 0}})).unwrap();
    }
    for (n, to, port) in wires {
        let wire = json!({"id": edge(*n), "from": {"node": id(1), "port": "out"}, "to": {"node": id(*to), "port": port}, "order": 0});
        s.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": wire})).unwrap();
    }
    s
}
fn ask(from: u8) -> Json {
    json!({"canvas": CANVAS, "id": id(from), "convert": id(9), "edge": edge(9), "pos": {"x": 300, "y": 40}})
}
fn wires(s: &Session) -> BTreeMap<EdgeId, (NodeId, NodeId, u32)> {
    s.document().canvases()[&CANVAS].edges().values().map(|e| (e.id, (e.from.node, e.to.node, e.order))).collect()
}

#[test]
fn what_edits_the_video_gets_the_converted_one_and_the_rest_keeps_the_original() {
    let mut s = session(
        &[(1, "source.video"), (2, "video.trim"), (3, "video.timeline"), (4, nodecraft_nodes::export::ID)],
        &[(2, 2, "video"), (3, 3, "clips"), (4, 4, "video")],
    );
    let before = wires(&s);
    assert_eq!(conversion(&s.document().canvases()[&CANVAS], id(1)), None);
    s.enabled("video.convert", &ask(1)).unwrap();
    assert_eq!(s.dispatch("video.convert", &ask(1)).unwrap()["moved"], 2);
    let after = wires(&s);
    // The same connections, in their places, so that a Timeline's clips stay with them.
    assert_eq!(after[&edge(2)], (id(9), id(2), before[&edge(2)].2));
    assert_eq!(after[&edge(3)], (id(9), id(3), before[&edge(3)].2));
    assert_eq!(after[&edge(4)], before[&edge(4)], "a file written out is still the original");
    assert_eq!(after[&edge(9)].0, id(1), "linked to the original");
    assert_eq!(conversion(&s.document().canvases()[&CANVAS], id(1)), Some(id(9)));
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(wires(&s), before);
    assert!(!s.document().canvases()[&CANVAS].nodes().contains_key(&id(9)));
}

#[test]
fn a_video_is_converted_by_one_card_however_often_it_is_asked() {
    let mut s = session(&[(1, "source.video"), (2, "video.trim")], &[(2, 2, "video")]);
    s.dispatch("video.convert", &ask(1)).unwrap();
    let mut again = ask(1);
    again["convert"] = json!(id(8));
    again["edge"] = json!(edge(8));
    let before = (s.document().clone(), s.revision());
    s.enabled("video.convert", &again).unwrap();
    assert_eq!(s.dispatch("video.convert", &again).unwrap(), json!({"id": id(9), "moved": 0}));
    assert_eq!((s.document(), s.revision()), (&before.0, before.1), "nothing to do is no edit");

    // A card given the original since then gets the video that is already converted.
    s.dispatch("node.create", &json!({"canvas": CANVAS, "id": id(3), "kind": "video.trim", "pos": {"x": 0, "y": 0}})).unwrap();
    let wire = json!({"id": edge(3), "from": {"node": id(1), "port": "out"}, "to": {"node": id(3), "port": "video"}, "order": 0});
    s.dispatch("edge.connect", &json!({"canvas": CANVAS, "edge": wire})).unwrap();
    let keeps = |s: &Session| keeps_original(&s.document().canvases()[&CANVAS], s.kinds(), id(1));
    assert!(!keeps(&s));
    assert_eq!(s.dispatch("video.convert", &again).unwrap(), json!({"id": id(9), "moved": 1}));
    assert!(keeps(&s));
    let after = wires(&s);
    assert_eq!((after[&edge(3)].0, after[&edge(3)].1, after.len()), (id(9), id(3), 3));
    assert!(!s.document().canvases()[&CANVAS].nodes().contains_key(&id(8)));
}

#[test]
fn only_a_card_with_a_video_can_be_converted() {
    let mut s = session(&[(1, "source.video"), (2, "source.image"), (3, "video.convert")], &[]);
    assert!(s.dispatch("video.convert", &ask(2)).is_err());
    assert!(s.dispatch("video.convert", &ask(3)).is_err());
    assert!(s.dispatch("video.convert", &ask(8)).is_err());
    let mut far = ask(1);
    far["pos"]["x"] = json!(1e12);
    assert!(s.dispatch("video.convert", &far).is_err());
    assert_eq!(wires(&s).len(), 0);
}
