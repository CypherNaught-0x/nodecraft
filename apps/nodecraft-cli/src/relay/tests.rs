//! The relay's limits, against one running in this process.
use super::*;
use nodecraft_sync::{Mirror, RoomId};
use tungstenite::stream::MaybeTlsStream;

#[path = "../../tests/support/certificate.rs"]
mod certificate;

use certificate::Certificate;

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
    say(&mut client, &Frame::Hello { protocol: PROTOCOL, room: room(n), token: None, name: None, links: false });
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

/// NodeCraft sends a large frame in fragments and reads in between: the relay puts it together, up
/// to the largest media there is, answers a ping that comes in the middle, and passes it on.
#[test]
fn a_frame_that_comes_in_fragments_is_taken_whole() {
    use tungstenite::protocol::frame::coding::{Data, OpCode};
    let url = relay(Limits::default());
    let mut owner = hello(&url, 1);
    let (hash, bytes) = asset(7, nodecraft_sync::MAX_ASSET_BYTES);
    let whole = Frame::AssetPut { hash, bytes }.encode().unwrap();
    let pieces: Vec<&[u8]> = whole.chunks(16 << 10).collect();
    for (at, piece) in pieces.iter().enumerate() {
        let kind = if at == 0 { Data::Binary } else { Data::Continue };
        let piece = tungstenite::protocol::frame::Frame::message(piece.to_vec(), OpCode::Data(kind), at + 1 == pieces.len());
        owner.send(Message::Frame(piece)).unwrap();
        if at == pieces.len() / 2 {
            owner.send(Message::Ping(b"still there?".to_vec().into())).unwrap();
            let started = Instant::now();
            loop {
                match owner.read() {
                    Ok(Message::Pong(said)) => break assert_eq!(&said[..], b"still there?"),
                    Ok(_) | Err(tungstenite::Error::Io(_)) => assert!(started.elapsed() < Duration::from_secs(20), "the ping wasn't answered"),
                    Err(e) => panic!("the relay hung up: {e}"),
                }
            }
        }
    }
    say(&mut owner, &Frame::AssetGet(vec![hash]));
    wait_for(&mut owner, "the asset", |frame| matches!(frame, Frame::AssetPut { .. }));
    let mut guest = hello(&url, 1);
    say(&mut guest, &Frame::AssetGet(vec![hash]));
    let Frame::AssetPut { hash: got, bytes } = wait_for(&mut guest, "the asset", |frame| matches!(frame, Frame::AssetPut { .. })) else { unreachable!() };
    assert_eq!((got, bytes.len()), (hash, nodecraft_sync::MAX_ASSET_BYTES));
}

/// Media the room has no room for comes from whoever has it. Asked for all in one go, as NodeCraft
/// 0.6.0 asks, it is more than may wait for a guest who takes it slowly: what doesn't fit comes
/// later, on the same connection.
#[test]
fn a_guest_gets_what_the_room_has_no_room_for_on_one_connection() {
    let url = relay(Limits { room_bytes: Some(1 << 20), ..Limits::default() });
    let len = 15 << 20;
    let count = u8::try_from(MAX_WAITING_BYTES / len + 3).unwrap();
    let assets: BTreeMap<[u8; 32], Vec<u8>> = (0..count).map(|n| asset(n, len)).collect();
    let mut left: BTreeSet<[u8; 32]> = assets.keys().copied().collect();
    let mut owner = hello(&url, 1);
    assert!(matches!(first(&mut owner), Frame::Step1(_)));
    let mut guest = hello(&url, 1);
    say(&mut guest, &Frame::AssetGet(left.iter().copied().collect()));
    // The guest reads nothing until the owner has sent each of them.
    let (sent, all_sent) = channel();
    let done = Arc::new(AtomicU64::new(0));
    let ended = Arc::clone(&done);
    let answering = thread::spawn(move || {
        let mut answered = 0;
        while ended.load(Ordering::SeqCst) == 0 {
            let Ok(Some(Frame::AssetGet(hashes))) = next(&mut owner, Duration::from_millis(200)) else { continue };
            for hash in hashes {
                say(&mut owner, &Frame::AssetPut { hash, bytes: assets[&hash].clone() });
                answered += 1;
                if answered == assets.len() {
                    let _ = sent.send(());
                }
            }
        }
    });
    all_sent.recv_timeout(Duration::from_secs(60)).unwrap();
    thread::sleep(Duration::from_millis(500));
    while !left.is_empty() {
        let Frame::AssetPut { hash, bytes } = wait_for(&mut guest, "an asset", |frame| matches!(frame, Frame::AssetPut { .. })) else { continue };
        assert_eq!(bytes.len(), len);
        assert!(left.remove(&hash), "each comes once");
    }
    done.store(1, Ordering::SeqCst);
    answering.join().unwrap();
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
    // Long enough that a busy computer, which may leave a thread waiting for a second, isn't taken
    // for silence.
    let silent = Duration::from_millis(2400);
    let url = relay(Limits { silent, ..Limits::default() });
    let mut quiet = hello(&url, 1);
    let mut asleep = hello(&url, 1);
    say(&mut asleep, &Frame::Presence(nodecraft_sync::Presence::default()));
    wait_for(&mut quiet, "where the other is", |frame| matches!(frame, Frame::Person(_)));
    // `asleep` neither reads nor writes from here on, as a laptop with its lid shut; the socket
    // stays open. `quiet` only reads, which answers pings.
    let since = Instant::now();
    wait_for(&mut quiet, "the other's going", |frame| matches!(frame, Frame::Gone(_)));
    assert!(since.elapsed() < Duration::from_secs(12));
    let after = next(&mut quiet, silent + Duration::from_millis(1200));
    assert!(after.is_err(), "still connected, with nothing to hear: {after:?}");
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
    // The room has it once it answers its owner with it.
    say(&mut owner, &ask);
    wait_for(&mut owner, "the document in the room", |frame| matches!(frame, Frame::Step2(_)));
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

fn hello_with(url: &str, n: u8, token: Option<nodecraft_sync::AccessToken>) -> Client {
    let mut client = connect(url);
    say(&mut client, &Frame::Hello { protocol: PROTOCOL, room: room(n), token, name: None, links: false });
    client
}

fn first(client: &mut Client) -> Frame {
    next(client, Duration::from_secs(20)).unwrap().expect("an answer")
}

/// Every place taken by rooms nobody shared anything in doesn't keep someone who does out.
#[test]
fn rooms_with_nothing_in_them_make_way_for_a_new_project() {
    let url = relay(Limits { blank: Duration::from_millis(400), ..Limits::default() });
    let mut idle: Vec<Client> = (0..MAX_ROOMS).map(|n| hello(&url, u8::try_from(n).unwrap())).collect();
    for client in &mut idle {
        assert!(matches!(first(client), Frame::Step1(_)));
    }
    // One of them has something in it, and isn't given up.
    let (_, update) = Mirror::share(&nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([1; 16]), "Shared").unwrap()).unwrap();
    say(&mut idle[0], &Frame::Step2(update));
    assert!(matches!(first(&mut hello(&url, 200)), Frame::RefusedForNow(why) if why.contains("no room for another project")), "not at once");
    thread::sleep(Duration::from_millis(500));
    assert!(matches!(first(&mut hello(&url, 200)), Frame::Step1(_)));
    // The one that made way was the first with nothing in it, and is told it may come back.
    assert!(matches!(first(&mut idle[1]), Frame::RefusedForNow(_)));
    assert!(matches!(first(&mut hello(&url, 0)), Frame::Step1(_)));
    // It hears of the one that came into its room just now, and is still there.
    assert!(matches!(first(&mut idle[0]), Frame::Person(_)));
    assert!(matches!(first(&mut idle[0]), Frame::Gone(_)));
    assert!(next(&mut idle[0], Duration::from_millis(200)).is_err(), "still in its room");
}

#[test]
fn one_address_has_only_so_many_connections_and_rooms() {
    let url = relay(Limits { count_loopback: true, per_address_connections: 4, per_address_rooms: 2, ..Limits::default() });
    let mut one = hello(&url, 1);
    let mut two = hello(&url, 2);
    assert!(matches!((first(&mut one), first(&mut two)), (Frame::Step1(_), Frame::Step1(_))));
    assert!(matches!(first(&mut hello(&url, 3)), Frame::RefusedForNow(why) if why.contains("your address")));
    // Joining a room that is open takes no place of its own.
    let mut joined = hello(&url, 1);
    assert!(matches!(first(&mut joined), Frame::Step1(_)));
    let until = Instant::now() + Duration::from_secs(20);
    // The one turned away may still be closing.
    let _fourth = loop {
        assert!(Instant::now() < until, "a fourth connection fits");
        if let Ok((socket, _)) = tungstenite::connect(&url) {
            break socket;
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert!(tungstenite::connect(&url).is_err(), "a fifth doesn't");
    // Leaving gives the place back.
    drop((one, joined));
    loop {
        assert!(Instant::now() < until, "a place never came free");
        if let Ok((mut socket, _)) = tungstenite::connect(&url) {
            say(&mut socket, &Frame::Hello { protocol: PROTOCOL, room: room(3), token: None, name: None, links: false });
            if matches!(first(&mut socket), Frame::Step1(_)) {
                break;
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// What the relay is started with on the command line is what it keeps to. That these limits do
/// something is tested here too; only that this machine counts is the test's own doing.
#[test]
fn the_limits_on_the_command_line_are_the_ones_the_relay_keeps_to() {
    let args = |line: &str| crate::relay_args(&line.split(' ').map(str::to_owned).collect::<Vec<_>>()).map(|args| args.limits);
    let limits = args("--per-address-connections 2 --per-address-rooms 1 --room-max-mib 3 --status-minutes 0").unwrap();
    assert_eq!((limits.per_address_connections, limits.per_address_rooms), (2, 1));
    assert_eq!((limits.room_bytes, limits.status, limits.behind_proxy), (Some(3 << 20), None, false));
    assert!(args("--behind-proxy --per-address-connections 256").unwrap().behind_proxy);
    for wrong in ["--per-address-connections 0", "--per-address-connections 257", "--per-address-connections", "--room-max-mib 0", "--room-max-mib 513"] {
        assert!(args(wrong).is_err(), "{wrong}");
    }

    let url = relay(Limits { count_loopback: true, ..limits });
    let (first, second) = (connect(&url), connect(&url));
    assert!(tungstenite::connect(&url).is_err(), "a third is one too many");
    // Leaving gives the place back.
    drop((first, second));
    let until = Instant::now() + Duration::from_secs(20);
    while tungstenite::connect(&url).is_err() {
        assert!(Instant::now() < until, "a place never came free");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_ipv6_network_counts_as_one_address_and_this_machine_or_a_proxy_as_none() {
    let limits = Limits::default();
    let at = |text: &str| limits.counted(text.parse().unwrap());
    assert_eq!(at("2001:db8:1:2:3:4:5:6"), at("2001:db8:1:2::1"));
    assert_ne!(at("2001:db8:1:2::1"), at("2001:db8:1:3::1"));
    assert_eq!(at("::ffff:192.0.2.7"), at("192.0.2.7"));
    assert!(at("192.0.2.7").is_some() && at("192.0.2.7") != at("192.0.2.8"));
    assert!(["127.0.0.1", "::1", "::ffff:127.0.0.1"].iter().all(|text| at(text).is_none()));
    let proxied = Limits { behind_proxy: true, ..Limits::default() };
    assert_eq!(proxied.counted("192.0.2.7".parse().unwrap()), None);
}

/// Only opening a project takes the token: whoever joins one needs none.
#[test]
fn a_relay_with_an_access_token_opens_a_project_only_for_who_has_it() {
    let token: nodecraft_sync::AccessToken = "a-word-of-sixteen".parse().unwrap();
    let url = relay(Limits { access: Some(token.hash()), ..Limits::default() });
    assert!(matches!(first(&mut hello_with(&url, 1, Some(nodecraft_sync::AccessToken::none()))), Frame::Refused(why) if why.contains("needs an access token")));
    let wrong = "another-word-altogether".parse().unwrap();
    assert!(matches!(first(&mut hello_with(&url, 1, Some(wrong))), Frame::Refused(why) if !why.contains("another-word")));
    // Someone joining before the project is there comes back for it.
    assert!(matches!(first(&mut hello(&url, 1)), Frame::RefusedForNow(_)));
    let mut owner = hello_with(&url, 1, Some(token));
    assert!(matches!(first(&mut owner), Frame::Step1(_)));
    assert!(matches!(first(&mut hello(&url, 1)), Frame::Step1(_)));
}

#[test]
fn the_status_line_counts_and_names_nobody() {
    let mut rooms = Rooms::default();
    rooms.open([7; 32], Room::new(), None);
    in_room(&mut rooms, [7; 32], 1);
    rooms.handle(1, Frame::AssetPut { hash: *blake3::hash(b"x").as_bytes(), bytes: b"x".to_vec() });
    assert_eq!(rooms.status(0), "In use: 1 of 64 projects, 1 people, 1 of 2048 MiB held, 1 of 1024 MiB on its way out, 0 MiB on its way in.");
}

/// What a peer has sent of a message counts until the message is dealt with, whatever comes
/// between its pieces; what comes between counts no longer than it is looked at.
#[test]
fn an_unfinished_message_counts_until_it_is_dealt_with() {
    use tungstenite::protocol::frame::Frame as Piece;
    use tungstenite::protocol::frame::coding::{Data, OpCode};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let client = thread::spawn(move || connect(&url));
    let (stream, _) = listener.accept().unwrap();
    let coming = Meter::default();
    let socket = tungstenite::accept(Watched::new(Stream::Plain(Socket::new(stream)), coming.clone())).unwrap();
    let mut client = client.join().unwrap();
    let mut line = Line::new(socket, Arc::new(Queue::default()), SILENT);
    let pass_until = |line: &mut Line, done: &dyn Fn(&Heard) -> bool| {
        for _ in 0..500 {
            let heard = line.pass();
            if done(&heard) {
                return;
            }
            assert!(matches!(heard, Heard::Nothing), "the line ended, or gave a message early");
        }
        panic!("never came");
    };
    // The handshake is dealt with once a first message is.
    client.send(Message::binary(vec![1])).unwrap();
    pass_until(&mut line, &|heard| matches!(heard, Heard::Frame(_)));
    assert!(coming.bytes() > 0, "it counts while it is dealt with");
    pass_until(&mut line, &|_| true);
    assert_eq!(coming.bytes(), 0);

    let len = 300 << 10;
    client.send(Message::Frame(Piece::message(vec![2; len], OpCode::Data(Data::Binary), false))).unwrap();
    for _ in 0..200 {
        client.send(Message::Ping(vec![3; 100].into())).unwrap();
    }
    for _ in 0..300 {
        pass_until(&mut line, &|_| true);
    }
    assert!((len..len + 64).contains(&coming.bytes()), "{} bytes counted", coming.bytes());
    client.send(Message::Frame(Piece::message(vec![4], OpCode::Data(Data::Continue), true))).unwrap();
    pass_until(&mut line, &|heard| matches!(heard, Heard::Frame(bytes) if bytes.len() == len + 1));
    pass_until(&mut line, &|_| true);
    assert_eq!(coming.bytes(), 0);
}

/// `len` bytes that don't repeat, so any lost, doubled or moved show.
fn noise(n: u8, len: usize) -> Vec<u8> {
    let mut bytes = vec![0; len];
    blake3::Hasher::new().update(&[n]).finalize_xof().fill(&mut bytes);
    bytes
}

/// A connection that takes a little at a time, some 8 MiB a second. While it pauses it says that
/// nothing has come, so whoever reads it gets to say something.
struct Slow<S> {
    stream: S,
    /// Bytes taken since it last paused.
    taken: usize,
}

impl<S: std::io::Read> std::io::Read for Slow<S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.taken >= 32 << 10 {
            self.taken = 0;
            thread::sleep(Duration::from_millis(4));
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        let most = buf.len().min(32 << 10);
        let n = self.stream.read(&mut buf[..most])?;
        self.taken += n;
        Ok(n)
    }
}

impl<S: std::io::Write> std::io::Write for Slow<S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// Sends two large frames to a peer that reads slowly, over `serve`'s and `connect`'s ends of a
/// connection, and checks that every byte comes, though it takes longer than a peer may be silent.
/// With `talks`, the peer says something every 20 ms meanwhile, as someone moving about does, and
/// the relay hears all of it.
fn a_slow_reader_gets_it_all<S: std::io::Read + std::io::Write>(
    talks: bool,
    serve: impl FnOnce(Socket) -> Stream + Send + 'static,
    connect: impl FnOnce(TcpStream) -> S,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let frames: Vec<([u8; 32], Vec<u8>)> = (0..2)
        .map(|n| {
            let bytes = noise(n, 16 << 20);
            (*blake3::hash(&bytes).as_bytes(), bytes)
        })
        .collect();
    let queue = Arc::new(Queue::default());
    for (hash, bytes) in &frames {
        queue.push_asset(*hash, Arc::new(Frame::AssetPut { hash: *hash, bytes: bytes.clone() }));
    }
    let (heard, hears) = channel();
    let relay = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        let socket = tungstenite::accept(Watched::new(serve(Socket::new(tcp)), Meter::default())).unwrap();
        let mut line = Line::new(socket, queue, Duration::from_secs(2));
        loop {
            match line.pass() {
                Heard::Frame(bytes) => _ = heard.send(bytes.to_vec()),
                Heard::Nothing => {}
                Heard::Ended => return,
            }
        }
    });
    let tcp = TcpStream::connect(addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let (mut client, _) = tungstenite::client(format!("ws://{addr}/"), Slow { stream: connect(tcp), taken: 0 }).unwrap();
    let started = Instant::now();
    let mut said = Vec::new();
    for (hash, bytes) in frames {
        let got = loop {
            assert!(started.elapsed() < Duration::from_secs(120), "never came");
            if talks && started.elapsed() >= Duration::from_millis(20) * u32::try_from(said.len()).unwrap() {
                let words = noise(u8::try_from(said.len() % 251).unwrap(), 60);
                client.send(Message::binary(words.clone())).unwrap();
                said.push(words);
            }
            match client.read() {
                Ok(Message::Binary(got)) => break Frame::decode(&got).unwrap(),
                Ok(_) => {}
                Err(tungstenite::Error::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("{error}, after {} messages", said.len()),
            }
        };
        assert!(matches!(got, Frame::AssetPut { hash: h, bytes: b } if h == hash && b == bytes), "what came isn't what was sent");
    }
    assert_eq!(talks, said.len() > 20, "{} messages", said.len());
    for words in said {
        assert!(hears.recv_timeout(Duration::from_secs(20)).unwrap() == words, "the relay heard something else");
    }
    drop(client);
    relay.join().unwrap();
}

#[test]
fn a_peer_that_reads_slowly_gets_large_frames_byte_for_byte() {
    a_slow_reader_gets_it_all(false, Stream::Plain, |tcp| tcp);
}

#[test]
fn a_peer_that_talks_while_it_reads_slowly_gets_them_too() {
    a_slow_reader_gets_it_all(true, Stream::Plain, |tcp| tcp);
}

/// The same over TLS, whose records are cut across what the socket takes: `load` says which.
/// Without `openssl` to make a certificate the test says so and passes.
fn a_slow_reader_over_tls_gets_it_all(talks: bool, load: fn(&std::path::Path, &std::path::Path) -> Result<Tls, String>) {
    let dir = tempfile::tempdir().unwrap();
    let Some(certificate) = Certificate::make(dir.path()) else { return };
    let tls = load(&certificate.cert, &certificate.key).unwrap();
    a_slow_reader_gets_it_all(talks, move |socket| tls.accept(socket).unwrap(), |tcp| certificate.connect(tcp));
}

/// Over the TLS the relay ships with on this platform. Not on Windows, which takes its key in
/// another form.
#[cfg(not(windows))]
#[test]
fn a_peer_that_reads_slowly_gets_large_frames_byte_for_byte_over_tls() {
    a_slow_reader_over_tls_gets_it_all(false, Tls::load);
}

#[cfg(not(windows))]
#[test]
fn a_peer_that_talks_while_it_reads_slowly_gets_them_too_over_tls() {
    a_slow_reader_over_tls_gets_it_all(true, Tls::load);
}

/// Over rustls, which the relay ships with on Linux, on every platform.
#[test]
fn a_peer_that_reads_slowly_gets_large_frames_byte_for_byte_over_rustls() {
    a_slow_reader_over_tls_gets_it_all(false, Tls::load_rustls);
}

#[test]
fn a_peer_that_talks_while_it_reads_slowly_gets_them_too_over_rustls() {
    a_slow_reader_over_tls_gets_it_all(true, Tls::load_rustls);
}

/// Over rustls, a write to a peer that takes nothing says so, whatever the peer sent meanwhile,
/// and leaves that to be read. What it said it took is what comes.
#[test]
fn a_write_over_rustls_never_reads_and_never_says_it_took_nothing() {
    use std::io::{ErrorKind, Read, Write};
    let dir = tempfile::tempdir().unwrap();
    let Some(certificate) = Certificate::make(dir.path()) else { return };
    let tls = Tls::load_rustls(&certificate.cert, &certificate.key).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let relay = thread::spawn(move || tls.accept(Socket::new(listener.accept().unwrap().0)).unwrap());
    let mut client = certificate.connect(TcpStream::connect(addr).unwrap());
    client.write_all(b"hello").unwrap();
    let mut stream = relay.join().unwrap();
    let mut words = [0; 5];
    stream.read_exact(&mut words).unwrap();
    assert_eq!(&words, b"hello");

    stream.socket().write_at_once(true);
    stream.socket().tcp().set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let sent = noise(9, 64 << 20);
    let mut at = 0;
    let mut full = 0;
    while full < 50 {
        match stream.write(&sent[at..(at + (64 << 10)).min(sent.len())]) {
            Ok(0) => panic!("a write took nothing and didn't say it would wait"),
            Ok(n) => at += n,
            Err(error) => {
                assert_eq!(error.kind(), ErrorKind::WouldBlock);
                full += 1;
                // What the peer said is there to be read, though nothing can go out.
                if full > 1 {
                    let mut words = [0; 10];
                    stream.read_exact(&mut words).unwrap();
                    assert_eq!(&words, b"still here");
                }
                // Something new from it lies there for the next write to stumble over.
                client.sock.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
                client.write_all(b"still here").unwrap();
            }
        }
        assert!(at < sent.len(), "the peer took 64 MiB without reading");
    }
    let draining = thread::spawn(move || {
        client.sock.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut came = vec![0; at];
        client.read_exact(&mut came).unwrap();
        came
    });
    stream.socket().write_at_once(false);
    stream.flush().unwrap();
    assert!(draining.join().unwrap() == sent[..at]);
}

/// The whole relay over rustls: someone who talks all the while takes an image slowly from a
/// room, on one connection, and the others hear them.
#[test]
fn a_guest_over_rustls_talks_while_it_takes_the_rooms_images_slowly() {
    let dir = tempfile::tempdir().unwrap();
    let Some(certificate) = Certificate::make(dir.path()) else { return };
    let tls = Tls::load_rustls(&certificate.cert, &certificate.key).unwrap();
    let any = SocketAddr::from(([127, 0, 0, 1], 0));
    let relay = start(any, None, Some((tls, any)), Limits { silent: Duration::from_secs(2), ..Limits::default() }).unwrap();
    let mut owner = hello(&format!("ws://{}/", relay.addr), 1);
    let bytes = noise(1, 16 << 20);
    let hash = *blake3::hash(&bytes).as_bytes();
    say(&mut owner, &Frame::AssetPut { hash, bytes: bytes.clone() });
    say(&mut owner, &Frame::AssetGet(vec![hash]));
    wait_for(&mut owner, "the image in the room", |frame| matches!(frame, Frame::AssetPut { .. }));
    // The owner goes on listening, as its app does.
    let listening = thread::spawn(move || {
        let mut moves = 0;
        while let Ok(Some(frame)) = next(&mut owner, Duration::from_secs(20)) {
            match frame {
                Frame::Person(_) => moves += 1,
                Frame::Gone(_) => break,
                _ => {}
            }
        }
        moves
    });

    let tcp = TcpStream::connect(relay.secure.unwrap()).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let (mut guest, _) = tungstenite::client("wss://localhost/", Slow { stream: certificate.connect(tcp), taken: 0 }).unwrap();
    let tell = |guest: &mut WebSocket<Slow<certificate::Client>>, frame: Frame| guest.send(Message::binary(frame.encode().unwrap())).unwrap();
    tell(&mut guest, Frame::Hello { protocol: PROTOCOL, room: room(1), token: None, name: None, links: false });
    tell(&mut guest, Frame::AssetGet(vec![hash]));
    let started = Instant::now();
    let mut moved = 0u16;
    let canvas = nodecraft_types::CanvasId::from_bytes([2; 16]);
    loop {
        assert!(started.elapsed() < Duration::from_secs(60), "never came");
        if started.elapsed() >= Duration::from_millis(30) * u32::from(moved) {
            moved += 1;
            let presence = nodecraft_sync::Presence { canvas: Some(canvas), cursor: Some([f32::from(moved), 0.0]), ..Default::default() };
            tell(&mut guest, Frame::Presence(presence));
        }
        match guest.read() {
            Ok(Message::Binary(got)) => {
                if let Frame::AssetPut { bytes: got, .. } = Frame::decode(&got).unwrap() {
                    assert!(got == bytes, "what came isn't what was sent");
                    break;
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => panic!("{error}, after {moved} moves"),
        }
    }
    drop(guest);
    assert!(listening.join().unwrap() > 10, "the owner sees them move");
}

/// Once writes are to say at once what they took, one that says it would have to wait took
/// nothing: exactly what the others said is what comes. Reads go on waiting.
#[test]
fn a_write_that_would_wait_took_nothing() {
    use std::io::{ErrorKind, Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let mut socket = Socket::new(listener.accept().unwrap().0);
    socket.tcp().set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    socket.tcp().set_write_timeout(Some(Duration::from_secs(5))).unwrap();
    socket.write_at_once(true);
    let sent = noise(7, 64 << 20);
    let (mut at, mut read) = (0, 0);
    let mut full = 0;
    // Fills what lies between them, then drains half of it, a few times over.
    while full < 5 {
        let started = Instant::now();
        let written = socket.write(&sent[at..(at + (64 << 10)).min(sent.len())]);
        assert!(started.elapsed() < Duration::from_secs(4), "a write waited");
        match written {
            Ok(n) => at += n,
            Err(error) => {
                assert_eq!(error.kind(), ErrorKind::WouldBlock);
                full += 1;
                let before = Instant::now();
                assert!(matches!(socket.read(&mut [0; 8]).unwrap_err().kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut));
                assert!(before.elapsed() > Duration::from_millis(50), "a read waits");
                let mut some = vec![0; (at - read) / 2];
                peer.read_exact(&mut some).unwrap();
                assert!(some == sent[read..read + some.len()]);
                read += some.len();
            }
        }
        assert!(at < sent.len(), "the peer took 64 MiB without reading");
    }
    drop(socket);
    let mut rest = Vec::new();
    peer.read_to_end(&mut rest).unwrap();
    assert!(rest == sent[read..at], "{} came of {}", rest.len(), at - read);
}

/// The rooms and the store of a relay, driven a pass at a time rather than by its threads.
struct Kept {
    rooms: Mutex<Rooms>,
    store: Mutex<Store>,
    saver: Saver,
    dir: tempfile::TempDir,
    canvas: nodecraft_types::CanvasId,
    project: nodecraft_graph::Project,
    mirror: Mirror,
}

const OWNER: Peer = 1;
const KEPT: RoomKey = [3; 32];
/// Longer than any test takes.
const KEEP: u64 = 3600;

impl Kept {
    /// A room someone opened and shared a project in, kept by the store.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), KEEP, 1 << 30, now()).unwrap();
        let (wake, _) = channel();
        let mut rooms = Rooms { wake: Some(wake), ..Rooms::default() };
        rooms.open(KEPT, Room::new(), None);
        let canvas = nodecraft_types::CanvasId::from_bytes([2; 16]);
        let mut project = nodecraft_graph::Project::new(nodecraft_types::ProjectId::from_bytes([1; 16]), "Kept").unwrap();
        nodecraft_graph::Change::AddCanvas { canvas: nodecraft_graph::Canvas::new(canvas, "Main") }.apply(&mut project).unwrap();
        let (mirror, document) = Mirror::share(&project).unwrap();
        let mut kept = Self { rooms: Mutex::new(rooms), store: Mutex::new(store), saver: Saver::default(), dir, canvas, project, mirror };
        kept.join();
        kept.say(Frame::Update(document));
        kept.save();
        kept
    }

    fn join(&self) {
        let mut rooms = lock(&self.rooms);
        in_room(&mut rooms, KEPT, OWNER);
        rooms.touch(KEPT, false);
    }

    fn say(&self, frame: Frame) {
        let mut rooms = lock(&self.rooms);
        rooms.handle(OWNER, frame);
        rooms.touch(KEPT, false);
    }

    /// The owner adds card `n`.
    fn edit(&mut self, n: u8) {
        let node = nodecraft_graph::Node::new(nodecraft_types::NodeId::from_bytes([n; 16]), "text");
        nodecraft_graph::Change::AddNode { canvas: self.canvas, node }.apply(&mut self.project).unwrap();
        let update = self.mirror.publish(&self.project).unwrap().unwrap();
        self.say(Frame::Update(update));
    }

    fn leave(&self) {
        lock(&self.rooms).leave(OWNER);
    }

    fn save(&mut self) {
        self.saver.pass(&self.rooms, &self.store);
    }

    fn in_memory(&self) -> bool {
        lock(&self.rooms).rooms.contains_key(&KEPT)
    }

    /// What a peer coming in does before it is in: reads the room from the store.
    fn read(&self) -> (Room, BTreeSet<[u8; 32]>) {
        assert_eq!(lock(&self.rooms).start_reading(Some(&KEPT), None, None), Ok(Some(KEPT)));
        let mut store = lock(&self.store);
        (store.load(&KEPT).unwrap(), store.assets_of(&KEPT))
    }

    fn bring_back(&self, (room, assets): (Room, BTreeSet<[u8; 32]>)) {
        let mut rooms = lock(&self.rooms);
        rooms.stop_reading(&KEPT);
        assert!(rooms.bring_back(KEPT, room, assets, None));
    }

    /// The folder the store keeps the room's media in, there or not: with a file in its place
    /// nothing can be saved.
    fn media(&self) -> std::path::PathBuf {
        let room = std::fs::read_dir(self.dir.path()).unwrap().next().unwrap().unwrap();
        room.path().join("assets")
    }

    /// The cards a relay started again finds, and how many files.
    fn found(&self) -> (Vec<u8>, usize) {
        let mut store = Store::open(self.dir.path(), KEEP, 1 << 30, now()).unwrap();
        let room = store.load(&KEPT).unwrap();
        let mut mirror = Mirror::join();
        mirror.receive(&room.document().unwrap()).unwrap();
        let project = mirror.materialize().unwrap().unwrap().project;
        let cards = project.canvases().values().flat_map(|canvas| canvas.nodes().keys().map(|id| id.as_bytes()[0])).collect();
        (cards, room.assets().count())
    }
}

/// A save that failed puts off the next one while people are in the room. One that succeeded in
/// between, as everyone left, ends that: what whoever comes back then changes is saved.
#[test]
fn an_edit_after_a_failed_and_a_good_save_is_kept() {
    let mut relay = Kept::new();
    std::fs::remove_dir_all(relay.media()).unwrap();
    std::fs::write(relay.media(), "in the way").unwrap();
    relay.edit(1);
    relay.save();
    assert!(relay.saver.failed.contains_key(&KEPT), "the save was to fail");
    std::fs::remove_file(relay.media()).unwrap();
    relay.leave();
    relay.save();
    assert!(!relay.in_memory());
    assert_eq!(relay.found().0, [1]);

    relay.bring_back(relay.read());
    relay.join();
    relay.edit(2);
    relay.save();
    relay.leave();
    relay.save();
    assert!(!relay.in_memory());
    assert_eq!(relay.found().0, [1, 2]);
}

/// While the store can't keep a room, what is changed in it isn't held in parts: once it can, the
/// room is written whole.
#[test]
fn edits_made_while_the_store_cant_write_are_kept_once_it_can() {
    let mut relay = Kept::new();
    std::fs::remove_dir_all(relay.media()).unwrap();
    std::fs::write(relay.media(), "in the way").unwrap();
    relay.edit(1);
    relay.save();
    // Left and come back to while it still fails: it is read as the store last had it.
    relay.leave();
    relay.save();
    assert!(!relay.in_memory());
    relay.bring_back(relay.read());
    relay.join();
    // What the owner has goes to the room again, as when it connects.
    relay.say(Frame::Update(relay.mirror.update_for(&[0]).unwrap()));
    relay.edit(2);
    relay.save();
    std::fs::remove_file(relay.media()).unwrap();
    relay.edit(3);
    relay.save();
    relay.leave();
    relay.save();
    assert_eq!(relay.found().0, [1, 2, 3]);
}

/// The store may let a room go while someone coming in has just read it: what they read is then
/// all there is of it, and is written whole again, media too.
#[test]
fn a_room_the_store_let_go_while_it_was_read_is_written_whole_again() {
    let mut relay = Kept::new();
    let (hash, bytes) = asset(1, 1000);
    relay.say(Frame::AssetPut { hash, bytes });
    relay.edit(1);
    relay.leave();
    relay.save();
    assert!(!relay.in_memory());
    let read = relay.read();
    let index = {
        let mut store = lock(&relay.store);
        store.expire(now() + 2 * KEEP, &BTreeSet::new());
        store.index()
    };
    lock(&relay.rooms).stored(index);
    relay.bring_back(read);
    relay.join();
    relay.edit(2);
    relay.save();
    relay.leave();
    relay.save();
    assert_eq!(relay.found(), (vec![1, 2], 1));
}

/// A room being read is in use: the store keeps it, and once in memory it stays there until
/// whoever read it is in, so nobody gets an older one than the store has.
#[test]
fn a_room_being_read_stays() {
    let mut relay = Kept::new();
    relay.leave();
    relay.save();
    assert!(!relay.in_memory());
    let early = relay.read();
    assert!(lock(&relay.rooms).busy().contains(&KEPT));
    // Someone else is in and out meanwhile.
    relay.bring_back(relay.read());
    relay.join();
    relay.edit(1);
    relay.leave();
    relay.save();
    assert!(relay.in_memory());
    relay.bring_back(early);
    relay.join();
    relay.leave();
    relay.save();
    assert!(!relay.in_memory());
    assert_eq!(relay.found().0, [1]);
}
