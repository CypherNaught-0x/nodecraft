use super::*;
use crate::Mirror;
use crate::{Grant, OWNER_NAME, Person, Presence, Role};
use nodecraft_graph::{Canvas, Change, Changeset, Project};
use nodecraft_types::{CanvasId, ProjectId};

fn project() -> Project {
    let mut project = Project::new(ProjectId::from_bytes([1; 16]), "Shared").unwrap();
    Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(CanvasId::from_bytes([2; 16]), "Main") }]).apply(&mut project).unwrap();
    project
}

/// What `out` says with each peer's frame its own.
fn flat(out: Vec<Out>) -> Vec<Out> {
    out.into_iter().flat_map(Out::apart).collect()
}

/// `out` without who came and went, which every other peer is always told.
fn but_people(out: Vec<Out>) -> Vec<Out> {
    out.into_iter().filter(|o| !matches!(o, Out::Send(_, Frame::Person(_) | Frame::Gone(_)))).collect()
}

fn sent(out: &[Out], to: Peer) -> Vec<&Frame> {
    out.iter()
        .filter_map(|o| match o {
            Out::Send(peer, frame) | Out::Close(peer, frame) if *peer == to => Some(frame),
            Out::Share(peers, frame) if peers.contains(&to) => Some(&**frame),
            _ => None,
        })
        .collect()
}

#[test]
fn a_late_joiner_gets_what_the_first_peer_shared() {
    let mut room = Room::new();
    let (sharer, _) = Mirror::share(&project()).unwrap();
    // The sharer joins, is asked what it has, and answers with all of it.
    let out = room.join(1);
    let [Frame::Step1(sv)] = sent(&out, 1)[..] else { panic!("{out:?}") };
    let update = sharer.update_for(sv).unwrap();
    assert!(room.handle(1, Frame::Step2(update)).is_empty());
    // A second peer joins later and asks.
    room.join(2);
    let mut joiner = Mirror::join();
    let out = room.handle(2, Frame::Step1(joiner.state_vector().unwrap()));
    let [Frame::Step2(update)] = sent(&out, 2)[..] else { panic!("{out:?}") };
    joiner.receive(update).unwrap();
    assert_eq!(joiner.materialize().unwrap().unwrap().project, project());
}

#[test]
fn updates_go_to_everyone_else() {
    let mut room = Room::new();
    for peer in 1..=3 {
        room.join(peer);
    }
    let (_, update) = Mirror::share(&project()).unwrap();
    let out = flat(room.handle(2, Frame::Update(update.clone())));
    assert_eq!(out, vec![Out::Send(1, Frame::Update(update.clone())), Out::Send(3, Frame::Update(update))]);
}

#[test]
fn an_asset_goes_from_who_has_it_to_who_asked() {
    let mut room = Room::new();
    room.join(1);
    room.join(2);
    let bytes = b"image".to_vec();
    let hash = *blake3::hash(&bytes).as_bytes();
    // Peer 2 asks; the room has nothing, so it asks the others.
    let out = room.handle(2, Frame::AssetGet(vec![hash]));
    assert_eq!(out, vec![Out::Send(1, Frame::AssetGet(vec![hash]))]);
    // Peer 1 sends it; it goes on to peer 2, and the room keeps it for the next to ask.
    let out = flat(room.handle(1, Frame::AssetPut { hash, bytes: bytes.clone() }));
    assert_eq!(out, vec![Out::Send(2, Frame::AssetPut { hash, bytes: bytes.clone() })]);
    room.join(3);
    let out = flat(room.handle(3, Frame::AssetGet(vec![hash])));
    assert_eq!(out, vec![Out::Send(3, Frame::AssetPut { hash, bytes })]);
}

#[test]
fn a_bad_frame_or_a_stranger_is_turned_away() {
    let mut room = Room::new();
    room.join(1);
    assert!(matches!(room.handle(1, Frame::Update(vec![0xff, 0xff, 0xff]))[..], [Out::Close(1, Frame::Refused(_))]));
    assert!(room.is_empty());
    assert!(matches!(room.handle(9, Frame::Step1(Vec::new()))[..], [Out::Close(9, _)]));
    for peer in 0..(MAX_PEERS as u64) {
        room.join(peer);
    }
    assert!(matches!(room.join(99)[..], [Out::Close(99, _)]));
}

#[test]
fn a_newcomer_is_asked_for_what_someone_still_waits_on() {
    let mut room = Room::new();
    room.join(1);
    room.join(2);
    let bytes = b"image".to_vec();
    let hash = *blake3::hash(&bytes).as_bytes();
    // Peer 2 asks; peer 1, who had it, leaves without answering.
    room.handle(2, Frame::AssetGet(vec![hash]));
    let _ = room.leave(1);
    // Peer 3 comes with it, is asked, and it goes on to peer 2.
    let out = room.join(3);
    assert!(out.contains(&Out::Send(3, Frame::AssetGet(vec![hash]))), "{out:?}");
    assert_eq!(flat(room.handle(3, Frame::AssetPut { hash, bytes: bytes.clone() })), vec![Out::Send(2, Frame::AssetPut { hash, bytes })]);
}

fn part(total: u64, offset: u64, len: usize) -> Frame {
    Frame::AssetPart { hash: [3; 32], total, offset, bytes: vec![1; len] }
}

#[test]
fn parts_go_in_order_from_one_sender_to_who_asked() {
    let mut room = Room::new();
    for peer in 1..=3 {
        room.join(peer);
    }
    let out = room.handle(3, Frame::AssetGet(vec![[3; 32]]));
    assert_eq!(out.len(), 2, "both others are asked: {out:?}");
    // Both send the first part; the asker takes peer 1's, and only peer 1's after that.
    let (p, total) = (PART_BYTES as u64, PART_BYTES as u64 + 10);
    assert_eq!(flat(room.handle(1, part(total, 0, PART_BYTES))), vec![Out::Send(3, part(total, 0, PART_BYTES))]);
    assert!(room.handle(2, part(total, 0, PART_BYTES)).is_empty());
    assert!(room.handle(2, part(total, p, 10)).is_empty());
    // A part out of order isn't passed on.
    assert!(room.handle(1, part(total, p + 5, 5)).is_empty());
    // The asker asks for more of its sender alone, from where it asked to before.
    let ask = Frame::AssetFrom { hash: [3; 32], offset: p, len: 10 };
    assert_eq!(room.handle(3, ask.clone()), vec![Out::Send(1, ask)]);
    assert!(room.handle(3, Frame::AssetFrom { hash: [3; 32], offset: 0, len: 10 }).is_empty());
    assert_eq!(flat(room.handle(1, part(total, p, 10))), vec![Out::Send(3, part(total, p, 10))]);
    // Whole: nobody waits any more, and the room kept none of it.
    assert!(room.wanted.is_empty());
    assert!(room.assets.is_empty());
}

#[test]
fn asking_again_for_the_whole_starts_it_over() {
    let mut room = Room::new();
    for peer in 1..=3 {
        room.join(peer);
    }
    room.handle(3, Frame::AssetGet(vec![[3; 32]]));
    room.handle(1, part(100, 0, 40));
    // The asker let it go, and asks again: the first part is passed on once more, from anyone.
    assert_eq!(room.handle(3, Frame::AssetGet(vec![[3; 32]])).len(), 2);
    assert!(room.handle(1, part(100, 40, 60)).is_empty());
    assert_eq!(flat(room.handle(2, part(100, 0, 40))), vec![Out::Send(3, part(100, 0, 40))]);
}

#[test]
fn an_asker_cannot_ask_for_more_than_it_takes() {
    let mut room = Room::new();
    room.join(1);
    room.handle(1, Frame::LinkPut { hash: [9; 32], grant: grant(Role::View, "Ana") });
    room.join_link(2, [9; 32], 0);
    let w = WINDOW_BYTES;
    // A first ask is passed on, capped at a window.
    assert_eq!(
        room.handle(2, Frame::AssetFrom { hash: [3; 32], offset: 5 * w, len: 3 * w }),
        vec![Out::Send(1, Frame::AssetFrom { hash: [3; 32], offset: 5 * w, len: w })]
    );
    // Others not following on, or past two windows ahead of what came, are not.
    for offset in [0, w, 7 * w] {
        assert!(room.handle(2, Frame::AssetFrom { hash: [3; 32], offset, len: 1 }).is_empty(), "{offset}");
    }
    assert_eq!(room.handle(2, Frame::AssetFrom { hash: [3; 32], offset: 6 * w, len: w }).len(), 1);
    assert!(room.handle(2, Frame::AssetFrom { hash: [3; 32], offset: 7 * w, len: 1 }).is_empty());
}

#[test]
fn when_a_sender_leaves_the_others_are_asked_for_the_rest() {
    let mut room = Room::new();
    for peer in 1..=3 {
        room.join(peer);
    }
    room.handle(3, Frame::AssetGet(vec![[3; 32]]));
    room.handle(1, part(100, 0, 40));
    let again = Frame::AssetFrom { hash: [3; 32], offset: 40, len: 60 };
    assert_eq!(but_people(room.leave(1)), vec![Out::Send(2, again)]);
    // Peer 2 sends from there on, and its parts reach the asker.
    assert_eq!(flat(room.handle(2, part(100, 40, 60))), vec![Out::Send(3, part(100, 40, 60))]);
    assert!(room.wanted.is_empty());
}

#[test]
fn a_bad_copy_is_asked_of_everyone_else_and_its_sender_is_not_heard_again() {
    let mut room = Room::new();
    for peer in 1..=4 {
        room.join(peer);
    }
    room.handle(4, Frame::AssetGet(vec![[3; 32]]));
    room.handle(1, part(100, 0, 40));
    room.handle(1, part(100, 40, 60));
    // Peer 4 says the copy it took from peer 1 is bad: the others are asked from the start.
    assert_eq!(room.handle(4, Frame::AssetBad([3; 32])), vec![Out::Send(2, Frame::AssetGet(vec![[3; 32]])), Out::Send(3, Frame::AssetGet(vec![[3; 32]]))]);
    assert!(room.handle(1, part(100, 0, 40)).is_empty());
    // Asked for whole again, peer 1 still isn't heard; another's copy is.
    room.handle(4, Frame::AssetGet(vec![[3; 32]]));
    assert!(room.handle(1, part(100, 0, 40)).is_empty());
    assert_eq!(flat(room.handle(2, part(100, 0, 40))), vec![Out::Send(4, part(100, 0, 40))]);
    // When that sender leaves, the rest isn't asked of peer 1.
    assert_eq!(but_people(room.leave(2)), vec![Out::Send(3, Frame::AssetFrom { hash: [3; 32], offset: 40, len: 60 })]);
    // Nor does an ask for more go to it.
    room.handle(4, Frame::AssetGet(vec![[3; 32]]));
    assert_eq!(
        room.handle(4, Frame::AssetFrom { hash: [3; 32], offset: PART_BYTES as u64, len: 10 }),
        vec![Out::Send(3, Frame::AssetFrom { hash: [3; 32], offset: PART_BYTES as u64, len: 10 })]
    );
    // A bad copy whose sender isn't known is asked of everyone left.
    room.sent.clear();
    room.wanted.clear();
    assert_eq!(room.handle(4, Frame::AssetBad([3; 32])), vec![Out::Send(1, Frame::AssetGet(vec![[3; 32]])), Out::Send(3, Frame::AssetGet(vec![[3; 32]]))]);
}

#[test]
fn a_bad_copy_whose_sender_left_is_asked_of_the_rest_from_the_start() {
    let mut room = Room::new();
    for peer in 1..=3 {
        room.join(peer);
    }
    room.handle(3, Frame::AssetGet(vec![[3; 32]]));
    room.handle(1, part(100, 0, 40));
    // The sender leaves before the asker's report: the rest was asked of peer 2, but the asker
    // has dropped what it had, so the report starts it over.
    assert_eq!(but_people(room.leave(1)), vec![Out::Send(2, Frame::AssetFrom { hash: [3; 32], offset: 40, len: 60 })]);
    assert_eq!(room.handle(3, Frame::AssetBad([3; 32])), vec![Out::Send(2, Frame::AssetGet(vec![[3; 32]]))]);
    assert_eq!(flat(room.handle(2, part(100, 0, 40))), vec![Out::Send(3, part(100, 0, 40))]);
}

#[test]
fn with_nobody_else_to_ask_a_bad_copy_is_given_up() {
    let mut room = Room::new();
    room.join(1);
    room.join(2);
    room.handle(2, Frame::AssetGet(vec![[3; 32]]));
    room.handle(1, part(100, 0, 100));
    assert_eq!(room.handle(2, Frame::AssetBad([3; 32])), vec![Out::Send(2, Frame::AssetBad([3; 32]))]);
    assert!(room.wanted.is_empty());
}

#[test]
fn a_newcomer_is_asked_for_the_rest_nobody_sends() {
    let mut room = Room::new();
    room.join(1);
    room.join(3);
    room.handle(3, Frame::AssetGet(vec![[3; 32]]));
    room.handle(1, part(100, 0, 40));
    // The only one who had it leaves; nobody is left to ask.
    assert!(but_people(room.leave(1)).is_empty());
    let out = room.join(2);
    assert!(out.contains(&Out::Send(2, Frame::AssetFrom { hash: [3; 32], offset: 40, len: 60 })), "{out:?}");
    assert!(!out.iter().any(|o| matches!(o, Out::Send(_, Frame::AssetGet(_)))), "{out:?}");
}

#[test]
fn only_an_editor_sends_parts_and_a_stretch_is_capped() {
    let mut room = Room::new();
    room.join(1);
    room.handle(1, Frame::LinkPut { hash: [9; 32], grant: grant(Role::View, "Ana") });
    room.join_link(2, [9; 32], 0);
    room.handle(1, Frame::AssetGet(vec![[3; 32]]));
    assert!(room.handle(2, part(10, 0, 4)).is_empty());
    // An ask past the most an asset may be is no frame at all.
    assert!(Frame::AssetFrom { hash: [3; 32], offset: crate::MAX_SHARED_ASSET_BYTES, len: 1 }.encode().is_err());
}

fn grant(role: Role, name: &str) -> Grant {
    Grant { role, name: name.into(), expires: None }
}

/// A room the owner (peer 1) has shared the project in, with one link of each role.
fn shared() -> (Room, Mirror) {
    let mut room = Room::new();
    let (owner, update) = Mirror::share(&project()).unwrap();
    room.join(1);
    room.handle(1, Frame::Step2(update));
    for (n, role, name) in [(1, Role::View, "Vi"), (2, Role::Comment, "Cy"), (3, Role::Edit, "Ed")] {
        assert!(room.handle(1, Frame::LinkPut { hash: [n; 32], grant: grant(role, name) }).is_empty());
    }
    (room, owner)
}

fn thread(author: &str) -> nodecraft_graph::Comment {
    let mut comment = nodecraft_graph::Comment::new(nodecraft_types::CommentId::from_bytes([7; 16]), "Here", nodecraft_graph::Position { x: 1.0, y: 2.0 });
    comment.author = Some(author.into());
    comment
}

fn put(seq: u64, base: Option<nodecraft_graph::Comment>, comment: Option<nodecraft_graph::Comment>) -> Frame {
    Frame::CommentPut {
        seq,
        canvas: CanvasId::from_bytes([2; 16]),
        id: nodecraft_types::CommentId::from_bytes([7; 16]),
        base: base.map(Box::new),
        comment: comment.map(Box::new),
    }
}

#[test]
fn a_link_lets_its_holder_in_with_its_role_and_only_while_it_lasts() {
    let (mut room, _) = shared();
    // A viewer is told its role and isn't asked for a document.
    assert_eq!(but_people(room.join_link(10, [1; 32], 0)), vec![Out::Send(10, Frame::Welcome { role: Role::View, name: Some("Vi".into()) })]);
    // An editor is asked, as the owner is.
    let out = room.join_link(11, [3; 32], 0);
    assert!(matches!(sent(&out, 11)[..], [Frame::Welcome { role: Role::Edit, .. }, Frame::Step1(_), Frame::Person(_), Frame::Person(_)]), "{out:?}");
    // An unknown link, or one that has run out, gets nobody in.
    assert!(matches!(room.join_link(12, [9; 32], 0)[..], [Out::Close(12, Frame::Refused(_))]));
    room.handle(1, Frame::LinkPut { hash: [4; 32], grant: Grant { expires: Some(100), ..grant(Role::View, "Late") } });
    assert!(matches!(but_people(room.join_link(13, [4; 32], 99))[..], [Out::Send(13, Frame::Welcome { .. })]));
    assert!(matches!(room.join_link(14, [4; 32], 100)[..], [Out::Close(14, _)]));
    // When it runs out, whoever is in through it is put out, and the link is gone.
    assert_eq!(but_people(room.expire(100)), vec![Out::Close(13, Frame::Refused("the share link has expired".into()))]);
    assert!(room.grant(&[4; 32]).is_none());
}

#[test]
fn a_viewer_or_commenter_cannot_write_the_document_or_manage_links() {
    let (mut room, owner) = shared();
    let update = owner.update_for(&[0]).unwrap();
    for (peer, link) in [(10, [1; 32]), (11, [2; 32])] {
        room.join_link(peer, link, 0);
        assert!(matches!(but_people(room.handle(peer, Frame::Update(update.clone())))[..], [Out::Close(p, Frame::Refused(_))] if p == peer));
        room.join_link(peer, link, 0);
        assert!(matches!(but_people(room.handle(peer, Frame::LinkRevoke([3; 32])))[..], [Out::Close(..)]));
        room.join_link(peer, link, 0);
        // Its media is dropped, and nobody asks it for any.
        assert!(room.handle(peer, Frame::AssetPut { hash: *blake3::hash(b"x").as_bytes(), bytes: b"x".to_vec() }).is_empty());
    }
    let out = room.handle(1, Frame::AssetGet(vec![[5; 32]]));
    assert!(out.is_empty(), "{out:?}");
    // An editor can't manage links either.
    room.join_link(12, [3; 32], 0);
    assert!(matches!(but_people(room.handle(12, Frame::LinkPut { hash: [6; 32], grant: grant(Role::Edit, "Me") }))[..], [Out::Close(12, _)]));
    // Nor can a link make anyone the owner.
    assert!(matches!(but_people(room.handle(1, Frame::LinkPut { hash: [6; 32], grant: grant(Role::Owner, "Me") }))[..], [Out::Close(1, _)]));
}

#[test]
fn revoking_or_changing_a_link_puts_its_holders_out() {
    let (mut room, _) = shared();
    room.join_link(10, [1; 32], 0);
    room.join_link(11, [1; 32], 0);
    room.join_link(12, [2; 32], 0);
    let out = but_people(room.handle(1, Frame::LinkRevoke([1; 32])));
    assert_eq!(out.len(), 2, "{out:?}");
    assert!(out.iter().all(|o| matches!(o, Out::Close(10 | 11, Frame::Refused(_)))));
    assert!(matches!(room.join_link(10, [1; 32], 0)[..], [Out::Close(10, _)]));
    // The same terms again change nothing; new ones put the holder out to come back on them.
    assert!(room.handle(1, Frame::LinkPut { hash: [2; 32], grant: grant(Role::Comment, "Cy") }).is_empty());
    assert!(matches!(but_people(room.handle(1, Frame::LinkPut { hash: [2; 32], grant: grant(Role::View, "Cy") }))[..], [Out::Close(12, _)]));
}

#[test]
fn a_commenters_discussion_is_checked_written_and_sent_to_everyone() {
    let (mut room, mut owner) = shared();
    room.join_link(10, [2; 32], 0);
    // Under another's name: refused, and nothing written, but the commenter stays.
    assert!(matches!(&room.handle(10, put(1, None, Some(thread("Ed"))))[..], [Out::Send(10, Frame::CommentDone { seq: 1, refused: Some(_) })]));
    let out = flat(room.handle(10, put(2, None, Some(thread("Cy")))));
    let [Out::Send(1, Frame::Update(update)), Out::Send(10, Frame::Update(_)), Out::Send(10, Frame::CommentDone { seq: 2, refused: None })] = &out[..] else {
        panic!("{out:?}")
    };
    owner.receive(update).unwrap();
    let project = owner.materialize().unwrap().unwrap().project;
    let comment = project.canvases().values().next().unwrap().comments().values().next().unwrap();
    assert_eq!(comment.author.as_deref(), Some("Cy"));
    // Putting the same again changes nothing, and is still acknowledged.
    assert_eq!(room.handle(10, put(3, None, Some(thread("Cy")))), vec![Out::Send(10, Frame::CommentDone { seq: 3, refused: None })]);
    // An editor writes discussions in the document instead.
    room.join_link(11, [3; 32], 0);
    assert!(matches!(but_people(room.handle(11, put(4, None, Some(thread("Ed")))))[..], [Out::Close(11, _)]));
}

#[test]
fn a_long_session_of_replaced_text_doesnt_fill_the_room() {
    let canvas = CanvasId::from_bytes([2; 16]);
    let card = nodecraft_types::NodeId::from_bytes([3; 16]);
    let mut project = project();
    Changeset::new(vec![Change::AddNode { canvas, node: nodecraft_graph::Node::new(card, "text") }]).apply(&mut project).unwrap();
    let (mut sharer, update) = Mirror::share(&project).unwrap();
    let mut room = Room::new();
    room.limit = 1 << 20;
    room.join(1);
    room.join(2);
    assert!(room.handle(1, Frame::Update(update)).len() == 1);
    // Twenty times the room's size, each edit replacing the last: all of it is taken.
    for n in 0..80u32 {
        let text = format!("{n:08}").repeat(32 << 10);
        Changeset::new(vec![Change::SetParam { canvas, id: card, name: "prompt".into(), value: Some(nodecraft_types::Value::Text(text)) }])
            .apply(&mut project)
            .unwrap();
        let update = sharer.publish(&project).unwrap().unwrap();
        let out = flat(room.handle(1, Frame::Update(update)));
        assert!(matches!(out[..], [Out::Send(2, Frame::Update(_))]), "edit {n}: {out:?}");
    }
    assert!(room.held() <= room.limit);
    // Text that stays is still counted: the room fills, and says so.
    let mut room = Room::new();
    room.limit = 1 << 20;
    room.join(1);
    let everything = sharer.update_for(&Mirror::join().state_vector().unwrap()).unwrap();
    assert!(room.handle(1, Frame::Step2(everything)).is_empty());
    let refused = (0..8u8).find_map(|n| {
        let card = nodecraft_types::NodeId::from_bytes([10 + n; 16]);
        let mut node = nodecraft_graph::Node::new(card, "text");
        node.params.insert("prompt".into(), nodecraft_types::Value::Text("x".repeat(256 << 10)));
        Changeset::new(vec![Change::AddNode { canvas, node }]).apply(&mut project).unwrap();
        let update = sharer.publish(&project).unwrap().unwrap();
        room.handle(1, Frame::Update(update)).into_iter().find(|out| matches!(out, Out::Close(1, Frame::Refused(_))))
    });
    assert!(matches!(refused, Some(Out::Close(1, Frame::Refused(why))) if why == "the room has grown too large"));
}

#[test]
fn a_room_measured_close_to_full_measures_again_before_refusing() {
    let canvas = CanvasId::from_bytes([2; 16]);
    let mut project = project();
    let (mut sharer, update) = Mirror::share(&project).unwrap();
    let mut room = Room::new();
    room.limit = 1 << 20;
    room.join(1);
    assert!(room.handle(1, Frame::Update(update)).is_empty());
    // Text that stays, up to nine tenths of the room.
    let card = nodecraft_types::NodeId::from_bytes([3; 16]);
    let mut node = nodecraft_graph::Node::new(card, "text");
    node.params.insert("prompt".into(), nodecraft_types::Value::Text("x".repeat(900 << 10)));
    Changeset::new(vec![Change::AddNode { canvas, node }]).apply(&mut project).unwrap();
    let out = room.handle(1, Frame::Update(sharer.publish(&project).unwrap().unwrap()));
    assert!(out.is_empty(), "{out:?}");
    // It is taken away, and more comes in than was left: the room measures, and takes it.
    Changeset::new(vec![Change::RemoveNode { canvas, id: card }]).apply(&mut project).unwrap();
    assert!(room.handle(1, Frame::Update(sharer.publish(&project).unwrap().unwrap())).is_empty());
    let card = nodecraft_types::NodeId::from_bytes([4; 16]);
    let mut node = nodecraft_graph::Node::new(card, "text");
    node.params.insert("prompt".into(), nodecraft_types::Value::Text("y".repeat(300 << 10)));
    Changeset::new(vec![Change::AddNode { canvas, node }]).apply(&mut project).unwrap();
    let out = room.handle(1, Frame::Update(sharer.publish(&project).unwrap().unwrap()));
    assert!(out.is_empty(), "{out:?}");
}

fn here(x: f32) -> Presence {
    Presence { canvas: Some(CanvasId::from_bytes([2; 16])), cursor: Some([x, 0.0]), selection: Vec::new() }
}

#[test]
fn where_each_peer_is_goes_to_the_others_under_the_name_the_relay_knows() {
    let (mut room, _) = shared();
    // Whoever comes in is there for the others at once, though it hasn't said where it is, and
    // is told who is there.
    let nowhere = |peer, name: &str, role| Frame::Person(Box::new(Person { peer, name: name.into(), role, presence: Presence::default(), link: None }));
    let out = room.join_link(10, [1; 32], 0);
    assert_eq!(sent(&out, 1), [&nowhere(10, "Vi", Role::View)]);
    assert_eq!(sent(&out, 10)[1..], [&nowhere(1, OWNER_NAME, Role::Owner)]);
    // The owner moves: the viewer hears it as "Owner".
    let owner = Person { peer: 1, name: OWNER_NAME.into(), role: Role::Owner, presence: here(1.0), link: None };
    assert_eq!(room.handle(1, Frame::Presence(here(1.0))), vec![Out::Send(10, Frame::Person(Box::new(owner.clone())))]);
    // The same place again sends nothing.
    assert!(room.handle(1, Frame::Presence(here(1.0))).is_empty());
    // A viewer may say where it is too, under its link's name.
    let viewer = Person { peer: 10, name: "Vi".into(), role: Role::View, presence: here(2.0), link: None };
    assert_eq!(room.handle(10, Frame::Presence(here(2.0))), vec![Out::Send(1, Frame::Person(Box::new(viewer.clone())))]);
    // A newcomer is told where everyone already is.
    let out = room.join_link(11, [2; 32], 0);
    let told = sent(&out, 11);
    assert!(told.contains(&&Frame::Person(Box::new(owner))) && told.contains(&&Frame::Person(Box::new(viewer))), "{out:?}");
    // A peer that leaves is gone for the others; so is one that never said where it was.
    let mut gone = room.leave(10);
    gone.sort_by_key(|o| format!("{o:?}"));
    assert_eq!(gone, vec![Out::Send(1, Frame::Gone(10)), Out::Send(11, Frame::Gone(10))]);
    assert_eq!(room.leave(11), vec![Out::Send(1, Frame::Gone(11))]);
}

#[test]
fn a_bad_presence_or_a_relay_frame_from_a_peer_is_refused() {
    let (mut room, _) = shared();
    room.join_link(10, [1; 32], 0);
    room.handle(10, Frame::Presence(here(2.0)));
    let nowhere = Presence { cursor: Some([f32::NAN, 0.0]), ..here(0.0) };
    let out = room.handle(10, Frame::Presence(nowhere));
    assert_eq!(out, vec![Out::Close(10, Frame::Refused("the presence isn't readable".into())), Out::Send(1, Frame::Gone(10))]);
    for frame in [Frame::Gone(1), Frame::Person(Box::new(Person { peer: 2, name: "Me".into(), role: Role::Owner, presence: here(0.0), link: None }))] {
        room.join_link(10, [1; 32], 0);
        assert!(matches!(but_people(room.handle(10, frame))[..], [Out::Close(10, Frame::Refused(_))]));
    }
}

#[test]
fn a_revoked_link_holder_who_was_shown_is_gone_for_the_rest() {
    let (mut room, _) = shared();
    room.join_link(10, [1; 32], 0);
    room.handle(10, Frame::Presence(here(2.0)));
    let out = room.handle(1, Frame::LinkRevoke([1; 32]));
    assert_eq!(out, vec![Out::Close(10, Frame::Refused("the share link was revoked".into())), Out::Send(1, Frame::Gone(10))]);
}

#[test]
fn a_link_holder_who_was_shown_is_gone_for_the_rest_when_the_link_runs_out() {
    let (mut room, _) = shared();
    room.handle(1, Frame::LinkPut { hash: [4; 32], grant: Grant { expires: Some(100), ..grant(Role::View, "Late") } });
    room.join_link(10, [4; 32], 0);
    room.handle(10, Frame::Presence(here(2.0)));
    let out = room.expire(100);
    assert_eq!(out, vec![Out::Close(10, Frame::Refused("the share link has expired".into())), Out::Send(1, Frame::Gone(10))]);
}

/// A room stored by a relay and restored after a restart (#1068) holds the same document, links
/// and assets; what doesn't check out is left out, and an unreadable document refuses the room.
#[test]
fn a_restored_room_holds_what_was_stored_and_nothing_that_does_not_check_out() {
    let mut room = Room::new();
    let (sharer, _) = Mirror::share(&project()).unwrap();
    room.join(1);
    let update = sharer.update_for(&Mirror::join().state_vector().unwrap()).unwrap();
    room.handle(1, Frame::Step2(update));
    room.handle(1, Frame::LinkPut { hash: [9; 32], grant: grant(Role::Comment, "Ana") });
    let bytes = b"image".to_vec();
    let hash = *blake3::hash(&bytes).as_bytes();
    room.handle(1, Frame::AssetPut { hash, bytes: bytes.clone() });
    let document = room.document().unwrap();
    let links: Vec<([u8; 32], Grant)> = room.links().map(|(hash, grant)| (*hash, grant.clone())).collect();
    let assets: Vec<([u8; 32], Vec<u8>)> = room.assets().map(|(hash, bytes)| (*hash, bytes.to_vec())).collect();
    assert_eq!(links.len(), 1);
    assert_eq!(assets.len(), 1);

    // An owner bad link and a tampered asset are dropped; the rest comes back.
    let owner = Grant { role: Role::Owner, name: "Mallory".into(), expires: None };
    let tampered = ([3; 32], b"not what it says".to_vec());
    let mut restored = Room::restore(&[document], links.into_iter().chain([([4; 32], owner)]), assets.into_iter().chain([tampered])).unwrap();
    assert!(restored.is_empty(), "nobody is in a restored room");
    assert_eq!(restored.links().map(|(hash, _)| *hash).collect::<Vec<_>>(), vec![[9; 32]]);
    assert_eq!(restored.assets().map(|(hash, _)| *hash).collect::<Vec<_>>(), vec![hash]);
    assert_eq!(restored.grant(&[9; 32]).map(|grant| grant.role), Some(Role::Comment));
    // A late joiner through the link gets the whole project.
    let out = restored.join_link(2, [9; 32], 0);
    assert!(matches!(sent(&out, 2).first(), Some(Frame::Welcome { role: Role::Comment, .. })), "{out:?}");
    let mut joiner = Mirror::join();
    restored.join(3);
    let out = restored.handle(3, Frame::Step1(joiner.state_vector().unwrap()));
    let [Frame::Step2(update)] = sent(&out, 3)[..] else { panic!("{out:?}") };
    joiner.receive(update).unwrap();
    assert_eq!(joiner.materialize().unwrap().unwrap().project, project());
    let out = flat(restored.handle(3, Frame::AssetGet(vec![hash])));
    assert_eq!(out, vec![Out::Send(3, Frame::AssetPut { hash, bytes })]);

    // A document that isn't an update refuses the room; an empty one is a new room.
    assert!(Room::restore(&[b"not an update"], [], []).is_err());
    assert!(Room::restore(&[Vec::new()], [], []).is_ok_and(|room| room.links().next().is_none()));
}

/// What a room's log gives between two looks is all that changed in it, whoever changed it: with
/// the document as it was, it makes the document as it is.
#[test]
fn the_updates_since_the_last_look_make_up_the_rest_of_the_document() {
    let mut room = Room::new();
    room.keep_log();
    room.join(1);
    let (mut sharer, update) = Mirror::share(&project()).unwrap();
    room.handle(1, Frame::Step2(update.clone()));
    let first = room.take_log().unwrap();
    let [update_frame] = &first[..] else { panic!("{first:?}") };
    assert_eq!(**update_frame, Frame::Update(update));
    assert_eq!(room.take_log(), Some(Vec::new()), "nothing changed since");

    let canvas = CanvasId::from_bytes([2; 16]);
    let mut edited = project();
    let node = nodecraft_graph::Node::new(nodecraft_types::NodeId::from_bytes([5; 16]), "text");
    Change::AddNode { canvas, node }.apply(&mut edited).unwrap();
    let update = sharer.publish(&edited).unwrap().unwrap();
    let held = room.held();
    let out = room.handle(1, Frame::Update(update));
    assert!(out.is_empty(), "nobody else is there");
    assert!(room.held() > held);
    room.handle(1, Frame::LinkPut { hash: [9; 32], grant: grant(Role::Comment, "Ana") });
    room.join_link(2, [9; 32], 0);
    let comment = thread("Ana");
    let out = room.handle(2, Frame::CommentPut { seq: 1, canvas, id: comment.id, base: None, comment: Some(Box::new(comment)) });
    assert!(out.iter().any(|o| matches!(o, Out::Send(2, Frame::CommentDone { refused: None, .. }))), "{out:?}");
    // What a peer that has it all sends on coming back is nothing to note.
    room.handle(1, Frame::Step2(vec![0, 0]));
    let second = room.take_log().unwrap();
    assert_eq!(second.len(), 2, "the edit and the comment");
    let updates: Vec<Vec<u8>> = first
        .iter()
        .chain(&second)
        .map(|frame| match &**frame {
            Frame::Update(update) => update.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    let shown = |room: &Room| {
        let mut mirror = Mirror::join();
        mirror.receive(&room.document().unwrap()).unwrap();
        mirror.materialize().unwrap().unwrap().project
    };
    let restored = Room::restore(&updates, [], []).unwrap();
    assert_eq!(shown(&restored), shown(&room));
    assert!(shown(&restored).canvases()[&canvas].comments().len() == 1);
}

/// A log grown past what the room may hold is let go, and says so once; without one asked for
/// there is none.
#[test]
fn a_log_with_gaps_is_never_passed_off_as_whole() {
    let mut room = Room::new();
    room.join(1);
    let (_, update) = Mirror::share(&project()).unwrap();
    room.handle(1, Frame::Update(update.clone()));
    assert_eq!(room.take_log(), None, "it was never kept");
    room.keep_log();
    room.limit = update.len() * 3 / 2;
    for _ in 0..4 {
        // The same again adds nothing to the document, but is another update to note.
        room.merged = 0;
        room.handle(1, Frame::Update(update.clone()));
    }
    assert!(room.held() < update.len() * 3, "what the log can't use isn't held");
    assert_eq!(room.take_log(), None);
    assert_eq!(room.take_log(), Some(Vec::new()), "from here on it is whole again");
}

/// A room answers an ask for what it keeps with one shared copy, however often the ask names it.
#[test]
fn an_asset_named_many_times_in_one_ask_is_sent_once_and_not_copied() {
    let mut room = Room::new();
    room.join(1);
    let bytes = b"image".to_vec();
    let hash = *blake3::hash(&bytes).as_bytes();
    room.handle(1, Frame::AssetPut { hash, bytes });
    room.join(2);
    let out = room.handle(2, Frame::AssetGet(vec![hash; 4096]));
    let [Out::Share(to, first)] = &out[..] else { panic!("{} answers", out.len()) };
    assert_eq!(to[..], [2]);
    let again = room.handle(1, Frame::AssetGet(vec![hash]));
    let [Out::Share(_, second)] = &again[..] else { panic!("{again:?}") };
    assert!(Arc::ptr_eq(first, second), "both are the room's one copy");
}

/// An asset sent again reaches whoever still waits for it as the copy the room keeps.
#[test]
fn an_asset_sent_again_is_passed_on_as_the_rooms_own_copy() {
    let mut room = Room::new();
    for peer in 1..=2 {
        room.join(peer);
    }
    let bytes = b"image".to_vec();
    let hash = *blake3::hash(&bytes).as_bytes();
    room.handle(1, Frame::AssetPut { hash, bytes: bytes.clone() });
    room.handle(2, Frame::AssetFrom { hash, offset: 0, len: 5 });
    let out = room.handle(1, Frame::AssetPut { hash, bytes });
    let [Out::Share(to, sent)] = &out[..] else { panic!("{out:?}") };
    assert_eq!(to[..], [2]);
    let kept = room.assets().next().unwrap().1.frame();
    assert!(Arc::ptr_eq(sent, &kept));
}

#[test]
fn an_update_for_many_peers_is_one_copy() {
    let mut room = Room::new();
    for peer in 1..=MAX_PEERS as u64 {
        room.join(peer);
    }
    let (_, update) = Mirror::share(&project()).unwrap();
    let out = room.handle(1, Frame::Update(update));
    assert!(matches!(&out[..], [Out::Share(peers, _)] if peers.len() == MAX_PEERS - 1), "{}", out.len());
}

#[test]
fn one_peer_asking_for_what_nobody_has_leaves_the_others_asks_alone() {
    let mut room = Room::new();
    for peer in 1..=3 {
        room.join(peer);
    }
    let made_up = |n: u32| *blake3::hash(&n.to_le_bytes()).as_bytes();
    let flood: Vec<[u8; 32]> = (0..MAX_WANTED as u32).map(made_up).collect();
    assert_eq!(room.handle(2, Frame::AssetGet(flood.clone())).len(), 2, "both others are asked");
    // The same again isn't passed on again, and past its most the peer's asks go nowhere.
    assert!(room.handle(2, Frame::AssetGet(flood)).is_empty());
    assert!(room.handle(2, Frame::AssetGet(vec![[7; 32]])).is_empty());
    // Another peer's ask still is.
    assert_eq!(room.handle(3, Frame::AssetGet(vec![[7; 32]])).len(), 2);
}

#[test]
fn a_great_many_tiny_assets_count_toward_the_room() {
    let mut room = Room::new();
    room.join(1);
    let before = room.held();
    for n in 0..100u32 {
        let bytes = n.to_le_bytes().to_vec();
        room.handle(1, Frame::AssetPut { hash: *blake3::hash(&bytes).as_bytes(), bytes });
    }
    assert!(room.held() - before >= 100 * ASSET_COST);
}

#[test]
fn a_room_is_blank_until_something_is_shared_in_it_and_takes_no_more_than_it_is_let() {
    let mut room = Room::new();
    room.join(1);
    assert!(room.is_blank());
    room.handle(1, Frame::Presence(Presence::default()));
    assert!(room.is_blank());
    room.limit_to(1 << 20);
    let bytes = vec![7; 600 << 10];
    let hash = *blake3::hash(&bytes).as_bytes();
    room.handle(1, Frame::AssetPut { hash, bytes });
    assert!(!room.is_blank());
    // Past what it is let, media still goes to the others but isn't kept.
    let bytes = vec![8; 600 << 10];
    room.handle(1, Frame::AssetPut { hash: *blake3::hash(&bytes).as_bytes(), bytes });
    assert_eq!(room.assets().count(), 1);
}

#[test]
fn someone_with_the_room_id_is_called_what_they_say_and_shown_as_an_owner() {
    let (mut room, _) = shared();
    for (peer, name, called) in [(2, Some("Ana"), "Ana"), (3, None, OWNER_NAME), (4, Some("  "), OWNER_NAME), (5, Some("a\u{7}b"), OWNER_NAME)] {
        room.join_as(peer, name.map(Into::into), false);
        let out = flat(room.handle(peer, Frame::Presence(here(1.0))));
        let [Frame::Person(person)] = sent(&out, 1)[..] else { panic!("{out:?}") };
        assert_eq!((person.name.as_str(), person.role), (called, Role::Owner));
    }
}

#[test]
fn a_link_taken_back_does_not_come_back_from_another_window() {
    let (mut room, _) = shared();
    let link = [7; 32];
    let terms = grant(Role::Edit, "Ana");
    room.handle(1, Frame::LinkPut { hash: link, grant: terms.clone() });
    room.handle(1, Frame::LinkRevoke(link));
    room.join(2);
    assert!(room.handle(2, Frame::LinkPut { hash: link, grant: terms }).is_empty());
    assert_eq!(room.grant(&link), None);
    // What it remembers is bounded, and forgets the oldest first.
    for n in 0..=MAX_REVOKED {
        let mut hash = [0; 32];
        hash[..8].copy_from_slice(&n.to_le_bytes());
        room.handle(1, Frame::LinkRevoke(hash));
    }
    assert_eq!(room.revoked.len(), MAX_REVOKED);
}

/// Which link someone came by is for the owners, and of those only for one that reads it.
#[test]
fn only_an_owner_who_reads_it_is_told_which_link_someone_came_by() {
    let (mut room, _) = shared();
    // Peer 1 owns the room with a NodeCraft from before this.
    room.join_as(2, Some("Kim".into()), true);
    room.join_link(3, [2; 32], 0);
    let link_told = |out: &[Out], to: Peer| -> Vec<Option<String>> {
        let person = |frame: &&Frame| if let Frame::Person(person) = frame { Some(person.link.clone()) } else { None };
        sent(out, to).iter().filter_map(person).collect()
    };
    let vi = Some("01".repeat(32));
    let entered = room.join_link(10, [1; 32], 0);
    let moved = flat(room.handle(10, Frame::Presence(here(1.0))));
    for (peer, told) in [(1, None), (2, vi.clone()), (3, None)] {
        assert_eq!(link_told(&entered, peer), std::slice::from_ref(&told), "{peer}, on entry");
        assert_eq!(link_told(&moved, peer), [told], "{peer}, on moving");
    }
    // Whoever comes later hears the same of who is there; an owner came by no link.
    let mut told = link_told(&room.join_as(4, None, true), 4);
    told.sort();
    assert_eq!(told, [None, None, vi, Some("02".repeat(32))]);
    assert!(link_told(&room.join_as(5, None, false), 5).iter().all(Option::is_none));
}

/// A relay that lets an empty room go, or restarts, still knows what was taken back.
#[test]
fn a_link_taken_back_does_not_come_back_after_the_room_was_restored() {
    let (mut room, _) = shared();
    room.handle(1, Frame::LinkRevoke([1; 32]));
    let links: Vec<([u8; 32], Grant)> = room.links().map(|(hash, grant)| (*hash, grant.clone())).collect();
    let revoked: Vec<[u8; 32]> = room.revoked().copied().collect();
    assert_eq!(revoked, [[1; 32]]);
    // Even if what was stored names it among the links that let people in.
    let links = links.into_iter().chain([([1; 32], grant(Role::View, "Vi"))]);
    let mut restored = Room::restore(&[room.document().unwrap()], links, []).unwrap().with_revoked(revoked);
    assert!(restored.grant(&[1; 32]).is_none() && restored.grant(&[2; 32]).is_some());
    restored.join(1);
    restored.handle(1, Frame::LinkPut { hash: [1; 32], grant: grant(Role::View, "Vi") });
    assert!(matches!(restored.join_link(2, [1; 32], 0)[..], [Out::Close(2, Frame::Refused(_))]));
}
