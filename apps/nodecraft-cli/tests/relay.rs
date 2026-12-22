//! `nodecraft-cli relay` (#119): sessions shared through a real relay process end with the same
//! project, a stranger's frame is turned away, and a share link lets in only what it says (#121).
use std::io::{BufRead, BufReader, ErrorKind};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nodecraft_engine::Session;
use nodecraft_engine::collab::{Collab, joining};
use nodecraft_graph::{Canvas, Change, Changeset, Node, Project};
use nodecraft_sync::{Frame, LinkKey, Presence, Role, RoomId};
use nodecraft_types::{CanvasId, CommentId, NodeId, ProjectId};
use serde_json::json;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

struct Relay {
    child: Child,
    url: String,
    stderr: BufReader<std::process::ChildStderr>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn relay() -> Relay {
    relay_with(&[])
}

/// A relay started with `more` arguments after its listen address.
fn relay_with(more: &[&str]) -> Relay {
    let mut child = Command::new(env!("CARGO_BIN_EXE_nodecraft-cli"))
        .args(["relay", "--listen", "127.0.0.1:0"])
        .args(more)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    let url = line.split_whitespace().find(|word| word.starts_with("ws://") || word.starts_with("wss://")).unwrap().trim_end_matches('.').to_string();
    Relay { child, url, stderr }
}

fn canvas() -> CanvasId {
    CanvasId::from_bytes([2; 16])
}

fn room() -> RoomId {
    RoomId::from_bytes([7; 32])
}

struct Person {
    socket: Socket,
    collab: Collab,
    session: Option<Session>,
    /// Why the shared session ended for this person, once it has.
    ended: Option<String>,
}

impl Person {
    fn connect(relay: &Relay, mut collab: Collab, session: Option<Session>) -> Self {
        let (mut socket, _) = tungstenite::connect(&relay.url).unwrap();
        if let MaybeTlsStream::Plain(stream) = socket.get_ref() {
            stream.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        }
        socket.send(Message::binary(collab.hello().encode().unwrap())).unwrap();
        Self { socket, collab, session, ended: None }
    }

    fn send(&mut self, frames: Vec<Frame>) {
        for frame in frames {
            self.socket.send(Message::binary(frame.encode().unwrap())).unwrap();
        }
    }

    /// One turn of a host's loop: read what came, take it in, send what that makes.
    fn turn(&mut self) {
        if self.ended.is_some() {
            return;
        }
        loop {
            match self.socket.read() {
                Ok(Message::Binary(bytes)) => match self.collab.receive(Frame::decode(&bytes).unwrap()) {
                    Ok(replies) => self.send(replies),
                    Err(error) => {
                        self.ended = Some(error.to_string());
                        return;
                    }
                },
                Ok(_) => {}
                Err(tungstenite::Error::Io(error)) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                Err(error) => panic!("{error}"),
            }
        }
        if self.session.is_none()
            && let Some(id) = self.collab.project_id().unwrap()
        {
            self.session = Some(Session::new(joining(id).unwrap()).unwrap());
        }
        if let Some(session) = &mut self.session {
            let frames = self.collab.settle(session).unwrap();
            self.send(frames);
        }
    }

    fn document(&self) -> Option<&Project> {
        self.session.as_ref().map(Session::document)
    }
}

/// Turns everyone until `done` holds.
fn until(people: &mut [Person], done: impl Fn(&[Person]) -> bool) {
    let started = Instant::now();
    while !done(people) {
        assert!(started.elapsed() < Duration::from_secs(20), "the shared session never settled");
        for person in people.iter_mut() {
            person.turn();
        }
    }
}

fn same(people: &[Person], cards: usize) -> bool {
    let Some(first) = people.first().and_then(Person::document) else { return false };
    first.canvases().get(&canvas()).is_some_and(|c| c.nodes().len() == cards) && people.iter().all(|p| p.document() == Some(first))
}

fn add(person: &mut Person, n: u8) {
    let node = Node::new(NodeId::from_bytes([n; 16]), "text");
    person.session.as_mut().unwrap().dispatch("node.add", &json!({"canvas": canvas(), "node": node})).unwrap();
}

#[test]
fn people_sharing_through_the_relay_end_with_one_project() {
    let mut relay = relay();
    let mut project = Project::new(ProjectId::from_bytes([1; 16]), "Shared").unwrap();
    Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(canvas(), "Main") }]).apply(&mut project).unwrap();
    let session = Session::new(project).unwrap();
    let sharer = Person::connect(&relay, Collab::share(&session, room()).unwrap(), Some(session));
    let joiner = Person::connect(&relay, Collab::join(room()), None);
    let mut people = vec![sharer, joiner];
    until(&mut people, |p| same(p, 0));

    // Both add a card at once; both keep both.
    add(&mut people[0], 5);
    add(&mut people[1], 6);
    until(&mut people, |p| same(p, 2));

    // Someone later gets it all, though the sharer has gone.
    let sharer = people.remove(0);
    drop(sharer);
    people.push(Person::connect(&relay, Collab::join(room()), None));
    until(&mut people, |p| same(p, 2));

    // The room id is the room's key: the relay never writes it down.
    relay.child.kill().unwrap();
    let mut rest = String::new();
    while relay.stderr.read_line(&mut rest).is_ok_and(|n| n > 0) {}
    assert!(!rest.contains(&room().to_string()), "{rest}");
}

#[test]
fn where_each_person_is_reaches_the_others_through_the_relay_until_they_go() {
    let relay = relay();
    let mut project = Project::new(ProjectId::from_bytes([1; 16]), "Shared").unwrap();
    Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(canvas(), "Main") }]).apply(&mut project).unwrap();
    let session = Session::new(project).unwrap();
    let sharer = Person::connect(&relay, Collab::share(&session, room()).unwrap(), Some(session));
    let joiner = Person::connect(&relay, Collab::join(room()), None);
    let mut people = vec![sharer, joiner];
    until(&mut people, |p| same(p, 0));
    let here = Presence { canvas: Some(canvas()), cursor: Some([10.0, 20.0]), selection: Vec::new() };
    // Said twice at once: the relay holds the second back, but still passes on where it stopped.
    let first = Presence { cursor: Some([0.0, 0.0]), ..here.clone() };
    let frames = vec![people[0].collab.set_presence(first).unwrap().unwrap(), people[0].collab.set_presence(here.clone()).unwrap().unwrap()];
    people[0].send(frames);
    until(&mut people, |p| p[1].collab.people().any(|person| person.presence == here && person.name == "Owner"));
    // Once the sharer has gone, the joiner no longer sees them.
    let sharer = people.remove(0);
    drop(sharer);
    until(&mut people, |p| p[0].collab.people().next().is_none());
}

#[test]
fn a_share_link_lets_its_holder_comment_until_it_is_revoked() {
    let mut relay = relay();
    let mut project = Project::new(ProjectId::from_bytes([1; 16]), "Shared").unwrap();
    Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(canvas(), "Main") }]).apply(&mut project).unwrap();
    let session = Session::new(project).unwrap();
    let mut owner = Person::connect(&relay, Collab::share(&session, room()).unwrap(), Some(session));
    let made = owner.collab.links_request(&json!({"op": "create", "role": "comment", "name": "Ana"}), 0).unwrap();
    let key: LinkKey = made["key"].as_str().unwrap().parse().unwrap();
    let mut people = vec![owner];
    until(&mut people, |p| same(p, 0));

    // A key nobody made lets nobody in.
    people.push(Person::connect(&relay, Collab::join_link(LinkKey::from_bytes([9; 32])), None));
    until(&mut people, |p| p[1].ended.is_some());
    people.pop();

    people.push(Person::connect(&relay, Collab::join_link(key.clone()), None));
    until(&mut people, |p| same(p, 0));
    assert_eq!(people[1].collab.role(), Some(Role::Comment));
    let ana = people[1].session.as_mut().unwrap();
    let refused = ana.dispatch("node.add", &json!({"canvas": canvas(), "node": Node::new(NodeId::from_bytes([5; 16]), "text")})).unwrap_err();
    assert_eq!(refused.kind, nodecraft_types::ErrorKind::Forbidden);
    let thread = CommentId::from_bytes([10; 16]);
    ana.dispatch("comment.create", &json!({"canvas": canvas(), "id": thread, "text": "Lovely", "pos": {"x": 0, "y": 0}})).unwrap();
    let signed = |p: &[Person]| {
        p[0].document().and_then(|d| d.canvases().get(&canvas())).and_then(|c| c.comments().get(&thread)).is_some_and(|c| c.author.as_deref() == Some("Ana"))
    };
    until(&mut people, signed);

    // Taken back: Ana is put out at once, and her key no longer opens the room.
    people[0].collab.links_request(&json!({"op": "revoke", "id": made["id"]}), 0).unwrap();
    until(&mut people, |p| p[1].ended.is_some());
    assert!(people[1].ended.as_deref().unwrap().contains("revoked"), "{:?}", people[1].ended);
    people.pop();
    people.push(Person::connect(&relay, Collab::join_link(key.clone()), None));
    until(&mut people, |p| p[1].ended.is_some());

    // The relay writes down neither the room nor a link.
    relay.child.kill().unwrap();
    let mut rest = String::new();
    while relay.stderr.read_line(&mut rest).is_ok_and(|n| n > 0) {}
    assert!(!rest.contains(&room().to_string()) && !rest.contains(key.as_str()) && !rest.contains(made["id"].as_str().unwrap()), "{rest}");
}

#[test]
fn a_connection_that_doesnt_start_with_a_hello_is_refused() {
    let relay = relay();
    let (mut socket, _) = tungstenite::connect(&relay.url).unwrap();
    socket.send(Message::binary(Frame::Step1(Vec::new()).encode().unwrap())).unwrap();
    let reply = loop {
        match socket.read().unwrap() {
            Message::Binary(bytes) => break Frame::decode(&bytes).unwrap(),
            _ => continue,
        }
    };
    assert!(matches!(reply, Frame::Refused(_)), "{reply:?}");
}

#[test]
fn a_large_message_before_the_hello_ends_the_connection() {
    let relay = relay();
    let (mut socket, _) = tungstenite::connect(&relay.url).unwrap();
    socket.send(Message::binary(vec![0; 64 << 10])).unwrap();
    // The relay hangs up without reading it as a frame: no refusal comes, just the end.
    loop {
        match socket.read() {
            Ok(Message::Binary(bytes)) => panic!("the relay answered: {:?}", Frame::decode(&bytes)),
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

#[test]
fn connections_from_one_address_that_say_nothing_cant_take_every_slot() {
    let relay = relay();
    let addr = relay.url.trim_start_matches("ws://").trim_end_matches('/').to_string();
    // Sixteen connections that never say a word hold every slot their address may wait in.
    let mut silent: Vec<TcpStream> = (0..16).map(|_| TcpStream::connect(&addr).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(200));
    assert!(tungstenite::connect(&relay.url).is_err(), "a seventeenth got in");
    // Once one goes, there is room again.
    drop(silent.pop());
    let deadline = Instant::now() + Duration::from_secs(5);
    while tungstenite::connect(&relay.url).is_err() {
        assert!(Instant::now() < deadline, "no room came free");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn relay_takes_only_listen() {
    let out = Command::new(env!("CARGO_BIN_EXE_nodecraft-cli")).args(["relay", "--listen", "not an address"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--listen"));
    for args in [&["relay", "--keep-days", "3"][..], &["relay", "--store", "x", "--keep-days", "0"], &["relay", "--store-max-gib"], &["relay", "--other", "1"]]
    {
        let out = Command::new(env!("CARGO_BIN_EXE_nodecraft-cli")).args(args).output().unwrap();
        assert!(!out.status.success(), "{args:?}");
    }
}

/// The access token in the file reaches the relay as it stands there, but for the line's end, and
/// flags with and without a value mix (#701).
#[test]
fn a_relay_started_with_an_access_token_file_asks_for_the_token() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("token");
    std::fs::write(&file, "a-word-of-sixteen\n").unwrap();
    let path = file.to_str().unwrap();
    let relay = relay_with(&["--access-token-file", path, "--behind-proxy", "--status-minutes", "0", "--per-address-rooms", "2"]);
    let answer = |token: Option<&str>| {
        let (mut socket, _) = tungstenite::connect(&relay.url).unwrap();
        let token = Some(token.map_or(nodecraft_sync::AccessToken::none(), |token| token.parse().unwrap()));
        socket.send(Message::binary(Frame::Hello { protocol: nodecraft_sync::PROTOCOL, room: room(), token }.encode().unwrap())).unwrap();
        loop {
            if let Message::Binary(bytes) = socket.read().unwrap() {
                break Frame::decode(&bytes).unwrap();
            }
        }
    };
    assert!(matches!(answer(None), Frame::Refused(_)));
    assert!(matches!(answer(Some("another-word-altogether")), Frame::Refused(_)));
    assert!(matches!(answer(Some("a-word-of-sixteen")), Frame::Step1(_)));

    // Without a token to ask for it doesn't start, rather than let everyone in, and what the
    // file holds isn't repeated.
    std::fs::write(&file, "tooshort\n").unwrap();
    let missing = dir.path().join("missing");
    for (path, why) in [(path, "doesn't hold a token"), (missing.to_str().unwrap(), "can't read its access token file")] {
        let out = Command::new(env!("CARGO_BIN_EXE_nodecraft-cli")).args(["relay", "--listen", "127.0.0.1:0", "--access-token-file", path]).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains(why) && !said.contains("tooshort"), "{said}");
    }
}

/// `used` in the kept room's links file, once the relay has written one.
fn kept_used(store: &std::path::Path) -> Option<u64> {
    let room = std::fs::read_dir(store).ok()?.flatten().find(|entry| entry.path().is_dir())?;
    let links: serde_json::Value = serde_json::from_slice(&std::fs::read(room.path().join("links.json")).ok()?).ok()?;
    links["used"].as_u64()
}

fn seconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// With a store (#1068), a room, its document and its links survive the relay being killed and
/// started again: the project comes back to whoever joins, a link still lets its holder in with
/// its role, and a link revoked before the restart stays revoked. Neither the room id nor a link
/// key is written to the store.
#[test]
fn a_room_and_its_links_survive_a_relay_restart() {
    let store = tempfile::tempdir().unwrap();
    let path = store.path().to_str().unwrap().to_owned();
    let mut relay = relay_with(&["--store", &path]);
    let mut project = Project::new(ProjectId::from_bytes([1; 16]), "Shared").unwrap();
    Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(canvas(), "Main") }]).apply(&mut project).unwrap();
    let session = Session::new(project).unwrap();
    let mut owner = Person::connect(&relay, Collab::share(&session, room()).unwrap(), Some(session));
    let comment = owner.collab.links_request(&json!({"op": "create", "role": "comment", "name": "Ana"}), 0).unwrap();
    let view = owner.collab.links_request(&json!({"op": "create", "role": "view", "name": "Bo"}), 0).unwrap();
    let comment_key: LinkKey = comment["key"].as_str().unwrap().parse().unwrap();
    let view_key: LinkKey = view["key"].as_str().unwrap().parse().unwrap();
    let mut people = vec![owner];
    until(&mut people, |p| same(p, 0));
    add(&mut people[0], 5);
    add(&mut people[0], 6);
    // The owner's turns send its links and cards before anyone comes in through one.
    let flushed = Instant::now();
    while flushed.elapsed() < Duration::from_millis(500) {
        people[0].turn();
    }
    // Someone else has both cards: the relay merged them.
    people.push(Person::connect(&relay, Collab::join_link(view_key.clone()), None));
    until(&mut people, |p| same(p, 2));
    people.pop();
    people[0].collab.links_request(&json!({"op": "revoke", "id": view["id"]}), 0).unwrap();
    for _ in 0..20 {
        people[0].turn();
    }

    // Everyone leaves; the relay writes the room down once they have.
    let edited = seconds();
    std::thread::sleep(Duration::from_millis(1100));
    people.clear();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !kept_used(store.path()).is_some_and(|used| used > edited) {
        assert!(Instant::now() < deadline, "the relay never kept the room");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Killed, not stopped: nothing is written on the way out.
    relay.child.kill().unwrap();
    relay.child.wait().unwrap();

    let relay = relay_with(&["--store", &path]);
    // The project comes back to whoever joins by the room id.
    let mut people = vec![Person::connect(&relay, Collab::join(room()), None)];
    until(&mut people, |p| same(p, 2));
    people.clear();
    // The comment link still lets Ana in, as a commenter.
    let mut people = vec![Person::connect(&relay, Collab::join_link(comment_key.clone()), None)];
    until(&mut people, |p| same(p, 2));
    assert_eq!(people[0].collab.role(), Some(Role::Comment));
    // The revoked one stays revoked.
    people.push(Person::connect(&relay, Collab::join_link(view_key.clone()), None));
    until(&mut people, |p| p[1].ended.is_some());

    // The store names the room by a hash and holds no key.
    let mut written = Vec::new();
    let mut folders = vec![store.path().to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap().flatten() {
            written.extend(entry.file_name().to_string_lossy().bytes());
            if entry.path().is_dir() {
                folders.push(entry.path());
            } else {
                written.extend(std::fs::read(entry.path()).unwrap());
            }
        }
    }
    for secret in [room().to_string(), comment_key.as_str().to_owned(), view_key.as_str().to_owned()] {
        assert!(!written.windows(secret.len()).any(|w| w == secret.as_bytes()), "the store holds a key");
    }
}

/// A session of a project with one empty canvas.
fn fresh(n: u8) -> Session {
    let mut project = Project::new(ProjectId::from_bytes([n; 16]), "Shared").unwrap();
    Changeset::new(vec![Change::AddCanvas { canvas: Canvas::new(canvas(), "Main") }]).apply(&mut project).unwrap();
    Session::new(project).unwrap()
}

/// Whoever was given a share link knows what the relay knows it by. That doesn't let them have
/// it open a room of their own while the one it belongs to is only in the store.
#[test]
fn a_link_of_a_kept_room_cant_be_taken_over_by_another_room() {
    let store = tempfile::tempdir().unwrap();
    let path = store.path().to_str().unwrap().to_owned();
    let mut relay = relay_with(&["--store", &path]);
    let session = fresh(1);
    let mut owner = Person::connect(&relay, Collab::share(&session, room()).unwrap(), Some(session));
    let link = owner.collab.links_request(&json!({"op": "create", "role": "view", "name": "Bo"}), 0).unwrap();
    let key: LinkKey = link["key"].as_str().unwrap().parse().unwrap();
    let mut people = vec![owner];
    until(&mut people, |p| same(p, 0));
    add(&mut people[0], 5);
    let edited = seconds();
    let flushed = Instant::now();
    while flushed.elapsed() < Duration::from_millis(1100) {
        people[0].turn();
    }
    people.clear();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !kept_used(store.path()).is_some_and(|used| used > edited) {
        assert!(Instant::now() < deadline, "the relay never kept the room");
        std::thread::sleep(Duration::from_millis(50));
    }
    relay.child.kill().unwrap();
    relay.child.wait().unwrap();
    let relay = relay_with(&["--store", &path]);

    // Another room names the link's hash first.
    let session = fresh(9);
    let mut other = Person::connect(&relay, Collab::share(&session, RoomId::from_bytes([0; 32])).unwrap(), Some(session));
    let grant = nodecraft_sync::Grant { role: Role::View, name: "Bo".into(), expires: None };
    other.collab.queue(vec![Frame::LinkPut { hash: key.hash(), grant }]);
    let sent = Instant::now();
    while sent.elapsed() < Duration::from_millis(500) {
        other.turn();
    }
    assert!(other.ended.is_none(), "the rest of the session goes on: {:?}", other.ended);
    let mut people = vec![Person::connect(&relay, Collab::join_link(key), None)];
    until(&mut people, |p| same(p, 1));
}

/// A hello with a made-up room id, and nothing sent after it, leaves nothing in the store
/// (#1068): strangers can't fill it, nor push kept rooms out.
#[test]
fn a_hello_alone_leaves_nothing_in_the_store() {
    let store = tempfile::tempdir().unwrap();
    let path = store.path().to_str().unwrap().to_owned();
    let relay = relay_with(&["--store", &path]);
    for n in 0..4u8 {
        let (mut socket, _) = tungstenite::connect(&relay.url).unwrap();
        let hello = Frame::Hello { protocol: nodecraft_sync::PROTOCOL, room: RoomId::from_bytes([100 + n; 32]), token: None };
        socket.send(Message::binary(hello.encode().unwrap())).unwrap();
        let _ = socket.close(None);
    }
    // Past a save pass (every 5 s).
    std::thread::sleep(Duration::from_millis(6500));
    assert_eq!(std::fs::read_dir(store.path()).unwrap().count(), 0, "nothing kept");
}

/// Given a certificate and its key, the relay serves `wss://` itself (#1067): a TLS client that
/// trusts the certificate gets in and is answered, and a plain `ws://` client isn't. The
/// certificate is made for the test, so no key is kept in the repository; without `openssl`
/// the test says so and passes.
#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn a_relay_with_a_certificate_serves_wss() {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    let dir = tempfile::tempdir().unwrap();
    let (cert, key) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    // A test CA and a certificate for localhost signed by it, as an operator's would be.
    let (ca, ca_key, request, extensions) = (dir.path().join("ca.pem"), dir.path().join("ca.key"), dir.path().join("leaf.csr"), dir.path().join("leaf.ext"));
    std::fs::write(&extensions, "basicConstraints=critical,CA:FALSE\nsubjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n").unwrap();
    let openssl = |args: &[&std::ffi::OsStr]| Command::new("openssl").args(args).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let os = |text: &'static str| std::ffi::OsStr::new(text);
    let steps: [Vec<&std::ffi::OsStr>; 3] = [
        vec![
            os("req"),
            os("-x509"),
            os("-newkey"),
            os("ec"),
            os("-pkeyopt"),
            os("ec_paramgen_curve:prime256v1"),
            os("-nodes"),
            os("-keyout"),
            ca_key.as_os_str(),
            os("-out"),
            ca.as_os_str(),
            os("-days"),
            os("1"),
            os("-subj"),
            os("/CN=NodeCraft test CA"),
        ],
        vec![
            os("req"),
            os("-newkey"),
            os("ec"),
            os("-pkeyopt"),
            os("ec_paramgen_curve:prime256v1"),
            os("-nodes"),
            os("-keyout"),
            key.as_os_str(),
            os("-out"),
            request.as_os_str(),
            os("-subj"),
            os("/CN=localhost"),
        ],
        vec![
            os("x509"),
            os("-req"),
            os("-in"),
            request.as_os_str(),
            os("-CA"),
            ca.as_os_str(),
            os("-CAkey"),
            ca_key.as_os_str(),
            os("-CAcreateserial"),
            os("-out"),
            cert.as_os_str(),
            os("-days"),
            os("1"),
            os("-extfile"),
            extensions.as_os_str(),
        ],
    ];
    for step in &steps {
        let Ok(made) = openssl(step) else {
            eprintln!("skipped: no openssl to make a test certificate");
            return;
        };
        assert!(made.success(), "{step:?}");
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_nodecraft-cli"))
        .args(["relay", "--listen", "127.0.0.1:0", "--tls-listen", "127.0.0.1:0", "--tls-cert", cert.to_str().unwrap(), "--tls-key", key.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stderr.take().unwrap()).read_line(&mut line).unwrap();
    /// Stops the relay when the test ends, however it ends.
    struct Stop(Child);
    impl Drop for Stop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let relay = Stop(child);
    let words: Vec<&str> = line.split_whitespace().collect();
    let plain = words.iter().find(|w| w.starts_with("ws://")).unwrap().trim_end_matches('.').trim_end_matches('/').trim_start_matches("ws://").to_owned();
    let addr = words.iter().find(|w| w.starts_with("wss://")).unwrap().trim_end_matches('.').trim_end_matches('/').trim_start_matches("wss://").to_owned();
    let port = addr.rsplit(':').next().unwrap().to_owned();

    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(&ca).unwrap()).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(&addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let connection = rustls::ClientConnection::new(std::sync::Arc::new(config), "localhost".try_into().unwrap()).unwrap();
    let tls = rustls::StreamOwned::new(connection, tcp);
    let (mut socket, _) = tungstenite::client(format!("wss://localhost:{port}/"), tls).unwrap();
    socket.send(Message::binary(Frame::Hello { protocol: nodecraft_sync::PROTOCOL, room: room(), token: None }.encode().unwrap())).unwrap();
    let answer = loop {
        match socket.read().unwrap() {
            Message::Binary(bytes) => break Frame::decode(&bytes).unwrap(),
            _ => continue,
        }
    };
    assert!(matches!(answer, Frame::Step1(_)), "the owner is asked what it has: {answer:?}");

    // Plain ws:// on the secure port gets no WebSocket; the plain port still serves it, for the
    // desktop app, and its peers share the same rooms.
    assert!(tungstenite::connect(format!("ws://{addr}/")).is_err());
    let (mut desktop, _) = tungstenite::connect(format!("ws://{plain}/")).unwrap();
    desktop.send(Message::binary(Frame::Hello { protocol: nodecraft_sync::PROTOCOL, room: room(), token: None }.encode().unwrap())).unwrap();
    let answer = loop {
        match desktop.read().unwrap() {
            Message::Binary(bytes) => break Frame::decode(&bytes).unwrap(),
            _ => continue,
        }
    };
    assert!(matches!(answer, Frame::Step1(_)), "{answer:?}");
    drop(relay);
}
