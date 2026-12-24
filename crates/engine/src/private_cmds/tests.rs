use super::*;
use crate::session::Session;
use nodecraft_graph::Canvas;
use nodecraft_types::{NodeId, ProjectId, TechniqueId, VersionId};

const C: CanvasId = CanvasId::from_bytes([1; 16]);
const D: CanvasId = CanvasId::from_bytes([2; 16]);

fn session() -> Session {
    let mut project = Project::new(ProjectId::from_bytes([8; 16]), "Canvases").unwrap();
    let canvases = [(C, "Main"), (D, "Notes")].map(|(id, title)| Change::AddCanvas { canvas: Canvas::new(id, title) });
    Changeset::new(canvases.into()).apply(&mut project).unwrap();
    Session::new(project).unwrap()
}

fn set(s: &mut Session, canvas: CanvasId, private: bool) -> Value {
    s.dispatch("canvas.set_private", &json!({"canvas": canvas, "private": private})).unwrap()
}

fn private(s: &Session, canvas: CanvasId) -> bool {
    s.document().canvases()[&canvas].is_private()
}

/// Publishes a one-card Technique from D as version `n`.
fn publish(s: &mut Session, n: u8) -> CanvasId {
    let published = CanvasId::from_bytes([0x70 + n; 16]);
    let (text, fields) = (NodeId::from_bytes([3; 16]), NodeId::from_bytes([4; 16]));
    if n == 1 {
        for (id, kind) in [(text, "source.text"), (fields, "text.replace")] {
            s.dispatch("node.create", &json!({"canvas": D, "id": id, "kind": kind, "pos": {"x": 0, "y": 0}})).unwrap();
        }
        s.dispatch("node.param_set", &json!({"canvas": D, "id": fields, "name": "find", "value": {"type": "text", "value": "a"}})).unwrap();
        let wire = json!({"id": nodecraft_types::EdgeId::from_bytes([5; 16]), "from": {"node": text, "port": "out"}, "to": {"node": fields, "port": "text"}, "order": 0});
        s.dispatch("edge.connect", &json!({"canvas": D, "edge": wire})).unwrap();
    }
    s.dispatch(
        "technique.publish",
        &json!({"canvas": D, "published": published, "seed": published, "technique": TechniqueId::from_bytes([0x7e; 16]), "name": "Swap",
            "inputs": [{"node": text, "name": "Text"}], "outputs": [{"node": fields, "name": "Result"}]}),
    )
    .unwrap();
    published
}

#[test]
fn a_technique_is_as_private_as_the_canvas_it_was_published_from() {
    let mut s = session();
    let first = publish(&mut s, 1);
    assert!(!private(&s, first));
    assert_eq!(set(&mut s, D, true), json!({"canvas": D, "private": true, "versions": 1}));
    assert!(private(&s, D) && private(&s, first) && !private(&s, C));
    // One published from it now holds copies of private cards.
    let second = publish(&mut s, 2);
    assert!(private(&s, second));
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(!s.document().canvases().contains_key(&second), "one step");
    // Both ways, and one step to undo.
    set(&mut s, D, false);
    assert!(!private(&s, D) && !private(&s, first));
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(private(&s, D) && private(&s, first));
    // A version can still be shared by itself; the canvas stays as it is.
    set(&mut s, first, false);
    assert!(private(&s, D) && !private(&s, first));
    // Asked again of the canvas, what differs follows.
    assert_eq!(set(&mut s, D, true)["versions"], 1);
    assert_eq!(set(&mut s, D, true)["versions"], 0);
}

#[test]
fn a_restored_version_shares_nothing_that_is_private_now() {
    let mut s = session();
    let first = VersionId::from_bytes([9; 16]);
    s.dispatch("version.save", &json!({"id": first, "name": "Open", "at_ms": 1})).unwrap();
    set(&mut s, D, true);
    let same = s.dispatch("version.restore", &json!({"id": first, "at_ms": 2})).unwrap_err();
    assert!(same.message.contains("which canvases are private"), "{}", same.message);
    s.dispatch("canvas.rename", &json!({"canvas": D, "title": "Ideas"})).unwrap();
    s.dispatch("version.restore", &json!({"id": first, "at_ms": 2})).unwrap();
    assert_eq!(s.document().canvases()[&D].title(), "Notes");
    assert!(private(&s, D));
    // Nor does restoring take back what is shared now.
    let second = VersionId::from_bytes([10; 16]);
    s.dispatch("version.save", &json!({"id": second, "name": "Closed", "at_ms": 3})).unwrap();
    set(&mut s, D, false);
    s.dispatch("canvas.rename", &json!({"canvas": D, "title": "Ideas"})).unwrap();
    s.dispatch("version.restore", &json!({"id": second, "at_ms": 4})).unwrap();
    assert!(!private(&s, D));
}

/// A canvas may have been made private after a version was kept, and then removed: nobody can tell
/// from the version, so in a live session what comes back is private until a person shares it.
#[test]
fn while_shared_live_what_a_restore_brings_back_is_private() {
    let mut s = session();
    let published = publish(&mut s, 1);
    let version = VersionId::from_bytes([9; 16]);
    s.dispatch("version.save", &json!({"id": version, "name": "Open", "at_ms": 1})).unwrap();
    let removed = |s: &mut Session| {
        s.dispatch("canvas.rename", &json!({"canvas": C, "title": "Changed"})).unwrap();
        s.dispatch("canvas.remove", &json!({"canvas": D})).unwrap();
    };
    let restore = |s: &mut Session, at: u64| s.dispatch("version.restore", &json!({"id": version, "at_ms": at})).unwrap();
    set(&mut s, D, true);
    removed(&mut s);
    s.swap_resource(Some(SharedLive));
    assert_eq!(restore(&mut s, 2)["private"], json!([D]));
    assert!(private(&s, D) && private(&s, published) && !private(&s, C), "what is here stays as it is");
    assert_eq!(s.document().canvases()[&C].title(), "Main");
    // One step back and forth, and neither shares it.
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(!s.document().canvases().contains_key(&D));
    s.dispatch("edit.redo", &json!({})).unwrap();
    assert!(private(&s, D));
    // The person can still share it, with its Technique, once asked.
    s.swap_resource(Some(MayShare));
    set(&mut s, D, false);
    s.swap_resource::<MayShare>(None);
    assert!(!private(&s, D) && !private(&s, published));

    // Not shared live, it comes back as it was kept: the person sees what is shared before it is.
    s.swap_resource::<SharedLive>(None);
    removed(&mut s);
    assert_eq!(restore(&mut s, 3)["private"], json!([]));
    assert!(!private(&s, D));
}

#[test]
fn while_shared_live_an_undo_or_redo_never_shares_a_private_canvas_unasked() {
    let mut s = session();
    set(&mut s, D, true);
    // Not shared: the flag goes back and forth like anything else.
    s.dispatch("edit.undo", &json!({})).unwrap();
    s.dispatch("edit.redo", &json!({})).unwrap();
    s.swap_resource(Some(SharedLive));
    assert_eq!(s.step_would_share(false), [D]);
    let before = s.document().clone();
    let refused = s.dispatch("edit.undo", &json!({})).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Conflict);
    assert!(refused.message.contains("Notes"), "{}", refused.message);
    assert_eq!(s.document(), &before);
    assert!(s.can_undo(), "the step stays to be taken once the person says so");
    s.swap_resource(Some(MayShare));
    s.dispatch("edit.undo", &json!({})).unwrap();
    s.swap_resource::<MayShare>(None);
    assert!(!private(&s, D));
    // Making it private again shares nothing.
    assert!(s.step_would_share(true).is_empty());
    s.dispatch("edit.redo", &json!({})).unwrap();
    set(&mut s, D, false);
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(private(&s, D));
    assert_eq!(s.step_would_share(true), [D]);
    assert_eq!(s.dispatch("edit.redo", &json!({})).unwrap_err().kind, ErrorKind::Conflict);
    // A canvas removed and put back was private, and is.
    s.dispatch("canvas.remove", &json!({"canvas": D})).unwrap();
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(private(&s, D));
}
