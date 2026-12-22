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
    say(&mut client, &Frame::Hello { protocol: PROTOCOL, room: room(n), token: None });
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
    let url = relay(Limits { silent: Duration::from_millis(900), ..Limits::default() });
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
    say(&mut client, &Frame::Hello { protocol: PROTOCOL, room: room(n), token });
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
            say(&mut socket, &Frame::Hello { protocol: PROTOCOL, room: room(3), token: None });
            if matches!(first(&mut socket), Frame::Step1(_)) {
                break;
            }
        }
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

/// A connection that takes a little at a time, some 8 MiB a second.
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
fn a_slow_reader_gets_it_all<S: std::io::Read + std::io::Write>(serve: impl FnOnce(Socket) -> Stream + Send + 'static, connect: impl FnOnce(TcpStream) -> S) {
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
    let relay = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        let socket = tungstenite::accept(Watched::new(serve(Socket::new(tcp)), Meter::default())).unwrap();
        let mut line = Line::new(socket, queue, Duration::from_secs(2));
        while !matches!(line.pass(), Heard::Ended) {}
    });
    let tcp = TcpStream::connect(addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let (mut client, _) = tungstenite::client(format!("ws://{addr}/"), Slow { stream: connect(tcp), taken: 0 }).unwrap();
    for (hash, bytes) in frames {
        let got = loop {
            if let Message::Binary(got) = client.read().unwrap() {
                break Frame::decode(&got).unwrap();
            }
        };
        assert!(matches!(got, Frame::AssetPut { hash: h, bytes: b } if h == hash && b == bytes), "what came isn't what was sent");
    }
    drop(client);
    relay.join().unwrap();
}

#[test]
fn a_peer_that_reads_slowly_gets_large_frames_byte_for_byte() {
    a_slow_reader_gets_it_all(Stream::Plain, |tcp| tcp);
}

/// The same over TLS, whose records are cut across what the socket takes. The certificate is
/// made for the test; without `openssl` the test says so and passes. Not on Windows, which
/// takes another kind of key.
#[cfg(not(windows))]
#[test]
fn a_peer_that_reads_slowly_gets_large_frames_byte_for_byte_over_tls() {
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    let made = std::process::Command::new("openssl")
        .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost", "-keyout"])
        .arg(&key)
        .arg("-out")
        .arg(&cert)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let Ok(made) = made else {
        eprintln!("skipped: no openssl to make a test certificate");
        return;
    };
    assert!(made.success());
    let tls = Tls::load(&cert, &key).unwrap();
    #[cfg(target_os = "macos")]
    let connect = |tcp| native_tls::TlsConnector::builder().danger_accept_invalid_certs(true).build().unwrap().connect("localhost", tcp).unwrap();
    #[cfg(not(target_os = "macos"))]
    let connect = |tcp| {
        use rustls::pki_types::pem::PemObject;
        let mut roots = rustls::RootCertStore::empty();
        roots.add(rustls::pki_types::CertificateDer::from_pem_file(&cert).unwrap()).unwrap();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connection = rustls::ClientConnection::new(Arc::new(config), "localhost".try_into().unwrap()).unwrap();
        rustls::StreamOwned::new(connection, tcp)
    };
    a_slow_reader_gets_it_all(move |socket| tls.accept(socket).unwrap(), connect);
}

/// The handshake may take long; a pass may not, not even the first.
#[test]
fn a_line_reads_briefly_from_its_first_pass() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let client = thread::spawn(move || connect(&url));
    let (tcp, _) = listener.accept().unwrap();
    tcp.set_read_timeout(Some(HELLO_WITHIN)).unwrap();
    let same = tcp.try_clone().unwrap();
    let socket = tungstenite::accept(Watched::new(Stream::Plain(Socket::new(tcp)), Meter::default())).unwrap();
    let _line = Line::new(socket, Arc::new(Queue::default()), SILENT);
    assert!(same.read_timeout().unwrap().unwrap() < Duration::from_millis(100));
    drop(client.join().unwrap());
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
