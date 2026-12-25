//! Roles a share link gives a session (#121): what each may do to the document and its
//! discussions, and the share.link_* commands.
use crate::common;
use std::cell::RefCell;
use std::rc::Rc;

use nodecraft_engine::Session;
use nodecraft_engine::access::Access;
use nodecraft_engine::collab::{Collab, LINKS_SERVICE};
use nodecraft_sync::{Role, RoomId};
use nodecraft_types::{CommentId, ErrorKind};
use serde_json::{Value, json};

fn id(n: u8) -> CommentId {
    CommentId::from_bytes([n; 16])
}
fn note(n: u8, text: &str) -> Value {
    json!({"canvas": common::canvas(), "id": id(n), "text": text, "pos": {"x": 100, "y": 200}})
}
fn session(role: Role, name: &str) -> Session {
    let mut s = Session::new(common::project()).unwrap();
    s.set_access(Access::new(role, Some(name.into())).unwrap());
    s
}
fn thread(s: &Session, n: u8) -> nodecraft_graph::Comment {
    s.document().canvases()[&common::canvas()].comments()[&id(n)].clone()
}
fn forbidden(s: &mut Session, command: &str, params: Value) {
    assert_eq!(s.dispatch(command, &params).unwrap_err().kind, ErrorKind::Forbidden, "{command}");
}

#[test]
fn a_viewer_changes_nothing() {
    let mut s = session(Role::View, "Ana");
    let before = s.document().clone();
    forbidden(&mut s, "node.add", json!({"canvas": common::canvas(), "node": common::node(5)}));
    forbidden(&mut s, "node.remove", json!({"canvas": common::canvas(), "id": common::node_id(1)}));
    forbidden(&mut s, "comment.create", note(10, "Hmm"));
    assert_eq!(s.document(), &before);
}

#[test]
fn a_commenter_writes_discussions_in_their_name_and_nothing_else() {
    let mut s = session(Role::Comment, "Ana");
    forbidden(&mut s, "node.add", json!({"canvas": common::canvas(), "node": common::node(5)}));
    s.dispatch("comment.create", &note(10, "Lovely")).unwrap();
    assert_eq!(thread(&s, 10).author.as_deref(), Some("Ana"));
    s.dispatch("comment.reply", &json!({"canvas": common::canvas(), "id": id(10), "reply": id(11), "text": "Me again"})).unwrap();
    assert_eq!(thread(&s, 10).replies[0].author.as_deref(), Some("Ana"));
    // Undo takes back a discussion change, which a commenter may make.
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert!(thread(&s, 10).replies.is_empty());

    // Another person's thread: answer and resolve it, but not reword, move or delete it.
    let mut other = thread(&s, 10);
    other.id = id(20);
    other.author = Some("Bo".into());
    s.apply_remote(nodecraft_graph::Changeset::new(vec![nodecraft_graph::Change::PutComment { canvas: common::canvas(), comment: other }])).unwrap();
    forbidden(&mut s, "comment.edit", json!({"canvas": common::canvas(), "id": id(20), "text": "Mine"}));
    forbidden(&mut s, "comment.move", json!({"canvas": common::canvas(), "id": id(20), "pos": {"x": 0, "y": 0}}));
    forbidden(&mut s, "comment.remove", json!({"canvas": common::canvas(), "id": id(20)}));
    s.dispatch("comment.resolve", &json!({"canvas": common::canvas(), "id": id(20), "resolved": true})).unwrap();
    s.dispatch("comment.reply", &json!({"canvas": common::canvas(), "id": id(20), "reply": id(21), "text": "Agreed"})).unwrap_err();
    s.dispatch("comment.resolve", &json!({"canvas": common::canvas(), "id": id(20), "resolved": false})).unwrap();
    s.dispatch("comment.reply", &json!({"canvas": common::canvas(), "id": id(20), "reply": id(21), "text": "Agreed"})).unwrap();
    s.dispatch("comment.remove", &json!({"canvas": common::canvas(), "id": id(10)})).unwrap();
}

#[test]
fn an_editor_tidies_anyones_discussion_but_rewords_only_their_own() {
    let mut s = session(Role::Edit, "Cy");
    let mut other = nodecraft_graph::Comment::new(id(20), "Bo's", nodecraft_graph::Position { x: 0.0, y: 0.0 });
    other.author = Some("Bo".into());
    s.apply_remote(nodecraft_graph::Changeset::new(vec![nodecraft_graph::Change::PutComment { canvas: common::canvas(), comment: other }])).unwrap();
    forbidden(&mut s, "comment.edit", json!({"canvas": common::canvas(), "id": id(20), "text": "Cy's now"}));
    s.dispatch("comment.move", &json!({"canvas": common::canvas(), "id": id(20), "pos": {"x": 5, "y": 5}})).unwrap();
    s.dispatch("comment.remove", &json!({"canvas": common::canvas(), "id": id(20)})).unwrap();
    s.dispatch("node.add", &json!({"canvas": common::canvas(), "node": common::node(5)})).unwrap();
}

#[test]
fn a_discussion_on_a_removed_card_stays_and_comes_back_pinned_on_undo() {
    let mut s = Session::new(common::project()).unwrap();
    let mut pinned = note(10, "This card");
    pinned["node"] = json!(common::node_id(1));
    s.dispatch("comment.create", &pinned).unwrap();
    s.dispatch("node.remove", &json!({"canvas": common::canvas(), "id": common::node_id(1)})).unwrap();
    let kept = thread(&s, 10);
    assert_eq!(kept.node, None);
    assert_eq!(kept.text, "This card");
    s.dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(thread(&s, 10).node, Some(common::node_id(1)));
}

#[test]
fn share_links_are_managed_through_the_sharing_host() {
    let mut s = Session::new(common::project()).unwrap();
    let create = json!({"role": "comment", "name": "Ana"});
    assert_eq!(s.dispatch("share.link_create", &create).unwrap_err().kind, ErrorKind::Unsupported);
    for (command, params) in [
        ("share.link_create", json!({"role": "owner", "name": "Ana"})),
        ("share.link_create", json!({"role": "view", "name": " "})),
        ("share.link_update", json!({"id": "nope", "role": "view", "name": "Ana"})),
        ("share.link_revoke", json!({"id": "A".repeat(64)})),
    ] {
        assert_eq!(s.dispatch(command, &params).unwrap_err().kind, ErrorKind::InvalidInput, "{params}");
    }

    let collab = Rc::new(RefCell::new(Collab::share(&s, RoomId::from_bytes([5; 32])).unwrap()));
    let host = Rc::clone(&collab);
    s.register_host_service(LINKS_SERVICE, move |request| host.borrow_mut().links_request(request, 1_800_000_000)).unwrap();
    let before = s.revision();
    let made = s.dispatch("share.link_create", &create).unwrap();
    assert_eq!(made["key"].as_str().unwrap().len(), 64);
    assert_ne!(made["key"], made["id"]);
    let listed = s.dispatch("share.links", &json!({})).unwrap();
    assert_eq!(listed["links"], json!([{"id": made["id"], "role": "comment", "name": "Ana", "expires": null}]));
    let changed = s.dispatch("share.link_update", &json!({"id": made["id"], "role": "view", "name": "Ana", "expires": 1_900_000_000})).unwrap();
    assert_eq!(changed["role"], "view");
    s.dispatch("share.link_revoke", &json!({"id": made["id"]})).unwrap();
    assert_eq!(s.dispatch("share.link_revoke", &json!({"id": made["id"]})).unwrap_err().kind, ErrorKind::NotFound);
    // Links aren't part of the document.
    assert_eq!(s.revision(), before);
    let frames = collab.borrow_mut().publish(&s).unwrap();
    assert_eq!(frames.len(), 3);
}

#[test]
fn live_sharing_is_asked_of_the_host_with_a_checked_relay_and_link() {
    use nodecraft_engine::live_cmds::LIVE_SERVICE;
    let room = format!("ws://relay.example:7070/#room={}", "ab".repeat(32));
    let mut s = Session::new(common::project()).unwrap();
    for (command, params) in [
        ("share.start", json!({})),
        ("share.join", json!({"link": room})),
        ("share.resume", json!({})),
        ("share.stop", json!({})),
        ("share.status", json!({})),
        ("share.set_name", json!({"name": "Ana"})),
    ] {
        assert_eq!(s.dispatch(command, &params).unwrap_err().kind, ErrorKind::Unsupported, "{command}");
    }
    let asked = Rc::new(RefCell::new(Vec::new()));
    let host = Rc::clone(&asked);
    s.register_host_service(LIVE_SERVICE, move |request| {
        host.borrow_mut().push(request.clone());
        Ok(json!({"accepted": true}))
    })
    .unwrap();
    for (params, why) in
        [(json!({"relay": "http://relay.example"}), ErrorKind::InvalidInput), (json!({"relay": "ws://relay", "room": "x"}), ErrorKind::InvalidInput)]
    {
        assert_eq!(s.dispatch("share.start", &params).unwrap_err().kind, why, "{params}");
    }
    let bad = s.dispatch("share.join", &json!({"link": room.replace("#room", "#rooms")})).unwrap_err();
    assert!(!bad.message.contains(&"ab".repeat(8)), "{}", bad.message);
    s.dispatch("share.start", &json!({})).unwrap();
    s.dispatch("share.start", &json!({"relay": " ws://relay.example "})).unwrap();
    // Over TLS, from the browser (#699) and the desktop alike.
    s.dispatch("share.start", &json!({"relay": "wss://relay.example"})).unwrap();
    s.dispatch("share.join", &json!({"link": format!("  {room}\n")})).unwrap();
    s.dispatch("share.resume", &json!({})).unwrap();
    for bad in [json!({}), json!({"name": 3}), json!({"name": "two\nlines"}), json!({"name": "x".repeat(129)}), json!({"name": "Ana", "role": "owner"})] {
        assert_eq!(s.dispatch("share.set_name", &bad).unwrap_err().kind, ErrorKind::InvalidInput, "{bad}");
    }
    s.dispatch("share.set_name", &json!({"name": "  Ana "})).unwrap();
    s.dispatch("share.set_name", &json!({"name": "  "})).unwrap();
    s.dispatch("share.stop", &json!({})).unwrap();
    assert_eq!(
        *asked.borrow(),
        vec![
            json!({"op": "start", "relay": null}),
            json!({"op": "start", "relay": "ws://relay.example"}),
            json!({"op": "start", "relay": "wss://relay.example"}),
            json!({"op": "join", "link": room}),
            json!({"op": "resume"}),
            json!({"op": "name", "name": "Ana"}),
            json!({"op": "name", "name": null}),
            json!({"op": "stop"})
        ]
    );
}

#[test]
fn a_joiner_takes_up_the_shared_projects_id_unless_it_has_edits() {
    let id = nodecraft_types::ProjectId::from_bytes([9; 16]);
    let mut s = Session::new(common::project()).unwrap();
    s.adopt_joined(nodecraft_engine::collab::joining(id).unwrap()).unwrap();
    assert_eq!(s.document().id(), id);
    assert!(s.document().canvases().is_empty() && !s.can_undo());
    let mut edited = Session::new(common::project()).unwrap();
    edited.dispatch("node.add", &json!({"canvas": common::canvas(), "node": common::node(5)})).unwrap();
    assert_eq!(edited.adopt_joined(nodecraft_engine::collab::joining(id).unwrap()).unwrap_err().kind, ErrorKind::Conflict);
}

/// A joined project lives in memory (review item documents-i3): someone who may edit it writes it
/// with its media to a project file of their own, which opens as any does.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_joined_project_is_kept_as_a_copy_if_the_link_lets_its_holder_edit() {
    use nodecraft_types::{AssetRef, MediaMeta, Value as Param};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kept.ncraft");
    let copy = |overwrite: bool| json!({"path": path, "overwrite": overwrite});
    let mut s = session(Role::Owner, "Ana");
    let hash = s.import_asset(b"a file someone shared").unwrap();
    let mut card = common::node(5);
    card.params.insert("file".into(), Param::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() }));
    s.dispatch("node.add", &json!({"canvas": common::canvas(), "node": card})).unwrap();
    for (access, may) in [
        (Access::new(Role::View, None).unwrap(), false),
        (Access::new(Role::Comment, Some("Ana".into())).unwrap(), false),
        (Access::left(Role::Comment), false),
        (Access::new(Role::Edit, None).unwrap(), true),
        (Access::left(Role::Edit), true),
        (Access::owner(), true),
        // Only looking because the project needs a newer NodeCraft isn't the link's doing.
        (Access::owner().outdated(), true),
        (Access::new(Role::Edit, None).unwrap().outdated(), true),
        (Access::new(Role::View, None).unwrap().outdated(), false),
    ] {
        s.set_access(access.clone());
        assert_eq!(s.enabled("file.save_copy", &copy(true)).is_ok(), may, "{access:?}");
        if !may {
            forbidden(&mut s, "file.save_copy", copy(true));
            assert!(!path.exists());
        }
    }
    s.set_access(Access::owner());
    let before = (s.revision(), s.document().clone());
    let written = s.dispatch("file.save_copy", &copy(false)).unwrap();
    assert_eq!(written["bytes"].as_u64().unwrap(), std::fs::metadata(&path).unwrap().len());
    assert_eq!((s.revision(), s.document()), (before.0, &before.1), "the session goes on as it was");
    assert!(s.file_status().location.is_none());
    let kept = nodecraft_format::decode(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(kept.project, before.1);
    assert_eq!(kept.assets.get(&hash).unwrap(), b"a file someone shared");
    // A file already there stays unless asked.
    assert_eq!(s.dispatch("file.save_copy", &copy(false)).unwrap_err().kind, ErrorKind::Conflict);
    s.dispatch("file.save_copy", &copy(true)).unwrap();
    assert_eq!(s.dispatch("file.save_copy", &json!({"path": "kept.ncraft"})).unwrap_err().kind, ErrorKind::InvalidInput);
    // Nor over the project's own file, however its path is spelled: the session is writing there.
    s.attach_storage(Box::new(nodecraft_format::NativeStorage::new(dir.path().join("journal")).unwrap())).unwrap();
    let own = dir.path().join("own.ncraft");
    s.dispatch("file.save_as", &json!({"location": own})).unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    for spelled in [own.clone(), dir.path().join("sub").join("..").join("own.ncraft")] {
        assert_eq!(s.dispatch("file.save_copy", &json!({"path": spelled, "overwrite": true})).unwrap_err().kind, ErrorKind::Conflict);
    }
}
