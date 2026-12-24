use super::*;
use nodecraft_graph::{Canvas, Change, Changeset, Node};
use nodecraft_sync::Role;
use nodecraft_sync::{Out, Peer, Room};
use nodecraft_types::{AssetRef, CanvasId, CommentId, MediaMeta, NodeId, Value};
use serde_json::json;
use std::collections::BTreeMap;

fn canvas() -> CanvasId {
    CanvasId::from_bytes([2; 16])
}
fn nid(n: u8) -> NodeId {
    NodeId::from_bytes([n; 16])
}
fn room_id() -> RoomId {
    RoomId::from_bytes([5; 32])
}
fn cid(n: u8) -> CommentId {
    CommentId::from_bytes([n; 16])
}
/// The relay's clock, in seconds since 1970.
const NOW: u64 = 1_800_000_000;

struct Person {
    id: Peer,
    collab: Collab,
    session: Option<Session>,
}

/// A room and the people in it, passing frames in memory as the relay would.
struct Net {
    room: Room,
    people: Vec<Person>,
    queue: Vec<Out>,
    /// Why each person who was put out, or gave up, left.
    ended: BTreeMap<Peer, String>,
    /// Whoever the relay couldn't take for now: they come back by themselves.
    away: Vec<Person>,
    /// Where joiners keep their projects, when they keep them on disk and so take large assets.
    disk: Option<std::path::PathBuf>,
}

impl Net {
    fn new() -> Self {
        Self { room: Room::new(), people: Vec::new(), queue: Vec::new(), ended: BTreeMap::new(), away: Vec::new(), disk: None }
    }

    fn enter(&mut self, mut person: Person) {
        let id = person.id;
        match person.collab.hello() {
            Frame::Hello { name, links, .. } => self.queue.extend(self.room.join_as(id, name, links)),
            Frame::HelloLink { link, .. } => self.queue.extend(self.room.join_link(id, link.hash(), NOW)),
            other => panic!("not a first frame: {other:?}"),
        }
        // A sharer answers the room's question (and sends its links); a joiner starts empty.
        let sent = person.session.as_ref().map(|session| person.collab.publish(session).unwrap()).unwrap_or_default();
        assert!(sent.iter().all(|frame| matches!(frame, Frame::LinkPut { .. } | Frame::LinkRevoke(_))));
        self.people.push(person);
        for frame in sent {
            self.queue.extend(self.room.handle(id, frame));
        }
        self.settle();
    }

    /// Asks person `id`'s share links service, as the host would.
    fn links(&mut self, id: Peer, request: serde_json::Value) -> Result<serde_json::Value, Error> {
        let answer = self.people.iter_mut().find(|p| p.id == id).unwrap().collab.links_request(&request, NOW);
        self.settle();
        answer
    }

    /// Person `id`'s connection drops, with whatever was on its way to them.
    fn drop_out(&mut self, id: Peer) -> Person {
        let gone = self.room.leave(id);
        self.queue.extend(gone);
        self.queue = std::mem::take(&mut self.queue).into_iter().flat_map(Out::apart).collect();
        self.queue.retain(|out| !matches!(out, Out::Send(to, _) | Out::Close(to, _) if *to == id));
        let at = self.people.iter().position(|p| p.id == id).unwrap();
        self.people.remove(at)
    }

    fn collab(&mut self, id: Peer) -> &mut Collab {
        &mut self.people.iter_mut().find(|p| p.id == id).unwrap().collab
    }

    fn person(&self, id: Peer) -> &Person {
        self.people.iter().find(|p| p.id == id).unwrap()
    }

    /// Delivers every frame until nobody has anything more to send.
    fn settle(&mut self) {
        for _ in 0..64 {
            let mut sent = Vec::new();
            for out in std::mem::take(&mut self.queue).into_iter().flat_map(Out::apart) {
                let (Out::Send(to, frame) | Out::Close(to, frame)) = out else { continue };
                let Some(person) = self.people.iter_mut().find(|p| p.id == to) else { continue };
                match person.collab.receive(frame) {
                    Ok(replies) => sent.extend(replies.into_iter().map(|reply| (to, reply))),
                    Err(error) => {
                        self.ended.insert(to, error.to_string());
                        let gone = self.room.leave(to);
                        self.queue.extend(gone);
                        if let Some(at) = self.people.iter().position(|p| p.id == to) {
                            let person = self.people.remove(at);
                            if error.kind == ErrorKind::Busy {
                                self.away.push(person);
                            }
                        }
                    }
                }
            }
            for person in &mut self.people {
                if person.session.is_none()
                    && let Some(id) = person.collab.project_id().unwrap()
                {
                    person.session = Some(match &self.disk {
                        Some(dir) => on_disk(joining(id).unwrap(), &dir.join(person.id.to_string())),
                        None => Session::new(joining(id).unwrap()).unwrap(),
                    });
                }
                if let Some(session) = &mut person.session {
                    for frame in person.collab.settle(session).unwrap() {
                        sent.push((person.id, frame));
                    }
                }
            }
            if sent.is_empty() && self.queue.is_empty() {
                return;
            }
            for (from, frame) in sent {
                // Every frame goes over the wire, as bytes.
                let frame = Frame::decode(&frame.encode().unwrap()).unwrap();
                self.queue.extend(self.room.handle(from, frame));
            }
        }
        panic!("the room never went quiet");
    }

    fn session(&mut self, id: Peer) -> &mut Session {
        self.people.iter_mut().find(|p| p.id == id).and_then(|p| p.session.as_mut()).unwrap()
    }
}

/// A session whose project has one card showing a file.
fn sharer() -> (Session, AssetRef) {
    let mut session = Session::new(empty()).unwrap();
    let hash = session.import_asset(b"not really a png").unwrap();
    let asset = AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() };
    let mut card = Node::new(nid(1), "text");
    card.params.insert("image".into(), Value::Media(asset.clone()));
    session.apply_remote(Changeset::new(vec![Change::AddNode { canvas: canvas(), node: card }])).unwrap();
    (session, asset)
}

/// A project with one empty canvas.
fn empty() -> nodecraft_graph::Project {
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([1; 16]), "Shared").unwrap();
    Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(canvas(), "Main") }]).apply(&mut project).unwrap();
    project
}

/// A session of `project` that keeps its assets on disk under `dir`, as the desktop's do.
fn on_disk(project: nodecraft_graph::Project, dir: &std::path::Path) -> Session {
    std::fs::create_dir_all(dir).unwrap();
    let snapshot = nodecraft_format::Snapshot { project, assets: Default::default(), epoch: 0 };
    Session::with_storage(snapshot, Box::new(nodecraft_format::NativeStorage::new(dir.join("recovery")).unwrap())).unwrap()
}

fn add(session: &mut Session, n: u8) {
    session.dispatch("node.add", &json!({"canvas": canvas(), "node": Node::new(nid(n), "text")})).unwrap();
}

#[test]
fn three_people_end_with_one_project_and_its_images() {
    let (session, asset) = sharer();
    let mut net = Net::new();
    let collab = Collab::share(&session, room_id()).unwrap();
    net.enter(Person { id: 1, collab, session: Some(session) });
    net.enter(Person { id: 2, collab: Collab::join(room_id()), session: None });
    let first = net.session(1).document().clone();
    assert_eq!(net.session(2).document(), &first);
    assert_eq!(net.session(2).assets().get(&asset.hash), Some(&b"not really a png"[..]));

    // Both add a card at once; both keep both.
    add(net.session(1), 5);
    add(net.session(2), 6);
    net.settle();
    let both = net.session(1).document().clone();
    assert_eq!(net.session(2).document(), &both);
    assert!([5, 6].iter().all(|n| both.canvases()[&canvas()].nodes().contains_key(&nid(*n))));

    // Undo is each person's own: person 2 takes back only their card.
    net.session(2).dispatch("edit.undo", &json!({})).unwrap();
    net.settle();
    let nodes = net.session(1).document().canvases()[&canvas()].nodes().keys().copied().collect::<Vec<_>>();
    assert_eq!(nodes, vec![nid(1), nid(5)]);
    assert!(net.session(1).can_undo());

    // Someone who comes later gets all of it, the image too, even with its sharer gone.
    let _ = net.room.leave(1);
    net.people.retain(|p| p.id != 1);
    net.enter(Person { id: 3, collab: Collab::join(room_id()), session: None });
    let second = net.session(2).document().clone();
    assert_eq!(net.session(3).document(), &second);
    assert!(net.session(3).assets().contains(&asset.hash));
}

#[test]
fn a_session_of_another_project_is_refused() {
    let (session, _) = sharer();
    let mut collab = Collab::share(&session, room_id()).unwrap();
    let (_, update) = Mirror::share(&nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([9; 16]), "").unwrap()).unwrap();
    let mut joiner = Collab::join(room_id());
    joiner.receive(Frame::Update(update)).unwrap();
    let mut session = session;
    assert!(joiner.settle(&mut session).is_err());
    assert!(collab.receive(Frame::Refused("bye".into())).is_err());
}

#[test]
fn a_card_waits_for_its_image_and_nothing_else_does() {
    let (mut session, asset) = sharer();
    add(&mut session, 2);
    let mut a = Collab::share(&session, room_id()).unwrap();
    let mut b = Collab::join(room_id());
    let _ = b.hello();
    // The handshake, by hand: b says what it has, a sends the rest.
    let replies = b.receive(Frame::Step1(Mirror::join().state_vector().unwrap())).unwrap();
    let Some(Frame::Step1(b_has)) = replies.into_iter().nth(1) else { panic!("b asks back") };
    let Some(Frame::Step2(everything)) = a.receive(Frame::Step1(b_has)).unwrap().into_iter().next() else { panic!("a answers") };
    b.receive(Frame::Step2(everything)).unwrap();
    let mut joined = Session::new(joining(b.project_id().unwrap().unwrap()).unwrap()).unwrap();

    // The image hasn't come: card 2 is in, card 1 waits, and b asks for the image once.
    let sent = b.settle(&mut joined).unwrap();
    assert_eq!(sent, vec![Frame::AssetGet(vec![*asset.hash.as_bytes()])]);
    let cards = joined.document().canvases()[&canvas()].nodes().keys().copied().collect::<Vec<_>>();
    assert_eq!(cards, vec![nid(2)]);
    assert!(b.settle(&mut joined).unwrap().is_empty());

    // It comes; card 1 follows.
    assert!(a.receive(Frame::AssetGet(vec![*asset.hash.as_bytes()])).unwrap().is_empty());
    let put = a.publish(&session).unwrap();
    assert!(matches!(&put[..], [Frame::AssetPut { .. }]));
    for frame in put {
        b.receive(frame).unwrap();
    }
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert_eq!(joined.document(), session.document());
}

/// A session with a card for each of `images`, and a joiner that has heard of the cards.
fn shown_to_a_joiner(images: &[Vec<u8>]) -> (Session, Collab, Session) {
    let mut session = Session::new(empty()).unwrap();
    let cards = images.iter().zip(1..).map(|(bytes, n)| {
        let asset = AssetRef { hash: session.import_asset(bytes).unwrap(), mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() };
        let mut card = Node::new(nid(n), "text");
        card.params.insert("image".into(), Value::Media(asset));
        Change::AddNode { canvas: canvas(), node: card }
    });
    let cards = Changeset::new(cards.collect());
    session.apply_remote(cards).unwrap();
    let (_, everything) = Mirror::share(session.document()).unwrap();
    let mut joiner = Collab::join(room_id());
    let _ = joiner.hello();
    joiner.receive(Frame::Step2(everything)).unwrap();
    let joined = Session::new(joining(session.document().id()).unwrap()).unwrap();
    (session, joiner, joined)
}

fn asked(frames: Vec<Frame>) -> Vec<Blake3> {
    frames.into_iter().flat_map(|frame| if let Frame::AssetGet(hashes) = frame { hashes } else { panic!("{frame:?}") }).map(Blake3::from_bytes).collect()
}

/// Asked for all at once, the images of a large project are more than a relay keeps waiting for
/// one peer, which it then lets go of.
#[test]
fn a_joiner_asks_for_a_few_images_at_a_time_and_gets_them_all() {
    let images: Vec<Vec<u8>> = (0..12u8).map(|n| vec![n; 300 << 10]).collect();
    let (session, mut b, mut joined) = shown_to_a_joiner(&images);
    let mut on_way: std::collections::VecDeque<Blake3> = asked(b.settle(&mut joined).unwrap()).into();
    assert_eq!(b.waiting_for_assets(), 12);
    let mut came = 0;
    while let Some(hash) = on_way.pop_front() {
        assert!(on_way.len() < 4, "{} on their way", on_way.len() + 1);
        let bytes = session.assets().get(&hash).unwrap().to_vec();
        came += 1;
        // The next is asked for as one comes, whether or not the session is settled meanwhile.
        on_way.extend(asked(b.receive(Frame::AssetPut { hash: *hash.as_bytes(), bytes }).unwrap()));
        if came % 3 == 0 {
            on_way.extend(asked(b.settle(&mut joined).unwrap()));
        }
    }
    assert_eq!(came, 12, "each asked for once");
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert_eq!(joined.document(), session.document());
    assert_eq!(b.waiting_for_assets(), 0);
}

#[test]
fn many_small_images_are_asked_for_more_at_a_time() {
    let images: Vec<Vec<u8>> = (0..40u8).map(|n| vec![n; 100]).collect();
    let (session, mut b, mut joined) = shown_to_a_joiner(&images);
    let mut on_way = asked(b.settle(&mut joined).unwrap());
    let mut rounds = 0;
    while !on_way.is_empty() {
        rounds += 1;
        for hash in std::mem::take(&mut on_way) {
            let bytes = session.assets().get(&hash).unwrap().to_vec();
            on_way.extend(asked(b.receive(Frame::AssetPut { hash: *hash.as_bytes(), bytes }).unwrap()));
        }
    }
    assert!(rounds <= 4, "{rounds} round trips");
    b.settle(&mut joined).unwrap();
    assert_eq!(joined.document(), session.document());
}

/// Has `b` try again every couple of seconds, as its host does while some images wait, until it
/// has something to say. How many times it did before.
fn until_it_doubts(b: &mut Collab) -> usize {
    (0..20)
        .find(|_| {
            assert!(b.puts_off());
            b.retry_put_off()
        })
        .expect("never asks for more")
}

#[track_caller]
fn ask_for_the_document(frames: Vec<Frame>) {
    assert!(matches!(&frames[..], [Frame::Step1(_)]), "{frames:?}");
}

/// The relay's answer to `b`, who has all of `session`'s document.
fn nothing_new(session: &Session, b: &Collab) -> Frame {
    let (mirror, _) = Mirror::share(session.document()).unwrap();
    Frame::Step2(mirror.update_for(&b.mirror.state_vector().unwrap()).unwrap())
}

/// Images that are only slow aren't taken for ones nobody has: however long the first ones take,
/// no more are asked for on top than a relay lets wait for one peer.
#[test]
fn slow_images_are_waited_for_before_more_are_asked_for() {
    let images: Vec<Vec<u8>> = (0..12u8).map(|n| vec![n; 300 << 10]).collect();
    let (session, mut b, mut joined) = shown_to_a_joiner(&images);
    let mut on_way: std::collections::VecDeque<Blake3> = asked(b.settle(&mut joined).unwrap()).into();
    assert_eq!(on_way.len(), 4);

    // A host that sees part of one come says so, and there is no doubt.
    for _ in 0..60 {
        b.arriving();
        assert!(!b.retry_put_off());
        assert!(b.settle(&mut joined).unwrap().is_empty());
    }

    // One that doesn't, as the browser, asks the relay once, and then waits for its answer: that
    // is behind the images.
    until_it_doubts(&mut b);
    ask_for_the_document(b.settle(&mut joined).unwrap());
    let quietly = |b: &mut Collab, joined: &mut Session| {
        for _ in 0..60 {
            assert!(!b.retry_put_off());
            assert!(b.settle(joined).unwrap().is_empty(), "asks for more on top");
        }
    };
    quietly(&mut b, &mut joined);
    let mut answer = Some(nothing_new(&session, &b));
    let mut came = 0;
    while let Some(hash) = on_way.pop_front() {
        let bytes = session.assets().get(&hash).unwrap().to_vec();
        came += 1;
        on_way.extend(asked(b.receive(Frame::AssetPut { hash: *hash.as_bytes(), bytes }).unwrap()));
        assert!(on_way.len() <= 4, "{} on their way", on_way.len());
        // The answer, after images that came: it says nothing of those asked for since.
        if came == 4 {
            assert!(b.receive(answer.take().unwrap()).unwrap().is_empty());
            assert!(b.settle(&mut joined).unwrap().is_empty());
        }
    }
    assert_eq!(came, 12, "each asked for once");
    b.settle(&mut joined).unwrap();
    assert_eq!(joined.document(), session.document());
}

/// On a new connection the relay may still be sending the document when images are asked for: its
/// answer isn't the one to a later ask.
#[test]
fn an_answer_still_to_come_is_not_taken_for_a_later_one() {
    let images: Vec<Vec<u8>> = (0..12u8).map(|n| vec![n; 100]).collect();
    let (session, mut b, mut joined) = shown_to_a_joiner(&images);
    let _ = b.hello();
    let replies = b.receive(Frame::Step1(Mirror::join().state_vector().unwrap())).unwrap();
    assert!(matches!(&replies[1], Frame::Step1(_)));
    let first = asked(b.settle(&mut joined).unwrap().into_iter().filter(|frame| matches!(frame, Frame::AssetGet(_))).collect());
    assert_eq!(first.len(), 4);
    for _ in 0..60 {
        assert!(!b.retry_put_off(), "the document may be what is slow");
    }
    let answer = nothing_new(&session, &b);
    assert!(b.receive(answer).unwrap().is_empty(), "that was the ask of the hello");
    until_it_doubts(&mut b);
    ask_for_the_document(b.settle(&mut joined).unwrap());
}

/// Images nobody in the room has any more hold up the others only for a while.
#[test]
fn images_nobody_has_do_not_keep_the_others_from_being_asked_for() {
    let images: Vec<Vec<u8>> = (0..12u8).map(|n| vec![n; 100]).collect();
    let (session, mut b, mut joined) = shown_to_a_joiner(&images);
    let first = asked(b.settle(&mut joined).unwrap());
    assert_eq!(first.len(), 4);
    // None of them comes. The host tries again every couple of seconds while some wait.
    let tries = until_it_doubts(&mut b);
    assert!(tries > 4, "waits for a slow one first");
    // The relay is asked for the document; its answer says that nothing was waiting there.
    ask_for_the_document(b.settle(&mut joined).unwrap());
    let next = asked(b.receive(nothing_new(&session, &b)).unwrap());
    assert_eq!(next.len(), 8, "all the rest");
    assert!(next.iter().all(|hash| !first.contains(hash)));
    for hash in next {
        let bytes = session.assets().get(&hash).unwrap().to_vec();
        assert!(b.receive(Frame::AssetPut { hash: *hash.as_bytes(), bytes }).unwrap().is_empty());
    }
    b.settle(&mut joined).unwrap();
    assert_eq!(joined.document().canvases()[&canvas()].nodes().len(), 8);
    // One that was only slow is still taken.
    let late = first[0];
    b.receive(Frame::AssetPut { hash: *late.as_bytes(), bytes: session.assets().get(&late).unwrap().to_vec() }).unwrap();
    b.settle(&mut joined).unwrap();
    assert_eq!(joined.document().canvases()[&canvas()].nodes().len(), 9);
}

fn note(n: u8, text: &str) -> serde_json::Value {
    json!({"canvas": canvas(), "id": cid(n), "text": text, "pos": {"x": 10, "y": 20}})
}

fn reply(root: u8, n: u8, text: &str) -> serde_json::Value {
    json!({"canvas": canvas(), "id": cid(root), "reply": cid(n), "text": text})
}

/// The owner, sharing, with a link for Ana in `role`; Ana is person 2.
fn with_link(role: &str) -> (Net, serde_json::Value) {
    let (session, _) = sharer();
    let mut net = Net::new();
    let collab = Collab::share(&session, room_id()).unwrap();
    net.enter(Person { id: 1, collab, session: Some(session) });
    let link = net.links(1, json!({"op": "create", "role": role, "name": "Ana"})).unwrap();
    let key: LinkKey = link["key"].as_str().unwrap().parse().unwrap();
    net.enter(Person { id: 2, collab: Collab::join_link(key), session: None });
    (net, link)
}

#[test]
fn a_commenter_discusses_through_the_relay_and_edits_nothing() {
    let (mut net, _) = with_link("comment");
    let owner = net.session(1).document().clone();
    assert_eq!(net.session(2).document(), &owner);
    assert_eq!(net.person(2).collab.role(), Some(Role::Comment));
    assert_eq!(net.session(2).access().author(), Some("Ana"));

    let refused = net.session(2).dispatch("node.add", &json!({"canvas": canvas(), "node": Node::new(nid(7), "text")})).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Forbidden);
    assert!(net.session(2).dispatch("run.selected", &json!({"canvas": canvas()})).is_err());

    // Ana's discussion reaches the owner in her name.
    net.session(2).dispatch("comment.create", &note(10, "Lovely light")).unwrap();
    net.settle();
    let thread = &net.session(1).document().canvases()[&canvas()].comments()[&cid(10)];
    assert_eq!(thread.author.as_deref(), Some("Ana"));
    assert!(net.person(2).collab.pending.is_empty());

    // Both answer at once; both answers stay, in both copies.
    net.session(1).dispatch("comment.reply", &reply(10, 11, "Thanks")).unwrap();
    net.session(2).dispatch("comment.reply", &reply(10, 12, "More of it")).unwrap();
    net.settle();
    let both = net.session(1).document().clone();
    assert_eq!(net.session(2).document(), &both);
    let replies: Vec<CommentId> = both.canvases()[&canvas()].comments()[&cid(10)].replies.iter().map(|r| r.id).collect();
    assert_eq!(replies.len(), 2);
    assert!(replies.contains(&cid(11)) && replies.contains(&cid(12)));

    // The owner's reply isn't Ana's to change; her own is.
    assert!(net.session(2).dispatch("comment.edit", &json!({"canvas": canvas(), "id": cid(10), "reply": cid(11), "text": "Mine now"})).is_err());
    net.session(2).dispatch("comment.edit", &json!({"canvas": canvas(), "id": cid(10), "reply": cid(12), "text": "Much more"})).unwrap();
    net.session(2).dispatch("comment.resolve", &json!({"canvas": canvas(), "id": cid(10), "resolved": true})).unwrap();
    net.settle();
    let thread = &net.session(1).document().canvases()[&canvas()].comments()[&cid(10)];
    assert!(thread.resolved);
    assert_eq!(thread.replies.iter().find(|r| r.id == cid(12)).unwrap().text, "Much more");
    assert!(net.ended.is_empty(), "{:?}", net.ended);
}

#[test]
fn a_viewer_sees_edits_changes_nothing_and_is_put_out_when_revoked() {
    let (mut net, link) = with_link("view");
    assert_eq!(net.person(2).collab.role(), Some(Role::View));
    for (id, params) in [("node.add", json!({"canvas": canvas(), "node": Node::new(nid(7), "text")})), ("comment.create", note(10, "Hmm"))] {
        assert_eq!(net.session(2).dispatch(id, &params).unwrap_err().kind, ErrorKind::Forbidden, "{id}");
    }
    add(net.session(1), 5);
    net.settle();
    assert!(net.session(2).document().canvases()[&canvas()].nodes().contains_key(&nid(5)));

    // Only the owner manages links.
    let listed = net.links(1, json!({"op": "list"})).unwrap();
    assert_eq!(listed["links"][0]["id"], link["id"]);
    assert!(listed["links"][0].get("key").is_none());
    let refused = net.people.iter_mut().find(|p| p.id == 2).unwrap().collab.links_request(&json!({"op": "list"}), NOW).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Forbidden);

    net.links(1, json!({"op": "revoke", "id": link["id"]})).unwrap();
    assert!(net.ended[&2].contains("revoked"), "{:?}", net.ended);
    assert!(net.links(1, json!({"op": "list"})).unwrap()["links"].as_array().unwrap().is_empty());
}

#[test]
fn a_changed_link_brings_its_holder_back_on_new_terms() {
    let (mut net, link) = with_link("view");
    let mut changed = net.links(1, json!({"op": "update", "id": link["id"], "role": "edit", "name": "Ana"})).unwrap();
    assert_eq!(changed["role"], "edit");
    assert!(net.ended[&2].contains("changed"));
    // Ana comes back with the same key and may now edit.
    let key: LinkKey = link["key"].as_str().unwrap().parse().unwrap();
    net.enter(Person { id: 3, collab: Collab::join_link(key), session: None });
    assert_eq!(net.person(3).collab.role(), Some(Role::Edit));
    add(net.session(3), 6);
    net.settle();
    assert!(net.session(1).document().canvases()[&canvas()].nodes().contains_key(&nid(6)));

    // A link that has run out lets nobody in.
    changed = net.links(1, json!({"op": "update", "id": link["id"], "role": "view", "name": "Ana", "expires": NOW + 1})).unwrap();
    assert_eq!(changed["expires"], NOW + 1);
    assert!(net.links(1, json!({"op": "create", "role": "view", "name": "Bo", "expires": NOW})).is_err());
    net.queue.extend(net.room.expire(NOW + 1));
    net.settle();
    net.enter(Person { id: 4, collab: Collab::join_link(link["key"].as_str().unwrap().parse().unwrap()), session: None });
    assert!(net.ended[&4].contains("share link"), "{:?}", net.ended);
}

#[test]
fn a_link_holder_put_out_for_new_terms_comes_back_in_the_same_session_with_its_change() {
    let (mut net, link) = with_link("edit");
    net.links(1, json!({"op": "update", "id": link["id"], "role": "edit", "name": "Ana B"})).unwrap();
    let mut ana = net.away.pop().expect("a changed link is no end to the session");
    // Made while away.
    add(ana.session.as_mut().unwrap(), 6);
    ana.id = 3;
    net.enter(ana);
    assert_eq!(net.person(3).collab.role(), Some(Role::Edit));
    assert_eq!(net.session(3).access().author(), Some("Ana B"));
    assert!(net.session(1).document().canvases()[&canvas()].nodes().contains_key(&nid(6)));
    assert_eq!(net.session(1).document().clone(), *net.session(3).document());

    // One taken back is the end.
    net.links(1, json!({"op": "revoke", "id": link["id"]})).unwrap();
    assert!(net.away.is_empty() && net.ended[&3].contains("revoked"));
}

#[test]
fn only_a_passing_refusal_is_one_for_now() {
    let said = |frame: Frame| refused_for_now(&frame.encode().unwrap());
    assert_eq!(said(Frame::RefusedForNow("the room\u{7} is full".into())).as_deref(), Some("the room is full"));
    assert_eq!(said(Frame::Refused("the share link was revoked".into())), None);
    assert_eq!(said(Frame::Update(vec![6; 10])), None);
    assert_eq!(refused_for_now(&[]), None);
}

#[test]
fn a_relay_frame_out_of_turn_ends_the_session() {
    let (session, _) = sharer();
    let mut owner = Collab::share(&session, room_id()).unwrap();
    assert!(owner.receive(Frame::Welcome { role: Role::Edit, name: None }).is_err());
    let mut joiner = Collab::join_link(LinkKey::from_bytes([3; 32]));
    let _ = joiner.hello();
    assert!(joiner.receive(Frame::Welcome { role: Role::Owner, name: None }).is_err());
    let mut joiner = Collab::join_link(LinkKey::from_bytes([3; 32]));
    let _ = joiner.hello();
    assert!(joiner.receive(Frame::Welcome { role: Role::Comment, name: None }).is_err());
    let mut viewer = Collab::join_link(LinkKey::from_bytes([3; 32]));
    let _ = viewer.hello();
    assert!(matches!(&viewer.receive(Frame::Welcome { role: Role::View, name: Some("Ana".into()) }).unwrap()[..], [Frame::Step1(_)]));
    assert!(viewer.receive(Frame::Step1(Vec::new())).is_err());
    assert!(viewer.receive(Frame::CommentDone { seq: 1, refused: None }).is_err());
    let ended = viewer.receive(Frame::Refused("the share link was revoked\u{7}".into())).unwrap_err();
    assert_eq!(ended.message, "the relay ended the shared session: the share link was revoked");
}

#[test]
fn a_restarted_relay_learns_the_owners_links_and_revokes_again() {
    let (mut net, kept) = with_link("view");
    let gone = net.links(1, json!({"op": "create", "role": "edit", "name": "Bo"})).unwrap();
    net.links(1, json!({"op": "revoke", "id": gone["id"]})).unwrap();
    // The relay restarts: it holds no rooms and no links.
    let owner = net.drop_out(1);
    net.drop_out(2);
    net.room = Room::new();
    net.enter(owner);
    for (id, link) in [(3, &kept), (4, &gone)] {
        net.enter(Person { id, collab: Collab::join_link(link["key"].as_str().unwrap().parse().unwrap()), session: None });
    }
    assert_eq!(net.person(3).collab.role(), Some(Role::View));
    assert!(net.ended.contains_key(&4), "{:?}", net.ended);
}

/// Every link a project may have can be revoked while the relay is away, and it hears of each.
#[test]
fn every_link_revoked_while_the_relay_is_away_is_revoked_there_later() {
    let mut links = Links::default();
    let owner = Some(Role::Owner);
    for n in 0..nodecraft_sync::MAX_LINKS {
        links.request(owner, &json!({"op": "create", "role": "view", "name": format!("Guest {n}")}), NOW).unwrap();
    }
    let mut ids: Vec<String> = links.list(NOW).into_iter().map(|(id, _)| id).collect();
    for id in &ids {
        links.request(owner, &json!({"op": "revoke", "id": id}), NOW).unwrap();
    }
    // Kept over a restart too.
    let mut links = Links::restore(&links.kept()).unwrap();
    let mut said: Vec<String> = links
        .again()
        .iter()
        .map(|frame| if let Frame::LinkRevoke(hash) = frame { hash.iter().map(|b| format!("{b:02x}")).collect() } else { panic!("{frame:?}") })
        .collect();
    ids.sort();
    said.sort();
    assert_eq!(said, ids);
}

/// What another window did about the links since this one stopped sharing counts here too.
#[test]
fn a_window_learns_what_another_did_about_the_links_of_the_room() {
    let owner = Some(Role::Owner);
    let mut here = Links::default();
    let mut make = |name: &str| here.request(owner, &json!({"op": "create", "role": "edit", "name": name}), NOW).unwrap()["id"].as_str().unwrap().to_owned();
    let (ana, bo, cy) = (make("Ana"), make("Bo"), make("Cy"));
    let mut there = Links::restore(&here.kept()).unwrap();
    here.request(owner, &json!({"op": "revoke", "id": cy}), NOW).unwrap();
    there.request(owner, &json!({"op": "revoke", "id": ana}), NOW).unwrap();
    there.request(owner, &json!({"op": "update", "id": bo, "role": "view", "name": "Bo"}), NOW).unwrap();
    let made = there.request(owner, &json!({"op": "create", "role": "view", "name": "Di"}), NOW).unwrap();
    for (later, role) in [(false, Role::Edit), (true, Role::View)] {
        here.learn(Links::restore(&there.kept()).unwrap(), later);
        let listed: BTreeMap<String, Role> = here.list(NOW).into_iter().map(|(id, grant)| (id, grant.role)).collect();
        assert_eq!(listed, [(bo.clone(), role), (made["id"].as_str().unwrap().to_owned(), Role::View)].into(), "{later}");
        let revoked = here.again().into_iter().filter(|frame| matches!(frame, Frame::LinkRevoke(_))).count();
        assert_eq!(revoked, 2);
    }
}

fn titled(session: &mut Session, n: u8, title: &str) {
    session.dispatch("node.title", &json!({"canvas": canvas(), "id": nid(n), "title": title})).unwrap();
}

fn title(session: &Session, n: u8) -> String {
    session.document().canvases()[&canvas()].nodes()[&nid(n)].title.clone()
}

/// The owner closes the app and shares the project again in the same room: what was made here
/// meanwhile goes in, what the others did comes in, and nothing they changed is put back to how
/// the owner's file has it. A relay that forgot the room gets it back from whoever comes first.
#[test]
fn a_project_shared_again_in_its_room_merges_what_both_sides_did_meanwhile() {
    for forgot in [false, true] {
        let (session, _) = sharer();
        let mut net = Net::new();
        net.enter(Person { id: 1, collab: Collab::share(&session, room_id()).unwrap(), session: Some(session) });
        net.enter(Person { id: 2, collab: Collab::join(room_id()), session: None });
        add(net.session(1), 5);
        add(net.session(1), 6);
        titled(net.session(1), 5, "First");
        net.settle();
        // The owner saves and closes; the other goes on.
        let agreed = net.collab(1).agreed().unwrap().unwrap();
        let saved = net.session(1).document().clone();
        net.drop_out(1);
        titled(net.session(2), 5, "Theirs");
        net.session(2).dispatch("node.remove", &json!({"canvas": canvas(), "id": nid(6)})).unwrap();
        net.settle();
        let other = forgot.then(|| {
            let other = net.drop_out(2);
            net.room = Room::new();
            other
        });
        // Opened again, changed, and shared again.
        let mut session = Session::new(saved).unwrap();
        add(&mut session, 7);
        let mut collab = Collab::resume(room_id(), &agreed).unwrap();
        // A turn before the relay is reached loses nothing: the hello catches up.
        assert!(!collab.publish(&session).unwrap().is_empty());
        net.enter(Person { id: 3, collab, session: Some(session) });
        if let Some(other) = other {
            net.enter(other);
        }
        assert_eq!(title(net.session(3), 5), "Theirs", "forgot: {forgot}");
        let theirs = net.session(2).document().clone();
        assert_eq!(net.session(3).document(), &theirs, "forgot: {forgot}");
        let cards = theirs.canvases()[&canvas()].nodes();
        assert!(cards.contains_key(&nid(7)) && !cards.contains_key(&nid(6)), "forgot: {forgot}");
        assert_eq!(net.collab(3).role(), Some(Role::Owner));
    }
}

#[test]
fn a_commenters_unanswered_thread_goes_again_on_reconnect_and_keeps_what_came_since() {
    let (mut net, _) = with_link("comment");
    net.session(2).dispatch("comment.create", &note(10, "Lovely light")).unwrap();
    // The relay writes the thread, but Ana's connection drops before she hears so.
    let session = net.people.iter_mut().find(|p| p.id == 2).unwrap().session.take().unwrap();
    for frame in net.collab(2).publish(&session).unwrap() {
        let out = net.room.handle(2, frame);
        net.queue.extend(out);
    }
    let mut ana = net.drop_out(2);
    ana.session = Some(session);
    net.settle();
    net.session(1).dispatch("comment.reply", &reply(10, 11, "Thanks")).unwrap();
    net.settle();
    assert!(!ana.collab.pending.is_empty());

    net.enter(ana);
    assert!(net.ended.is_empty(), "{:?}", net.ended);
    assert!(net.person(2).collab.pending.is_empty());
    assert_eq!(net.collab(2).take_refusal(), None);
    let both = net.session(1).document().clone();
    assert_eq!(net.session(2).document(), &both);
    assert_eq!(both.canvases()[&canvas()].comments()[&cid(10)].replies.len(), 1);
}

#[test]
fn a_commenter_cant_undo_back_other_peoples_replies_and_a_refused_change_only_drops() {
    let (mut net, _) = with_link("comment");
    net.session(2).dispatch("comment.create", &note(10, "Lovely light")).unwrap();
    net.settle();
    net.session(1).dispatch("comment.reply", &reply(10, 11, "Thanks")).unwrap();
    net.settle();
    net.session(2).dispatch("comment.remove", &json!({"canvas": canvas(), "id": cid(10)})).unwrap();
    net.settle();
    assert!(!net.session(1).document().canvases()[&canvas()].comments().contains_key(&cid(10)));
    assert_eq!(net.session(2).dispatch("edit.undo", &json!({})).unwrap_err().kind, ErrorKind::Forbidden);

    // A change the relay won't make is dropped, and says why; Ana stays in.
    let mut forged = nodecraft_graph::Comment::new(cid(20), "Bo's", nodecraft_graph::Position { x: 0.0, y: 0.0 });
    forged.author = Some("Bo".into());
    let put = Frame::CommentPut { seq: 1, canvas: canvas(), id: cid(20), base: None, comment: Some(Box::new(forged)) };
    let out = net.room.handle(2, put);
    net.queue.extend(out);
    net.settle();
    assert!(net.ended.is_empty(), "{:?}", net.ended);
    assert!(net.collab(2).take_refusal().is_some());
    assert!(!net.session(1).document().canvases()[&canvas()].comments().contains_key(&cid(20)));
}

fn private_canvas() -> CanvasId {
    CanvasId::from_bytes([3; 16])
}

/// `sharer`'s project with a second canvas, kept private, whose card shows a file of its own.
fn sharer_with_a_private_canvas() -> (Session, Blake3) {
    let (mut session, _) = sharer();
    session.apply_remote(Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(private_canvas(), "Mine") }])).unwrap();
    let hash = session.import_asset(b"my own notes").unwrap();
    let mut card = Node::new(nid(7), "text");
    card.params.insert("image".into(), Value::Media(AssetRef { hash, mime: "text/plain".parse().unwrap(), meta: MediaMeta::default() }));
    session.apply_remote(Changeset::new(vec![Change::AddNode { canvas: private_canvas(), node: card }])).unwrap();
    session.dispatch("canvas.set_private", &json!({"canvas": private_canvas(), "private": true})).unwrap();
    (session, hash)
}

#[test]
fn a_private_canvas_and_its_files_stay_with_who_keeps_it() {
    let (session, secret) = sharer_with_a_private_canvas();
    let mut net = Net::new();
    let collab = Collab::share(&session, room_id()).unwrap();
    net.enter(Person { id: 1, collab, session: Some(session) });
    net.enter(Person { id: 2, collab: Collab::join(room_id()), session: None });
    assert!(!net.session(2).document().canvases().contains_key(&private_canvas()));
    assert!(net.session(1).document().canvases()[&private_canvas()].is_private());
    assert!(!net.session(2).assets().contains(&secret));

    // Asked for by hash, the file still doesn't go out.
    net.collab(1).receive(Frame::AssetGet(vec![*secret.as_bytes()])).unwrap();
    let person = net.people.iter_mut().find(|p| p.id == 1).unwrap();
    let sent = person.collab.publish(person.session.as_ref().unwrap()).unwrap();
    assert!(!sent.iter().any(|frame| matches!(frame, Frame::AssetPut { .. })), "{sent:?}");

    // Shared again, it reaches everyone with its file; private again, it leaves them.
    net.session(1).dispatch("canvas.set_private", &json!({"canvas": private_canvas(), "private": false})).unwrap();
    net.settle();
    assert_eq!(net.session(2).document().canvases()[&private_canvas()].nodes().len(), 1);
    assert!(net.session(2).assets().contains(&secret));
    net.session(1).dispatch("canvas.set_private", &json!({"canvas": private_canvas(), "private": true})).unwrap();
    net.settle();
    assert!(!net.session(2).document().canvases().contains_key(&private_canvas()));
    assert!(net.session(1).document().canvases()[&private_canvas()].is_private());
    // Edits on it stay home too.
    net.session(1).dispatch("node.add", &json!({"canvas": private_canvas(), "node": Node::new(nid(8), "text")})).unwrap();
    net.settle();
    assert_eq!(net.session(1).document().canvases()[&private_canvas()].nodes().len(), 2);
    assert!(!net.session(2).document().canvases().contains_key(&private_canvas()));
}

/// Named versions are whoever kept them's: the room never holds them or their state, and what
/// comes in from the others leaves them alone.
#[test]
fn named_versions_stay_with_who_keeps_them() {
    let (mut session, _) = sharer();
    let version = nodecraft_types::VersionId::from_bytes([9; 16]);
    session.dispatch("version.save", &json!({"id": version, "name": "Before sharing", "at_ms": 1})).unwrap();
    let state = session.document().versions()[&version].state;
    let mut net = Net::new();
    let collab = Collab::share(&session, room_id()).unwrap();
    net.enter(Person { id: 1, collab, session: Some(session) });
    net.enter(Person { id: 2, collab: Collab::join(room_id()), session: None });
    assert!(net.session(2).document().versions().is_empty());
    assert!(!net.session(2).assets().contains(&state));

    // An edit of the other's arrives, and the version is still here.
    net.session(2).dispatch("node.add", &json!({"canvas": canvas(), "node": Node::new(nid(60), "text")})).unwrap();
    net.settle();
    assert!(net.session(1).document().canvases()[&canvas()].nodes().contains_key(&nid(60)));
    assert_eq!(net.session(1).document().versions().len(), 1);

    // Both may keep versions while sharing; restoring one is an edit everyone sees.
    let theirs = nodecraft_types::VersionId::from_bytes([10; 16]);
    net.session(2).dispatch("version.save", &json!({"id": theirs, "name": "Mine", "at_ms": 2})).unwrap();
    net.settle();
    assert!(!net.session(1).document().versions().contains_key(&theirs));
    net.session(1).dispatch("version.restore", &json!({"id": version, "at_ms": 3})).unwrap();
    net.settle();
    assert!(!net.session(2).document().canvases()[&canvas()].nodes().contains_key(&nid(60)));
    assert_eq!(net.session(1).document().versions().len(), 2);
    assert_eq!(net.session(2).document().versions().keys().collect::<Vec<_>>(), [&theirs]);
    assert!(net.ended.is_empty(), "{:?}", net.ended);
}

#[test]
fn a_canvas_made_private_while_someone_changes_it_leaves_the_room_anyway() {
    let (mut session, _) = sharer();
    session.apply_remote(Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(private_canvas(), "Ours") }])).unwrap();
    let mut net = Net::new();
    let collab = Collab::share(&session, room_id()).unwrap();
    net.enter(Person { id: 1, collab, session: Some(session) });
    net.enter(Person { id: 2, collab: Collab::join(room_id()), session: None });
    assert!(net.session(2).document().canvases().contains_key(&private_canvas()));

    // Both act before either hears of the other.
    net.session(2).apply_remote(Changeset::new(vec![Change::SetCanvasTitle { canvas: private_canvas(), title: "Renamed".into() }])).unwrap();
    net.session(2).dispatch("node.add", &json!({"canvas": private_canvas(), "node": Node::new(nid(9), "text")})).unwrap();
    net.session(1).dispatch("canvas.set_private", &json!({"canvas": private_canvas(), "private": true})).unwrap();
    let mut sent = Vec::new();
    for person in &mut net.people {
        sent.extend(person.collab.publish(person.session.as_ref().unwrap()).unwrap().into_iter().map(|frame| (person.id, frame)));
    }
    for (from, frame) in sent {
        net.queue.extend(net.room.handle(from, frame));
    }
    net.settle();
    assert!(!net.session(2).document().canvases().contains_key(&private_canvas()));
    let kept = &net.session(1).document().canvases()[&private_canvas()];
    assert!(kept.is_private());
    assert_eq!(kept.title(), "Ours");
}

#[test]
fn only_a_role_that_edits_makes_a_canvas_private() {
    let (mut net, _) = with_link("comment");
    let error = net.session(2).dispatch("canvas.set_private", &json!({"canvas": canvas(), "private": true})).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Forbidden);
}

#[test]
fn a_room_change_that_clashes_with_a_private_canvas_waits_and_drops_nothing() {
    let (session, _) = sharer_with_a_private_canvas();
    let mut net = Net::new();
    let collab = Collab::share(&session, room_id()).unwrap();
    net.enter(Person { id: 1, collab, session: Some(session) });
    net.enter(Person { id: 2, collab: Collab::join(room_id()), session: None });
    // The editor can't see the private card, and reuses its id on the shared canvas.
    net.session(2).dispatch("node.add", &json!({"canvas": canvas(), "node": Node::new(nid(7), "text")})).unwrap();
    net.settle();
    assert!(net.ended.is_empty(), "{:?}", net.ended);
    assert!(net.collab(1).take_clash().is_some_and(|why| why.contains("Mine")));
    net.settle();
    assert_eq!(net.collab(1).take_clash(), None, "said once, until something changes");
    assert!(net.session(1).document().canvases()[&private_canvas()].nodes().contains_key(&nid(7)), "the private card is kept");
    assert!(!net.session(1).document().canvases()[&canvas()].nodes().contains_key(&nid(7)));
    assert!(net.session(2).document().canvases()[&canvas()].nodes().contains_key(&nid(7)), "the editor's card is kept");

    // Once the private canvas no longer holds that id, the room's change comes in.
    net.session(1).dispatch("node.remove", &json!({"canvas": private_canvas(), "id": nid(7)})).unwrap();
    net.settle();
    assert!(net.session(1).document().canvases()[&canvas()].nodes().contains_key(&nid(7)));
    assert!(net.session(1).document().canvases()[&private_canvas()].is_private());
    assert!(!net.session(2).document().canvases().contains_key(&private_canvas()));
}

/// `a` and `b` share `session`'s project, and `b`'s session holds it, its image too.
fn a_pair() -> (Session, Collab, Session, Collab) {
    let (mut session, _) = sharer();
    add(&mut session, 2);
    let mut a = Collab::share(&session, room_id()).unwrap();
    let mut b = Collab::join(room_id());
    let _ = b.hello();
    let replies = b.receive(Frame::Step1(Mirror::join().state_vector().unwrap())).unwrap();
    let Some(Frame::Step1(b_has)) = replies.into_iter().nth(1) else { panic!("b asks back") };
    let Some(Frame::Step2(everything)) = a.receive(Frame::Step1(b_has)).unwrap().into_iter().next() else { panic!("a answers") };
    b.receive(Frame::Step2(everything)).unwrap();
    let mut joined = Session::new(joining(b.project_id().unwrap().unwrap()).unwrap()).unwrap();
    for frame in b.settle(&mut joined).unwrap() {
        a.receive(frame).unwrap();
    }
    for frame in a.publish(&session).unwrap() {
        b.receive(frame).unwrap();
    }
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert_eq!(joined.document(), session.document());
    (session, a, joined, b)
}

/// What `collab` plans from a copy of `session`, as a host settling on another thread would.
fn plan_copy(collab: &mut Collab, session: &Session) -> (Vec<Frame>, Plan) {
    let copy = session.document().clone();
    let held: BTreeSet<Blake3> = session.assets().hashes().copied().collect();
    let has = |hash: &Blake3| held.contains(hash);
    let (out, plan) = collab.plan(&View { revision: session.revision(), document: &copy, has: &has }).unwrap();
    (out.into_iter().flat_map(|out| out.frames(session.assets())).collect(), plan)
}

#[test]
fn a_plan_made_from_a_copy_is_taken_only_if_nothing_changed_meanwhile() {
    let (mut session, mut a, mut joined, mut b) = a_pair();
    add(&mut joined, 5);
    for frame in b.publish(&joined).unwrap() {
        a.receive(frame).unwrap();
    }
    let (out, plan) = plan_copy(&mut a, &session);
    assert!(out.is_empty() && plan.settles());
    // An edit lands before the plan comes back: the plan would undo it, so it isn't taken.
    add(&mut session, 8);
    assert!(matches!(plan.take(&mut session).unwrap(), Taken::Stale));
    assert!(!session.document().canvases()[&canvas()].nodes().contains_key(&nid(5)));
    assert!(a.taken(session.document(), session.revision(), false).unwrap().is_empty());

    // The next plan sends the edit and brings in the other's.
    let (out, plan) = plan_copy(&mut a, &session);
    assert!(matches!(&out[..], [Frame::Update(_)]), "{out:?}");
    assert!(matches!(plan.take(&mut session).unwrap(), Taken::Applied(Ok(()))));
    assert!(a.taken(session.document(), session.revision(), true).unwrap().is_empty());
    for frame in out {
        b.receive(frame).unwrap();
    }
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert_eq!(joined.document(), session.document());
    let cards = session.document().canvases()[&canvas()].nodes().keys().copied().collect::<Vec<_>>();
    assert_eq!(cards, vec![nid(1), nid(2), nid(5), nid(8)]);
    // Taken in, nothing more goes out.
    assert!(plan_copy(&mut a, &session).0.is_empty());
}

#[test]
fn a_joiner_may_edit_only_once_a_plan_brought_it_the_project() {
    let (session, mut a) = {
        let (session, _) = sharer();
        let a = Collab::share(&session, room_id()).unwrap();
        (session, a)
    };
    let mut b = Collab::join(room_id());
    let _ = b.hello();
    let replies = b.receive(Frame::Step1(Mirror::join().state_vector().unwrap())).unwrap();
    let Some(Frame::Step1(b_has)) = replies.into_iter().nth(1) else { panic!("b asks back") };
    let Some(Frame::Step2(everything)) = a.receive(Frame::Step1(b_has)).unwrap().into_iter().next() else { panic!("a answers") };
    b.receive(Frame::Step2(everything)).unwrap();
    let mut joined = Session::new(joining(session.document().id()).unwrap()).unwrap();
    joined.set_access(Access::new(Role::View, None).unwrap());
    let (_, plan) = plan_copy(&mut b, &joined);
    // Something else moved the session on meanwhile.
    joined.apply_remote(Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(CanvasId::from_bytes([7; 16]), "Aside") }])).unwrap();
    assert!(matches!(plan.take(&mut joined).unwrap(), Taken::Stale));
    let card = json!({"canvas": CanvasId::from_bytes([7; 16]), "node": Node::new(nid(9), "text")});
    assert!(joined.dispatch("node.add", &card).is_err(), "still only looking");
    b.taken(joined.document(), joined.revision(), false).unwrap();
    let (_, plan) = plan_copy(&mut b, &joined);
    assert!(matches!(plan.take(&mut joined).unwrap(), Taken::Applied(Ok(()))));
    assert!(joined.document().canvases().contains_key(&canvas()));
    let card = json!({"canvas": canvas(), "node": Node::new(nid(9), "text")});
    joined.dispatch("node.add", &card).unwrap();
}

#[test]
fn share_links_kept_apart_answer_and_say_again_what_they_hold() {
    let mut links = Links::default();
    assert_eq!(links.request(Some(Role::Edit), &json!({"op": "list"}), NOW).unwrap_err().kind, ErrorKind::Forbidden);
    let made = links.request(Some(Role::Owner), &json!({"op": "create", "role": "view", "name": "Ana"}), NOW).unwrap();
    assert!(matches!(&links.take()[..], [Frame::LinkPut { .. }]));
    assert!(links.take().is_empty());
    links.request(Some(Role::Owner), &json!({"op": "revoke", "id": made["id"]}), NOW).unwrap();
    links.request(Some(Role::Owner), &json!({"op": "create", "role": "edit", "name": "Bo"}), NOW).unwrap();
    // A new connection hears the revoke and the live link, and nothing twice.
    let again = links.again();
    assert!(matches!(&again[..], [Frame::LinkRevoke(_), Frame::LinkPut { .. }]), "{again:?}");
    assert!(links.take().is_empty());
}

#[test]
fn a_joiner_takes_the_shared_project_whole_and_only_into_its_empty_start() {
    let (session, _, mut joined, _) = a_pair();
    // The first catch-up replaced the empty start in one step (#714), with nothing to undo.
    assert!(joined.events_since(0).unwrap().iter().any(|event| event.command == "share.adopt"));
    assert!(!joined.can_undo());
    let whole = || SharedProject::new(session.document().clone()).unwrap();
    let held = joined.document().clone();
    assert_eq!(joined.adopt_shared(whole()).unwrap_err().kind, ErrorKind::Conflict, "a session with a document keeps it");
    assert_eq!(joined.document(), &held);
    let mut other = Session::new(joining(ProjectId::from_bytes([9; 16])).unwrap()).unwrap();
    assert_eq!(other.adopt_shared(whole()).unwrap_err().kind, ErrorKind::Conflict, "another project's start");
    // The shared project has an image this session hasn't been given.
    let mut empty = Session::new(joining(session.document().id()).unwrap()).unwrap();
    assert_eq!(empty.adopt_shared(whole()).unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(empty.document(), &joining(session.document().id()).unwrap());
}

/// A guest who has only taken the project in has made no work; what arrives after that is work.
#[test]
fn taking_a_shared_project_in_leaves_a_joiner_untouched() {
    let project = empty();
    let mut joined = Session::new(joining(project.id()).unwrap()).unwrap();
    joined.adopt_shared(SharedProject::new(project).unwrap()).unwrap();
    assert!(joined.revision() > 0 && joined.untouched());
    let card = Change::AddNode { canvas: canvas(), node: Node::new(nid(3), "text") };
    joined.apply_remote(Changeset::new(vec![card])).unwrap();
    assert!(!joined.untouched());
}

/// Bytes that don't repeat, so a part out of place changes the hash.
fn noise(len: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(len);
    let mut seed = 0x9e37_79b9_u32;
    while bytes.len() < len {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        bytes.extend_from_slice(&seed.to_le_bytes());
    }
    bytes.truncate(len);
    bytes
}

#[test]
fn an_asset_too_large_for_one_frame_comes_in_parts() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = on_disk(empty(), &dir.path().join("sharer"));
    // Larger than a window, and not a whole number of parts.
    let bytes: std::sync::Arc<[u8]> = noise(nodecraft_sync::WINDOW_BYTES as usize + 5 * nodecraft_sync::PART_BYTES / 2).into();
    let len = bytes.len() as u64;
    let range = nodecraft_format::asset_source::AssetRange::new(std::sync::Arc::new(nodecraft_format::asset_source::MemorySource::new(bytes)), 0, len).unwrap();
    let hash = session.import_asset_from(&range, &Default::default(), &Default::default()).unwrap();
    let mut card = Node::new(nid(1), "text");
    card.params.insert("image".into(), Value::Media(AssetRef { hash, mime: "application/octet-stream".parse().unwrap(), meta: MediaMeta::default() }));
    session.apply_remote(Changeset::new(vec![Change::AddNode { canvas: canvas(), node: card }])).unwrap();

    let mut net = Net::new();
    net.disk = Some(dir.path().join("joiners"));
    net.enter(Person { id: 1, collab: Collab::share(&session, room_id()).unwrap(), session: Some(session) });
    let joiner = Collab::join(room_id()).with_spool(Box::new(MemorySpool::new(64 << 20)));
    net.enter(Person { id: 2, collab: joiner, session: None });
    let shared = net.session(1).document().clone();
    assert_eq!(net.session(2).document(), &shared);
    assert_eq!(net.session(2).assets().descriptor(&hash).map(|d| d.bytes), Some(len));
    let collab = &net.person(2).collab;
    assert_eq!((collab.waiting_for_assets(), collab.unusable_assets(), collab.asset_progress()), (0, 0, (0, 0)));
}

#[test]
fn a_host_that_seals_takes_a_large_asset_once_sealed_without_reading_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = on_disk(empty(), &dir.path().join("sharer"));
    let bytes: std::sync::Arc<[u8]> = noise(nodecraft_sync::WINDOW_BYTES as usize + 3).into();
    let len = bytes.len() as u64;
    let range = nodecraft_format::asset_source::AssetRange::new(std::sync::Arc::new(nodecraft_format::asset_source::MemorySource::new(bytes)), 0, len).unwrap();
    let hash = session.import_asset_from(&range, &Default::default(), &Default::default()).unwrap();
    let mut card = Node::new(nid(1), "text");
    card.params.insert("image".into(), Value::Media(AssetRef { hash, mime: "application/octet-stream".parse().unwrap(), meta: MediaMeta::default() }));
    session.apply_remote(Changeset::new(vec![Change::AddNode { canvas: canvas(), node: card }])).unwrap();

    let mut net = Net::new();
    net.disk = Some(dir.path().join("joiners"));
    net.enter(Person { id: 1, collab: Collab::share(&session, room_id()).unwrap(), session: Some(session) });
    let joiner = Collab::join(room_id()).with_spool(Box::new(MemorySpool::new(64 << 20))).sealing();
    net.enter(Person { id: 2, collab: joiner, session: None });
    // Whole but not sealed: the card waits, and the asset isn't asked for again.
    assert!(net.person(2).collab.seals_pending());
    assert!(net.session(2).assets().descriptor(&hash).is_none());
    assert!(!net.session(2).document().canvases()[&canvas()].nodes().contains_key(&nid(1)));
    assert_eq!(net.person(2).collab.waiting_for_assets(), 1);

    // Sealed on a clone of the store, as the desktop's worker does; then taken in a moment.
    let store = net.session(2).assets().clone();
    assert!(net.collab(2).seal_arrivals(&store, &Default::default()));
    assert!(!net.person(2).collab.seals_pending());
    net.settle();
    assert_eq!(net.person(2).collab.waiting_for_assets(), 0);
    let shared = net.session(1).document().clone();
    assert_eq!(net.session(2).document(), &shared);
    assert_eq!(net.session(2).assets().descriptor(&hash).map(|d| d.bytes), Some(len));
    let held = net.session(2).assets().verified_content(&hash, &Default::default(), &Default::default()).unwrap();
    assert_eq!(held.byte_len(), len);
    assert_eq!(net.person(2).collab.unusable_assets(), 0);
}

#[test]
fn an_asset_sealed_for_one_projects_storage_isnt_taken_into_another() {
    let dir = tempfile::tempdir().unwrap();
    let one = on_disk(empty(), &dir.path().join("one"));
    let mut other = on_disk(empty(), &dir.path().join("other"));
    let bytes: std::sync::Arc<[u8]> = noise(1 << 20).into();
    let range =
        nodecraft_format::asset_source::AssetRange::new(std::sync::Arc::new(nodecraft_format::asset_source::MemorySource::new(bytes)), 0, 1 << 20).unwrap();
    let sealed = one.assets().seal(&range, &Default::default(), &Default::default()).unwrap();
    assert_eq!(other.adopt_sealed_asset(sealed).unwrap_err().kind, ErrorKind::Conflict);
    assert!(other.assets().is_empty());
    // A host without private storage can't seal at all.
    let memory = Session::new(empty()).unwrap();
    assert_eq!(memory.assets().seal(&range, &Default::default(), &Default::default()).unwrap_err().kind, ErrorKind::Unsupported);
}

/// `b` has the project but not its image, which it has asked `a`'s session for.
fn asking() -> (Session, Collab, Session, Blake3) {
    asking_into(Box::new(MemorySpool::default()))
}

/// As [`asking`], with `b` keeping parts in `spool`.
fn asking_into(spool: Box<dyn Spool>) -> (Session, Collab, Session, Blake3) {
    let (mut session, asset) = sharer();
    add(&mut session, 2);
    let mut a = Collab::share(&session, room_id()).unwrap();
    let mut b = Collab::join(room_id()).with_spool(spool);
    let _ = b.hello();
    let replies = b.receive(Frame::Step1(Mirror::join().state_vector().unwrap())).unwrap();
    let Some(Frame::Step1(b_has)) = replies.into_iter().nth(1) else { panic!("b asks back") };
    let Some(Frame::Step2(everything)) = a.receive(Frame::Step1(b_has)).unwrap().into_iter().next() else { panic!("a answers") };
    b.receive(Frame::Step2(everything)).unwrap();
    let mut joined = Session::new(joining(b.project_id().unwrap().unwrap()).unwrap()).unwrap();
    assert_eq!(b.settle(&mut joined).unwrap(), vec![Frame::AssetGet(vec![*asset.hash.as_bytes()])]);
    (session, b, joined, asset.hash)
}

fn part(hash: Blake3, total: u64, offset: u64, bytes: &[u8]) -> Frame {
    Frame::AssetPart { hash: *hash.as_bytes(), total, offset, bytes: bytes.to_vec() }
}

#[test]
fn parts_are_taken_in_order_and_a_new_connection_asks_for_the_rest() {
    let (session, mut b, mut joined, hash) = asking();
    let bytes = b"not really a png";
    let (head, tail) = bytes.split_at(6);
    // One that doesn't start at the beginning, or wasn't asked for, isn't taken.
    assert!(b.receive(part(hash, 16, 6, tail)).unwrap().is_empty());
    assert!(b.receive(part(Blake3::from_bytes([1; 32]), 16, 0, head)).unwrap().is_empty());
    assert_eq!(b.asset_progress(), (0, 0));
    b.receive(part(hash, 16, 0, head)).unwrap();
    assert_eq!(b.asset_progress(), (6, 16));
    // A copy of the same part, or one of another size, is someone else's and is dropped.
    b.receive(part(hash, 16, 0, head)).unwrap();
    b.receive(part(hash, 17, 6, tail)).unwrap();
    assert_eq!(b.asset_progress(), (6, 16));
    // The connection drops; the next asks only for the rest.
    let _ = b.hello();
    assert_eq!(b.settle(&mut joined).unwrap(), vec![Frame::AssetFrom { hash: *hash.as_bytes(), offset: 6, len: 10 }]);
    b.receive(part(hash, 16, 6, tail)).unwrap();
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert_eq!(joined.document(), session.document());
    assert_eq!(b.asset_progress(), (0, 0));
}

#[test]
fn an_asset_not_as_named_is_asked_of_someone_else_then_given_up_and_its_card_waits() {
    let bad = |b: &mut Collab, hash| b.receive(part(hash, 16, 0, b"not really a gif")).unwrap();
    // A second bad copy, or the relay saying nobody else has it, gives it up.
    for nobody_else in [false, true] {
        let (_, mut b, mut joined, hash) = asking();
        // The first is reported, so the relay asks someone else.
        assert_eq!(bad(&mut b, hash), vec![Frame::AssetBad(*hash.as_bytes())]);
        assert_eq!((b.unusable_assets(), b.waiting_for_assets()), (0, 1));
        if nobody_else {
            assert!(b.receive(Frame::AssetBad(*hash.as_bytes())).unwrap().is_empty());
        } else {
            assert!(bad(&mut b, hash).is_empty());
        }
        assert_eq!((b.unusable_assets(), b.waiting_for_assets()), (1, 0), "{nobody_else}");
        // Not asked for again; the card stays out.
        assert!(b.settle(&mut joined).unwrap().is_empty());
        assert!(!joined.document().canvases()[&canvas()].nodes().contains_key(&nid(1)));
    }
}

#[test]
fn an_asset_larger_than_the_session_takes_is_given_up_at_once() {
    let (_, mut b, mut joined, hash) = asking();
    assert!(b.receive(part(hash, 64 << 20, 0, b"not really")).unwrap().is_empty());
    assert_eq!((b.unusable_assets(), b.waiting_for_assets()), (1, 0));
    assert!(b.settle(&mut joined).unwrap().is_empty());
}

#[test]
fn a_reconnect_reports_a_bad_copy_again() {
    let (_, mut b, mut joined, hash) = asking();
    assert_eq!(b.receive(part(hash, 16, 0, b"not really a gif")).unwrap(), vec![Frame::AssetBad(*hash.as_bytes())]);
    // The new connection's relay doesn't know of the first report.
    let _ = b.hello();
    assert_eq!(b.settle(&mut joined).unwrap(), vec![Frame::AssetGet(vec![*hash.as_bytes()])]);
    assert_eq!(b.receive(part(hash, 16, 0, b"not really a gif")).unwrap(), vec![Frame::AssetBad(*hash.as_bytes())]);
}

#[test]
fn a_hostile_editors_copy_doesnt_stop_an_honest_ones_from_arriving() {
    let (session, mut b, mut joined, hash) = asking();
    let hash_bytes = *hash.as_bytes();
    let (hostile, honest, asker) = (1, 3, 2);
    let mut room = Room::new();
    for peer in [hostile, honest, asker] {
        let _ = room.join(peer);
    }
    let pass = |b: &mut Collab, out: Vec<Out>| -> Vec<Frame> {
        let mut replies = Vec::new();
        for out in out.into_iter().flat_map(Out::apart) {
            if let Out::Send(to, frame) | Out::Close(to, frame) = out
                && to == asker
            {
                replies.extend(b.receive(frame).unwrap());
            }
        }
        replies
    };
    assert_eq!(room.handle(asker, Frame::AssetGet(vec![hash_bytes])).len(), 2);
    // The hostile editor answers first, with the wrong bytes; the asker reports them.
    let out = room.handle(hostile, part(hash, 16, 0, b"not really a gif"));
    let report = pass(&mut b, out);
    assert_eq!(report, vec![Frame::AssetBad(hash_bytes)]);
    assert_eq!(room.handle(asker, Frame::AssetBad(hash_bytes)), vec![Out::Send(honest, Frame::AssetGet(vec![hash_bytes]))]);
    // It sends them again, unheard; the honest editor's copy arrives.
    assert!(room.handle(hostile, part(hash, 16, 0, b"not really a gif")).is_empty());
    let out = room.handle(honest, part(hash, 16, 0, b"not really a png"));
    assert!(pass(&mut b, out).is_empty());
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert_eq!(joined.document(), session.document());
    assert_eq!((b.unusable_assets(), b.waiting_for_assets()), (0, 0));
}

#[test]
fn after_a_bad_copy_a_good_one_is_taken() {
    let (session, mut b, mut joined, hash) = asking();
    assert_eq!(b.receive(part(hash, 16, 0, b"not really a gif")).unwrap(), vec![Frame::AssetBad(*hash.as_bytes())]);
    // What is left of the bad copy is dropped; the other sender's comes from the start.
    assert!(b.receive(part(hash, 16, 10, b"a gif!")).unwrap().is_empty());
    b.receive(part(hash, 16, 0, b"not really a png")).unwrap();
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert_eq!(joined.document(), session.document());
    assert_eq!((b.unusable_assets(), b.waiting_for_assets()), (0, 0));
}

/// A spool in memory that can't write the first `fails` parts it is given, as a full disk.
struct Flaky {
    inner: MemorySpool,
    fails: u32,
}

impl Spool for Flaky {
    fn limit(&self) -> u64 {
        self.inner.limit()
    }

    fn budget(&self) -> u64 {
        self.inner.budget()
    }

    fn begin(&mut self, hash: Blake3, total: u64) -> Result<(), Error> {
        self.inner.begin(hash, total)
    }

    fn append(&mut self, hash: &Blake3, bytes: &[u8]) -> Result<(), Error> {
        if self.fails > 0 {
            self.fails -= 1;
            return Err(Error::new(ErrorKind::Unsupported, "disk full"));
        }
        self.inner.append(hash, bytes)
    }

    fn finish(&mut self, hash: &Blake3) -> Result<nodecraft_format::asset_source::AssetRange, Error> {
        self.inner.finish(hash)
    }

    fn discard(&mut self, hash: &Blake3) {
        self.inner.discard(hash);
    }
}

#[test]
fn an_asset_the_spool_cant_write_waits_a_while_and_is_asked_for_again() {
    let (session, mut b, mut joined, hash) = asking_into(Box::new(Flaky { inner: MemorySpool::default(), fails: 1 }));
    let bytes = b"not really a png";
    b.receive(part(hash, 16, 0, bytes)).unwrap();
    // Still waited for, but not asked for again until the host says a while has passed.
    assert_eq!((b.waiting_for_assets(), b.unusable_assets(), b.asset_progress()), (1, 0, (0, 0)));
    assert!(b.puts_off());
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert!(b.retry_put_off());
    assert!(!b.retry_put_off());
    assert_eq!(b.settle(&mut joined).unwrap(), vec![Frame::AssetGet(vec![*hash.as_bytes()])]);
    b.receive(part(hash, 16, 0, bytes)).unwrap();
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert_eq!(joined.document(), session.document());
    assert_eq!((b.waiting_for_assets(), b.unusable_assets()), (0, 0));
}

#[test]
fn an_asset_the_spool_keeps_failing_to_write_is_given_up() {
    let (_, mut b, mut joined, hash) = asking_into(Box::new(Flaky { inner: MemorySpool::default(), fails: u32::MAX }));
    for _ in 0..=MAX_SPOOL_TRIES {
        assert_eq!(b.unusable_assets(), 0);
        b.receive(part(hash, 16, 0, b"not really a png")).unwrap();
        b.retry_put_off();
        let _ = b.settle(&mut joined).unwrap();
    }
    assert_eq!((b.unusable_assets(), b.waiting_for_assets()), (1, 0));
    assert!(!b.puts_off());
    assert!(!joined.document().canvases()[&canvas()].nodes().contains_key(&nid(1)));
}

/// A spool in memory with as much room as the test gives it.
struct Cramped {
    inner: MemorySpool,
    budget: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Spool for Cramped {
    fn limit(&self) -> u64 {
        self.inner.limit()
    }

    fn budget(&self) -> u64 {
        self.budget.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn begin(&mut self, hash: Blake3, total: u64) -> Result<(), Error> {
        self.inner.begin(hash, total)
    }

    fn append(&mut self, hash: &Blake3, bytes: &[u8]) -> Result<(), Error> {
        self.inner.append(hash, bytes)
    }

    fn finish(&mut self, hash: &Blake3) -> Result<nodecraft_format::asset_source::AssetRange, Error> {
        self.inner.finish(hash)
    }

    fn discard(&mut self, hash: &Blake3) {
        self.inner.discard(hash);
    }
}

#[test]
fn an_asset_with_no_room_in_the_spool_is_asked_for_again_only_once_it_fits() {
    let budget = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(10));
    let (session, mut b, mut joined, hash) = asking_into(Box::new(Cramped { inner: MemorySpool::default(), budget: budget.clone() }));
    let bytes = b"not really a png";
    b.receive(part(hash, 16, 0, bytes)).unwrap();
    assert_eq!((b.waiting_for_assets(), b.unusable_assets()), (1, 0));
    // However often the host tries, nothing is asked for while there is no room.
    for _ in 0..3 {
        assert!(!b.retry_put_off());
        assert!(b.settle(&mut joined).unwrap().is_empty());
    }
    assert!(b.puts_off());
    budget.store(64, std::sync::atomic::Ordering::Relaxed);
    assert!(b.retry_put_off());
    assert_eq!(b.settle(&mut joined).unwrap(), vec![Frame::AssetGet(vec![*hash.as_bytes()])]);
    b.receive(part(hash, 16, 0, bytes)).unwrap();
    assert!(b.settle(&mut joined).unwrap().is_empty());
    assert_eq!(joined.document(), session.document());
    assert!(!b.puts_off());
}

#[test]
fn sealing_waits_out_a_busy_or_full_storage_and_gives_up_on_one_that_cant_keep_it() {
    assert!(super::seal_waits(ErrorKind::Busy, u32::MAX));
    // Another transfer, a long save say, holds the storage for minutes: still tried.
    assert!(super::seal_waits(ErrorKind::Conflict, 60));
    assert!(!super::seal_waits(ErrorKind::Conflict, super::MAX_SEAL_TRIES));
    assert!(!super::seal_waits(ErrorKind::InvalidInput, 0));
    assert!(!super::seal_waits(ErrorKind::Unsupported, 0));
}

#[test]
fn a_large_asset_is_sent_a_stretch_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = on_disk(empty(), dir.path());
    let len = nodecraft_sync::WINDOW_BYTES as usize + 3;
    let bytes: std::sync::Arc<[u8]> = noise(len).into();
    let range =
        nodecraft_format::asset_source::AssetRange::new(std::sync::Arc::new(nodecraft_format::asset_source::MemorySource::new(bytes.clone())), 0, len as u64)
            .unwrap();
    let hash = session.import_asset_from(&range, &Default::default(), &Default::default()).unwrap();
    // Asked whole: the first part, then as asked, a window at most.
    let mut frames = super::Out::Asset(hash, Stretch::Whole).frames(session.assets());
    assert_eq!(frames.len(), 1);
    let window = Stretch::From { offset: nodecraft_sync::PART_BYTES as u64, len: 3 * nodecraft_sync::WINDOW_BYTES };
    frames.extend(super::Out::Asset(hash, window).frames(session.assets()));
    assert_eq!(frames.len(), 1 + nodecraft_sync::WINDOW_BYTES as usize / nodecraft_sync::PART_BYTES);
    let mut at = 0;
    for frame in &frames {
        let Frame::AssetPart { total, offset, bytes: part, .. } = frame else { panic!("{frame:?}") };
        assert_eq!((*total, *offset), (len as u64, at));
        assert_eq!(&part[..], &bytes[at as usize..at as usize + part.len()]);
        at += part.len() as u64;
    }
    // The rest, as asked; nothing past the end, nor of an asset it doesn't hold.
    assert_eq!(at, len as u64);
    let [Frame::AssetPart { offset, bytes: rest, .. }] = &super::Out::Asset(hash, Stretch::From { offset: at - 3, len: 100 }).frames(session.assets())[..]
    else {
        panic!()
    };
    assert_eq!((*offset, &rest[..]), (at - 3, &bytes[len - 3..]));
    assert!(super::Out::Asset(hash, Stretch::From { offset: len as u64, len: 1 }).frames(session.assets()).is_empty());
    assert!(super::Out::Asset(Blake3::from_bytes([4; 32]), Stretch::Whole).frames(session.assets()).is_empty());
}

#[test]
fn many_asks_are_answered_a_few_at_a_time() {
    let (session, asset) = sharer();
    let mut a = Collab::share(&session, room_id()).unwrap();
    for offset in 0..10 {
        assert!(a.receive(Frame::AssetFrom { hash: *asset.hash.as_bytes(), offset, len: 1 }).unwrap().is_empty());
    }
    let mut answered = 0;
    while a.owes_assets() {
        let sent = a.publish(&session).unwrap();
        assert!((1..=2).contains(&sent.len()), "{sent:?}");
        answered += sent.len();
    }
    assert_eq!(answered, 10);
    assert!(a.publish(&session).unwrap().is_empty());
}

fn here(x: f32) -> Presence {
    Presence { canvas: Some(canvas()), cursor: Some([x, 0.0]), selection: vec![nid(1)] }
}

#[test]
fn each_person_hears_where_the_others_are_until_they_go() {
    let (session, _) = sharer();
    let mut net = Net::new();
    let collab = Collab::share(&session, room_id()).unwrap();
    net.enter(Person { id: 1, collab, session: Some(session) });
    net.enter(Person { id: 2, collab: Collab::join(room_id()), session: None });
    // Saying the same place twice sends nothing; a place off the canvas is refused here.
    let frame = net.collab(1).set_presence(here(3.0)).unwrap().unwrap();
    assert!(net.collab(1).set_presence(here(3.0)).unwrap().is_none());
    assert!(net.collab(1).set_presence(Presence { cursor: Some([f32::INFINITY, 0.0]), ..here(0.0) }).is_err());
    let out = net.room.handle(1, frame);
    net.queue.extend(out);
    net.settle();
    let seen: Vec<_> = net.collab(2).people().cloned().collect();
    assert_eq!(seen, vec![nodecraft_sync::Person { peer: 1, name: "Owner".into(), role: Role::Owner, presence: here(3.0), link: None }]);
    // Whoever came is there at once, though it hasn't said where it is.
    let nowhere = Presence::default();
    let seen: Vec<_> = net.collab(1).people().cloned().collect();
    assert_eq!(seen, vec![nodecraft_sync::Person { peer: 2, name: "Owner".into(), role: Role::Owner, presence: nowhere, link: None }]);
    // On a new connection the place is said again, and who was there is forgotten until then.
    let collab = net.collab(1);
    collab.hello();
    assert!(collab.people().next().is_none());
    let owner = net.people.iter_mut().find(|p| p.id == 1).unwrap();
    let again = owner.collab.publish(owner.session.as_ref().unwrap()).unwrap();
    assert!(again.contains(&Frame::Presence(here(3.0))), "{again:?}");
    // Once person 1 has gone, person 2 no longer sees them.
    net.drop_out(1);
    net.settle();
    assert_eq!(net.collab(2).people().count(), 0);
}

#[test]
fn a_place_said_after_a_reconnect_isnt_undone_by_the_one_queued_for_it() {
    let (session, _) = sharer();
    let mut collab = Collab::share(&session, room_id()).unwrap();
    collab.set_presence(here(3.0)).unwrap();
    collab.hello();
    let frame = collab.set_presence(here(4.0)).unwrap();
    assert_eq!(frame, Some(Frame::Presence(here(4.0))));
    let next = collab.publish(&session).unwrap();
    assert!(!next.iter().any(|frame| matches!(frame, Frame::Presence(_))), "{next:?}");
}

#[test]
fn only_so_many_people_are_kept_and_one_who_goes_makes_room() {
    let mut collab = Collab::join(room_id());
    let person = |peer| Frame::Person(Box::new(nodecraft_sync::Person { peer, name: format!("P{peer}"), role: Role::View, presence: here(1.0), link: None }));
    for peer in 0..super::MAX_PEOPLE as u64 + 10 {
        collab.receive(person(peer)).unwrap();
    }
    assert_eq!(collab.people().count(), super::MAX_PEOPLE);
    // Those already kept still move.
    collab.receive(Frame::Person(Box::new(nodecraft_sync::Person { peer: 0, name: "P0".into(), role: Role::View, presence: here(2.0), link: None }))).unwrap();
    assert_eq!(collab.people().next().map(|p| p.presence.clone()), Some(here(2.0)));
    collab.receive(Frame::Gone(0)).unwrap();
    collab.receive(person(1000)).unwrap();
    assert!(collab.people().any(|p| p.peer == 1000));
}

mod busy855;

/// Changes the shared document as a newer NodeCraft would: `edit` writes its entries.
fn written_by_newer(net: &mut Net, from: Peer, edit: impl FnOnce(&mut yrs::TransactionMut<'_>)) {
    use yrs::updates::decoder::Decode;
    use yrs::{ReadTxn, Transact};
    let doc = yrs::Doc::new();
    doc.transact_mut().apply_update(yrs::Update::decode_v1(&net.room.document().unwrap()).unwrap()).unwrap();
    let before = doc.transact().state_vector();
    edit(&mut doc.transact_mut());
    let update = doc.transact().encode_diff_v1(&before);
    let outs = net.room.handle(from, Frame::Update(update.clone()));
    net.queue.extend(outs);
    // The relay sends nobody their own; here that one has it from the newer version beside it.
    net.queue.push(Out::Send(from, Frame::Update(update)));
    net.settle();
}

/// Beside someone with a newer version: what this one can't read is said and kept; a format it
/// would damage makes the session read only, the owner's too, until the sharing stops.
#[test]
fn a_newer_version_in_the_room_is_said_and_a_newer_format_is_only_read() {
    use yrs::{Map, WriteTxn};
    let (session, _) = sharer();
    let mut net = Net::new();
    let collab = Collab::share(&session, room_id()).unwrap();
    net.enter(Person { id: 1, collab, session: Some(session) });
    net.enter(Person { id: 2, collab: Collab::join(room_id()), session: None });
    assert_eq!(net.collab(1).needs_newer(), NeedsNewer::default());
    let key = format!("{}/{}", canvas(), nid(9));
    written_by_newer(&mut net, 2, |txn| {
        txn.get_or_insert_map("nodes").insert(txn, key.clone(), json!({"id": nid(9), "kind": ["text", 2]}).to_string());
    });
    assert_eq!(net.collab(1).needs_newer(), NeedsNewer { parts: 1, read_only: false });
    let said = net.collab(1).take_needs_newer().unwrap();
    assert!(said.starts_with("1 part of this project was made with a newer NodeCraft"), "{said}");
    assert_eq!(net.collab(1).take_needs_newer(), None, "said once");
    // Both go on editing, and what they can't read stays.
    add(net.session(1), 5);
    net.settle();
    assert!(net.session(2).document().canvases()[&canvas()].nodes().contains_key(&nid(5)));
    assert_eq!(net.collab(2).needs_newer().parts, 1);

    written_by_newer(&mut net, 2, |txn| {
        txn.get_or_insert_map("meta").insert(txn, "schema", (nodecraft_sync::SCHEMA + 1).to_string());
    });
    assert!(net.collab(1).needs_newer().read_only);
    assert!(net.collab(1).take_needs_newer().unwrap().contains("You can only look at the project"));
    assert_eq!(net.collab(1).role(), Some(Role::Owner), "the room's owner still, links and all");
    let add_card = json!({"canvas": canvas(), "node": Node::new(nid(6), "text")});
    for id in [1, 2] {
        let refused = net.session(id).dispatch("node.add", &add_card).unwrap_err();
        assert!(refused.kind == ErrorKind::Forbidden && refused.message.contains("update NodeCraft"), "{id} would damage it: {refused:?}");
        assert!(net.session(id).access().copies().is_ok(), "{id} may still keep a copy");
    }
    net.settle();
    let theirs = net.session(2).document().clone();
    assert_eq!(net.session(1).document(), &theirs);
}

/// What was changed here and not sent when a newer format comes in can't go out any more. It isn't
/// undone to match the room either: the sharing ends and the session keeps it. A version that may
/// write the format sends it when it goes back into the room.
#[test]
fn a_newer_format_doesnt_undo_what_wasnt_sent() {
    use yrs::{Map, WriteTxn};
    for role in ["edit", "comment"] {
        let (mut net, _) = with_link(role);
        let theirs = net.session(2).document().clone();
        // Made just as the newer version's update is on its way.
        let mut late = net.drop_out(2);
        let session = late.session.as_mut().unwrap();
        if role == "edit" {
            add(session, 9);
        } else {
            session.dispatch("comment.create", &note(10, "Lovely light")).unwrap();
        }
        let mine = session.document().clone();
        assert_ne!(mine, theirs);
        written_by_newer(&mut net, 1, |txn| {
            txn.get_or_insert_map("meta").insert(txn, "schema", (nodecraft_sync::SCHEMA + 1).to_string());
        });
        late.collab.receive(Frame::Update(net.room.document().unwrap())).unwrap();
        let session = late.session.as_mut().unwrap();
        let ended = late.collab.settle(session).unwrap_err();
        assert!(ended.kind == ErrorKind::Unsupported && ended.message.contains("newer NodeCraft"), "{ended:?}");
        assert_eq!(session.document(), &mine, "{role}: what was made here stays");
        // What a version that can write it would start from: the change still counts as made here.
        let agreed = late.collab.agreed().unwrap().unwrap();
        assert!(nodecraft_sync::Mirror::resume(&agreed).unwrap().differs(&mine).unwrap(), "{role}");
    }
}

/// Canvases made, copied, renamed and removed in a shared project (#1226): everyone ends with the
/// same ones, whoever does what at once, and an undo gives a removed canvas back to all.
#[test]
fn canvases_made_copied_and_removed_reach_everyone() {
    let (session, _) = sharer();
    let mut net = Net::new();
    let collab = Collab::share(&session, room_id()).unwrap();
    net.enter(Person { id: 1, collab, session: Some(session) });
    net.enter(Person { id: 2, collab: Collab::join(room_id()), session: None });
    let (copy, other) = (CanvasId::from_bytes([0x21; 16]), CanvasId::from_bytes([0x22; 16]));
    let same = |net: &mut Net| {
        net.settle();
        let first = net.session(1).document().clone();
        assert_eq!(net.session(2).document(), &first);
        first
    };
    net.session(1).dispatch("canvas.duplicate", &json!({"canvas": canvas(), "copy": copy})).unwrap();
    net.session(2).dispatch("canvas.create", &json!({"canvas": other, "title": "Theirs"})).unwrap();
    let both = same(&mut net);
    assert_eq!((both.canvases().len(), both.canvases()[&copy].nodes().len()), (3, 1));

    // A removal reaches the other, and so does taking it back.
    net.session(1).dispatch("canvas.remove", &json!({"canvas": copy})).unwrap();
    assert!(!same(&mut net).canvases().contains_key(&copy));
    net.session(1).dispatch("edit.undo", &json!({})).unwrap();
    assert_eq!(same(&mut net), both);

    // One removes the canvas the other is working on: both end with the same, whichever stands.
    net.session(1).dispatch("canvas.remove", &json!({"canvas": copy})).unwrap();
    net.session(2).dispatch("canvas.rename", &json!({"canvas": copy, "title": "Still here"})).unwrap();
    let after = same(&mut net);
    // Its undo brings the canvas back to both, whatever became of the rename.
    if !after.canvases().contains_key(&copy) {
        net.session(1).dispatch("edit.undo", &json!({})).unwrap();
        assert_eq!(same(&mut net).canvases()[&copy].nodes().len(), 1);
    }

    // Both take away what each believes isn't the last canvas.
    let ids: Vec<CanvasId> = same(&mut net).canvases().keys().copied().collect();
    for id in ids.iter().skip(2) {
        net.session(1).dispatch("canvas.remove", &json!({"canvas": id})).unwrap();
    }
    same(&mut net);
    net.session(1).dispatch("canvas.remove", &json!({"canvas": ids[0]})).unwrap();
    net.session(2).dispatch("canvas.remove", &json!({"canvas": ids[1]})).unwrap();
    let none = same(&mut net);
    assert!(none.canvases().is_empty());
    // An empty project is one to go on with.
    net.session(2).dispatch("canvas.create", &json!({"canvas": CanvasId::from_bytes([0x23; 16])})).unwrap();
    assert_eq!(same(&mut net).canvases().len(), 1);
}

#[test]
fn a_link_that_ran_out_is_no_longer_listed_and_is_soon_taken_back_too() {
    let owner = Some(Role::Owner);
    let mut links = Links::default();
    let made = links.request(owner, &json!({"op": "create", "role": "edit", "name": "Ana", "expires": NOW + 60}), NOW).unwrap();
    links.request(owner, &json!({"op": "create", "role": "view", "name": "Bo"}), NOW).unwrap();
    links.take();
    assert!(links.expire(NOW + 59).is_empty());
    // The relay says it has expired; for a moment the owner leaves that to it.
    let listed = links.request(owner, &json!({"op": "list"}), NOW + 60).unwrap();
    assert_eq!(listed["links"].as_array().unwrap().len(), 1);
    assert!(links.expire(NOW + 60).is_empty() && links.take().is_empty());
    let gone = links.request(owner, &json!({"op": "update", "id": made["id"], "role": "view", "name": "Ana"}), NOW + 60).unwrap_err();
    assert_eq!(gone.kind, ErrorKind::NotFound);
    let lapsed = links.expire(NOW + 65);
    assert_eq!(lapsed.iter().map(|grant| grant.name.as_str()).collect::<Vec<_>>(), ["Ana"]);
    assert!(matches!(&links.take()[..], [Frame::LinkRevoke(_)]));
    assert!(links.expire(NOW + 66).is_empty());
    assert!(matches!(&links.again()[..], [Frame::LinkPut { .. }]));
}

#[test]
fn someone_with_the_join_link_goes_in_under_the_name_they_give_themselves() {
    let hello = |collab: Collab| match collab.called(Some("Cleo".into())).hello() {
        Frame::Hello { name, .. } => name,
        Frame::HelloLink { .. } => None,
        other => panic!("{other:?}"),
    };
    assert_eq!(hello(Collab::join(room_id())).as_deref(), Some("Cleo"));
    // A link says who it is for.
    assert_eq!(hello(Collab::join_link(LinkKey::from_bytes([1; 32]))), None);
    let Frame::Hello { name, .. } = Collab::join(room_id()).called(Some("a\nb".into())).hello() else { panic!("a hello") };
    assert_eq!(name, None);
}
