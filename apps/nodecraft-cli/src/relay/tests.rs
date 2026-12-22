//! The relay's limits, against one running in this process.
use super::*;
use nodecraft_sync::{Mirror, RoomId};
use tungstenite::stream::MaybeTlsStream;

type Client = WebSocket<MaybeTlsStream<TcpStream>>;

fn relay(limits: Limits) -> String {
    let relay = start(SocketAddr::from(([127, 0, 0, 1], 0)), None, None, limits).unwrap();
    format!("ws://{}/", relay.addr)
}

fn room(n: u8) -> RoomId {
    RoomId::from_bytes([n; 32])
}

fn connect(url: &str) -> Client {
    let (socket, _) = tungstenite::connect(url).unwrap();
    if let MaybeTlsStream::Plain(tcp) = socket.get_ref() {
        tcp.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    }
    socket
}

fn say(client: &mut Client, frame: &Frame) {
    client.send(Message::binary(frame.encode().unwrap())).unwrap();
}

fn hello(url: &str, n: u8) -> Client {
    let mut client = connect(url);
    say(&mut client, &Frame::Hello { protocol: PROTOCOL, room: room(n) });
    client
}

/// The next frame, or why there is none: the connection ended (`None`) or nothing came in time.
fn next(client: &mut Client, within: Duration) -> Result<Option<Frame>, &'static str> {
    let started = Instant::now();
    while started.elapsed() < within {
        match client.read() {
            Ok(Message::Binary(bytes)) => return Ok(Some(Frame::decode(&bytes).unwrap())),
            Ok(Message::Close(_)) => return Ok(None),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return Ok(None),
        }
    }
    Err("nothing came")
}

fn wait_for(client: &mut Client, what: &str, wanted: impl Fn(&Frame) -> bool) -> Frame {
    for _ in 0..10_000 {
        match next(client, Duration::from_secs(20)) {
            Ok(Some(frame)) if wanted(&frame) => return frame,
            Ok(Some(_)) => {}
            Ok(None) => panic!("{what}: the relay hung up"),
            Err(_) => panic!("{what}: never came"),
        }
    }
    panic!("{what}: never came")
}

fn asset(n: u8, len: usize) -> ([u8; 32], Vec<u8>) {
    let bytes = vec![n; len];
    (*blake3::hash(&bytes).as_bytes(), bytes)
}

/// More media than may wait for one peer, asked for in one go as NodeCraft 0.6.0 asks: all of it
/// comes, on the one connection.
#[test]
fn a_guest_asking_for_more_than_may_wait_gets_it_all_on_one_connection() {
    let url = relay(Limits::default());
    let mut owner = hello(&url, 1);
    let len = 15 << 20;
    let count = u8::try_from(MAX_WAITING_BYTES / len + 2).unwrap();
    let hashes: Vec<[u8; 32]> = (0..count)
        .map(|n| {
            let (hash, bytes) = asset(n, len);
            say(&mut owner, &Frame::AssetPut { hash, bytes });
            hash
        })
        .collect();
    // The room has the last of them once it answers for it.
    say(&mut owner, &Frame::AssetGet(vec![hashes[hashes.len() - 1]]));
    wait_for(&mut owner, "the last asset", |frame| matches!(frame, Frame::AssetPut { .. }));

    let mut guest = hello(&url, 1);
    say(&mut guest, &Frame::AssetGet(hashes.clone()));
    // Slow to start reading, so the relay has queued whatever it will.
    thread::sleep(Duration::from_millis(500));
    let mut left: BTreeSet<[u8; 32]> = hashes.into_iter().collect();
    while !left.is_empty() {
        let Frame::AssetPut { hash, .. } = wait_for(&mut guest, "an asset", |frame| matches!(frame, Frame::AssetPut { .. })) else { continue };
        assert!(left.remove(&hash), "each comes once");
    }
}

/// An edit goes ahead of the images a guest is still taking.
#[test]
fn an_edit_overtakes_the_assets_that_wait() {
    let url = relay(Limits::default());
    let mut owner = hello(&url, 1);
    let hashes: Vec<[u8; 32]> = (0..12)
        .map(|n| {
            let (hash, bytes) = asset(n, 8 << 20);
            say(&mut owner, &Frame::AssetPut { hash, bytes });
            hash
        })
        .collect();
    say(&mut owner, &Frame::AssetGet(vec![hashes[11]]));
    wait_for(&mut owner, "the last asset", |frame| matches!(frame, Frame::AssetPut { .. }));
    let mut guest = hello(&url, 1);
    say(&mut guest, &Frame::AssetGet(hashes));
    thread::sleep(Duration::from_millis(300));
    let (_, update) = Mirror::share(&nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([1; 16]), "Shared").unwrap()).unwrap();
    say(&mut owner, &Frame::Update(update));
    thread::sleep(Duration::from_millis(300));
    let mut before = 0;
    loop {
        match next(&mut guest, Duration::from_secs(20)) {
            Ok(Some(Frame::Update(_))) => break,
            Ok(Some(Frame::AssetPut { .. })) => before += 1,
            Ok(Some(_)) => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(before < 6, "the edit waited behind {before} images");
}

/// A peer that stops answering is let go, and the others hear it has gone; one that says nothing
/// but answers pings stays.
#[test]
fn a_peer_that_stops_answering_is_let_go_and_a_quiet_one_is_not() {
    let url = relay(Limits { silent: Duration::from_millis(900) });
    let mut quiet = hello(&url, 1);
    let mut asleep = hello(&url, 1);
    say(&mut asleep, &Frame::Presence(nodecraft_sync::Presence::default()));
    wait_for(&mut quiet, "where the other is", |frame| matches!(frame, Frame::Person(_)));
    // `asleep` neither reads nor writes from here on, as a laptop with its lid shut; the socket
    // stays open. `quiet` only reads, which answers pings.
    let since = Instant::now();
    wait_for(&mut quiet, "the other's going", |frame| matches!(frame, Frame::Gone(_)));
    assert!(since.elapsed() < Duration::from_secs(10));
    assert!(next(&mut quiet, Duration::from_millis(2500)).is_err(), "still connected, with nothing to hear");
    drop(asleep);
}

fn in_room(rooms: &mut Rooms, room: RoomKey, peer: Peer) -> Arc<Queue> {
    let queue = Arc::new(Queue::default());
    rooms.peers.insert(peer, Inbox { room, queue: Arc::clone(&queue) });
    let outs = rooms.rooms.entry(room).or_default().join(peer);
    rooms.deliver(outs);
    queue
}

/// What the room keeps waits as the room's own copy; an update for many counts once.
#[test]
fn waiting_bytes_count_each_copy_once_and_not_what_the_room_keeps() {
    let mut rooms = Rooms::default();
    let queues: Vec<Arc<Queue>> = (1..=4).map(|peer| in_room(&mut rooms, [1; 32], peer)).collect();
    let before = rooms.queued.bytes();
    let (hash, bytes) = asset(1, 1 << 20);
    rooms.handle(1, Frame::AssetPut { hash, bytes });
    for _ in 0..50 {
        rooms.handle(2, Frame::AssetGet(vec![hash; 4096]));
    }
    assert_eq!(rooms.queued.bytes(), before, "asking for what the room keeps makes no copies");
    assert!(rooms.peers.contains_key(&2));
    let (_, bytes) = asset(2, 1 << 20);
    rooms.deliver(vec![Out::Share(vec![1, 2, 3, 4], Arc::new(Frame::Update(bytes)))]);
    assert!((1 << 20..2 << 20).contains(&(rooms.queued.bytes() - before)), "one copy: {}", rooms.queued.bytes() - before);
    // Everyone let go of it: nothing is counted.
    for (peer, queue) in (1..=4).zip(&queues) {
        assert!(queue.bytes() > 0);
        rooms.put_out(peer);
        assert_eq!(queue.bytes(), 0);
    }
    assert_eq!(rooms.queued.bytes(), 0);
}

/// Past what may wait in all, the peer with the most waiting goes; not the one sent to last.
#[test]
fn when_too_much_waits_the_one_furthest_behind_goes() {
    let mut rooms = Rooms::default();
    for peer in 1..=3 {
        in_room(&mut rooms, [1; 32], peer);
    }
    let update = |len| Arc::new(Frame::Update(vec![0; len]));
    rooms.deliver(vec![Out::Share(vec![2], update(3 << 20)), Out::Share(vec![1], update(1 << 20)), Out::Share(vec![3], update(1 << 20))]);
    rooms.relieve(4 << 20);
    assert_eq!(rooms.peers.keys().copied().collect::<Vec<_>>(), vec![1, 3]);
    assert!(rooms.queued.bytes() <= 4 << 20);
}

/// A peer that asks for the document over and over has one answer on its way, not one each time.
#[test]
fn asking_for_the_document_again_makes_no_pile_of_answers() {
    let url = relay(Limits::default());
    let mut owner = hello(&url, 1);
    let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([1; 16]), "Shared").unwrap();
    let canvas = nodecraft_types::CanvasId::from_bytes([2; 16]);
    let mut changes = vec![nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(canvas, "Main") }];
    for n in 0..80u8 {
        let mut card = nodecraft_graph::Node::new(nodecraft_types::NodeId::from_bytes([n; 16]), "text");
        card.params.insert("text".into(), nodecraft_types::Value::Text("x".repeat(40 << 10)));
        changes.push(nodecraft_graph::Change::AddNode { canvas, node: card });
    }
    nodecraft_graph::Changeset::new(changes).apply(&mut project).unwrap();
    let (_, update) = Mirror::share(&project).unwrap();
    say(&mut owner, &Frame::Step2(update));
    let ask = Frame::Step1(Mirror::join().state_vector().unwrap());
    let mut guest = hello(&url, 1);
    // Far more answers than may wait for one peer (some 96 MiB), were each made.
    for _ in 0..60 {
        say(&mut guest, &ask);
    }
    thread::sleep(Duration::from_millis(800));
    let answered = wait_for(&mut guest, "the document", |frame| matches!(frame, Frame::Step2(update) if update.len() > 3 << 20));
    drop(answered);
    say(&mut guest, &ask);
    wait_for(&mut guest, "the document again", |frame| matches!(frame, Frame::Step2(_)));
}
