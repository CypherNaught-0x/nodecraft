//! The connection to a relay (#698), on a thread of its own so a slow network never holds up a
//! frame. It reconnects by itself, waiting longer each time up to [`MAX_BACKOFF`], until the app
//! drops it. Each connection has a number; frames the app sends for an earlier one are dropped,
//! so nothing meant for a connection that has gone reaches the next before its hello.
use std::io::{ErrorKind as IoKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use nodecraft_engine::collab::refused_for_now;
use nodecraft_sync::MAX_FRAME_BYTES;
use nodecraft_types::{Error, ErrorKind};
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::protocol::frame::Frame as Fragment;
use tungstenite::protocol::frame::coding::{Data, OpCode};
use tungstenite::{Message, WebSocket};

use super::Event;
use super::tls::{self, Socket, Trust};

/// The longest wait between tries.
pub(super) const MAX_BACKOFF: Duration = Duration::from_secs(30);
const FIRST_BACKOFF: Duration = Duration::from_secs(1);
/// A connection that lasted this long was no failed try: refused after it, the wait starts over.
const STEADY: Duration = Duration::from_secs(60);
/// How long connecting and the WebSocket handshake may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the thread reads before it looks for frames to send, and how long while there are some.
const POLL: Duration = Duration::from_millis(15);
const GLANCE: Duration = Duration::from_millis(2);
/// Said when the relay takes longer than [`CONNECT_TIMEOUT`].
pub(super) const LATE: &str = "the relay didn't answer in time";
/// Bytes of frames waiting for the app; past this the thread stops reading until the app catches
/// up, so a flooding relay can't fill memory.
const INBOX_BYTES: usize = 2 * MAX_FRAME_BYTES;
/// Bytes the app takes from the inbox in one frame; the rest wait for the next.
const TAKE_BYTES: usize = MAX_FRAME_BYTES;
/// What a frame costs in the inbox beyond its bytes, so empty frames count too.
const FRAME_COST: usize = 64;
/// Messages read in one pass before the thread sends what is waiting, so a busy room never holds
/// back this side's changes.
const READ_BURST: usize = 16;
/// The most bytes of a frame sent before the thread reads again. A large frame goes out as WebSocket
/// fragments, which the relay puts together again, so what others do is heard meanwhile, and a relay
/// that sends a lot at the same time isn't left waiting. It is also the most given to the socket at
/// once: Windows takes a write of any size whole, long before it has gone out, and a large frame
/// would count as sent, and the relay as silent for as long as it is on its way. A write in small
/// pieces waits once the socket holds enough; what it holds, up to a few hundred KiB, may still have
/// to go out when the write returns. One piece has [`CONNECT_TIMEOUT`] to go, so 16 KiB get through
/// even at a few KiB a second.
const FRAGMENT: usize = 16 << 10;
/// How much of a frame that isn't whole yet makes it a large one, whose coming the app is told of:
/// more than what the relay sends by itself (who is where), so that isn't taken for media.
const LARGE: usize = 64 << 10;
/// How long a connection the app has let go of waits for the relay to close its end.
const LAST_WORD: Duration = Duration::from_secs(1);
/// How often the app is told that more of a large frame has come.
const ARRIVING_EVERY: Duration = Duration::from_secs(1);

/// How often the thread asks a quiet relay whether it is still there, and how long it waits for
/// anything at all before it takes the connection for lost.
#[derive(Clone, Copy)]
pub(super) struct Keepalive {
    pub(super) ping: Duration,
    pub(super) silent: Duration,
}

impl Default for Keepalive {
    fn default() -> Self {
        Self { ping: Duration::from_secs(10), silent: Duration::from_secs(30) }
    }
}

enum Out {
    Frame(u64, Vec<u8>),
}

/// The app's end. Dropping it ends the thread.
pub(super) struct Connection {
    out: Sender<Out>,
    events: Receiver<Event>,
    queued: Arc<AtomicUsize>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Connection {
    /// Connects to `relay` (a checked `ws://` or `wss://` address); `wake` asks for a frame when
    /// something comes in.
    pub(super) fn open(relay: String, wake: impl Fn() + Send + Sync + 'static) -> Result<Self, Error> {
        Self::open_with(relay, wake, Keepalive::default(), Trust::System)
    }

    pub(super) fn open_with(relay: String, wake: impl Fn() + Send + Sync + 'static, keepalive: Keepalive, trust: Trust) -> Result<Self, Error> {
        let (out, outbox) = channel();
        let (inbox, events) = channel();
        let queued = Arc::new(AtomicUsize::new(0));
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let inbox = Inbox { events: inbox, queued: Arc::clone(&queued) };
        let thread_wake = Arc::clone(&wake);
        std::thread::Builder::new()
            .name("nodecraft-share".into())
            .spawn(move || run(&relay, &outbox, &inbox, &*thread_wake, keepalive, &trust))
            .map_err(|e| Error::new(ErrorKind::Unsupported, format!("can't start the sharing connection: {e}")))?;
        Ok(Self { out, events, queued, wake })
    }

    /// Sends `frame` on connection `n`, if it is still the open one.
    pub(super) fn send(&self, n: u64, frame: Vec<u8>) {
        // The thread has ended only if the app dropped the connection.
        let _ = self.out.send(Out::Frame(n, frame));
    }

    /// What came in since the last call, up to [`TAKE_BYTES`] of frames; more asks for another
    /// frame.
    pub(super) fn events(&self) -> Vec<Event> {
        let mut events = Vec::new();
        let mut taken = 0usize;
        while taken < TAKE_BYTES {
            let Ok(event) = self.events.try_recv() else { return events };
            let cost = cost(&event);
            self.queued.fetch_sub(cost.min(self.queued.load(Ordering::Acquire)), Ordering::AcqRel);
            taken = taken.saturating_add(cost);
            events.push(event);
        }
        (self.wake)();
        events
    }
}

fn cost(event: &Event) -> usize {
    match event {
        Event::Frame(bytes) => bytes.len().saturating_add(FRAME_COST),
        _ => 0,
    }
}

/// The thread's end of what goes to the app, counting the bytes waiting there.
struct Inbox {
    events: Sender<Event>,
    queued: Arc<AtomicUsize>,
}

impl Inbox {
    /// Hands `event` to the app; `None` once the app has let go.
    fn send(&self, event: Event) -> Option<()> {
        self.queued.fetch_add(cost(&event), Ordering::AcqRel);
        self.events.send(event).ok()
    }

    fn full(&self) -> bool {
        self.queued.load(Ordering::Acquire) >= INBOX_BYTES
    }
}

type Line = WebSocket<Watched>;

/// How a connection ended.
enum End {
    /// It dropped, and why.
    Lost(String),
    /// The relay can't take this peer now, and why.
    Refused(String),
    /// The app let go.
    LetGo,
}

fn run(relay: &str, outbox: &Receiver<Out>, inbox: &Inbox, wake: &dyn Fn(), keepalive: Keepalive, trust: &Trust) {
    let mut n = 0u64;
    let mut backoff = FIRST_BACKOFF;
    loop {
        let why = match connect(relay, trust) {
            Ok(mut socket) => {
                n = n.saturating_add(1);
                let opened = Instant::now();
                let before = std::mem::replace(&mut backoff, FIRST_BACKOFF);
                // Frames for the connection before this one go nowhere.
                while outbox.try_recv().is_ok() {}
                if inbox.send(Event::Connected(n)).is_none() {
                    return;
                }
                wake();
                match carry(&mut socket, n, outbox, inbox, wake, keepalive) {
                    End::Lost(why) => why,
                    End::Refused(why) => {
                        // A full relay isn't asked again every second.
                        if opened.elapsed() < STEADY {
                            backoff = before;
                        }
                        why
                    }
                    End::LetGo => {
                        hang_up(&mut socket);
                        return;
                    }
                }
            }
            Err(why) => why,
        };
        if inbox.send(Event::Dropped { why, retry: backoff }).is_none() {
            return;
        }
        wake();
        // Waits out the backoff, ending at once if the app lets go.
        let until = Instant::now() + backoff;
        loop {
            match outbox.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        backoff = backoff.saturating_mul(2).min(MAX_BACKOFF);
    }
}

/// Moves frames both ways until the connection ends. What of a frame hasn't gone out by then goes
/// with the connection: the next one starts anew.
fn carry(socket: &mut Line, n: u64, outbox: &Receiver<Out>, inbox: &Inbox, wake: &dyn Fn(), keepalive: Keepalive) -> End {
    // How long nothing has come from the relay, not counting time spent waiting for the app or
    // for the relay to take in what is sent.
    let mut heard = Instant::now();
    let mut pinged = Instant::now();
    // How much of an unfinished frame had come when the app was last told, and when that was.
    let mut told = (0usize, Instant::now());
    // The frame being sent, and how many of its bytes have been.
    let mut sending: Option<(Vec<u8>, usize)> = None;
    // Whether there is more to send, so that reading mustn't wait.
    let mut more = false;
    // The app has let go: what it said before that still goes out.
    let mut gone = false;
    loop {
        if gone || inbox.full() {
            // The app has gone or is behind, not the relay: go on without reading.
            heard = Instant::now();
            if !more {
                std::thread::sleep(POLL);
            }
        } else {
            socket.get_mut().read_for(!more);
            for _ in 0..READ_BURST {
                match socket.read() {
                    Ok(Message::Binary(bytes)) => {
                        socket.get_mut().unfinished = 0;
                        told.0 = 0;
                        if let Some(why) = refused_for_now(&bytes) {
                            return End::Refused(why);
                        }
                        if inbox.send(Event::Frame(bytes.to_vec())).is_none() {
                            gone = true;
                            break;
                        }
                        wake();
                    }
                    Ok(Message::Close(_)) => return End::Lost("the relay closed the connection".into()),
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), IoKind::WouldBlock | IoKind::TimedOut) => break,
                    Err(e) => return End::Lost(said(&e)),
                }
            }
        }
        // Part of a large frame is as good a sign as a whole one.
        heard = heard.max(socket.get_ref().heard);
        let unfinished = socket.get_ref().unfinished;
        if unfinished >= LARGE && unfinished > told.0 && told.1.elapsed() >= ARRIVING_EVERY {
            told = (unfinished, Instant::now());
            match inbox.send(Event::Arriving) {
                Some(()) => wake(),
                None => gone = true,
            }
        }
        if heard.elapsed() >= keepalive.silent {
            return End::Lost("the relay stopped answering".into());
        }
        if pinged.elapsed() >= keepalive.ping {
            pinged = Instant::now();
            if let Err(e) = socket.send(Message::Ping(Default::default())) {
                return End::Lost(said(&e));
            }
        }
        // A little at a time, so what the relay says is read in between, and it is asked whether it
        // is still there.
        let mut sent = 0usize;
        more = loop {
            if sent >= FRAGMENT {
                break true;
            }
            let (frame, at) = match sending.take() {
                Some(begun) => begun,
                None => match outbox.try_recv() {
                    Ok(Out::Frame(to, frame)) if to == n => (frame, 0),
                    Ok(Out::Frame(..)) => continue,
                    Err(TryRecvError::Empty) => break false,
                    Err(TryRecvError::Disconnected) => return End::LetGo,
                },
            };
            let end = at.saturating_add(FRAGMENT).min(frame.len());
            let piece = frame.get(at..end).unwrap_or_default().to_vec();
            let kind = if at == 0 { Data::Binary } else { Data::Continue };
            sent = sent.saturating_add(piece.len()).saturating_add(FRAME_COST);
            let started = Instant::now();
            if let Err(e) = socket.send(Message::Frame(Fragment::message(piece, OpCode::Data(kind), end == frame.len()))) {
                return End::Lost(said(&e));
            }
            // While a piece goes out nothing is read, so that time is no silence. One the relay
            // doesn't take in ends the connection itself, at the write timeout.
            heard = heard.checked_add(started.elapsed()).unwrap_or(heard);
            if end < frame.len() {
                sending = Some((frame, end));
            }
        };
    }
}

/// Closes the connection, and waits a moment for the relay to close its end too: hanging up while it
/// is still sending can lose what was just said to it.
fn hang_up(socket: &mut Line) {
    let _ = socket.close(None);
    let _ = socket.flush();
    let until = Instant::now() + LAST_WORD;
    while Instant::now() < until {
        socket.get_mut().read_for(true);
        match socket.read() {
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), IoKind::WouldBlock | IoKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

/// The stream to the relay, noting when anything last came over it, and how much since the last
/// whole frame.
struct Watched {
    stream: Box<dyn tls::Secure>,
    heard: Instant,
    unfinished: usize,
    /// Until when to read: a relay that sends steadily doesn't keep this side from sending.
    until: Option<Instant>,
}

impl Watched {
    /// Reads for a moment from now on: until something comes if it `waits`, else only what is there.
    fn read_for(&mut self, waits: bool) {
        self.stream.socket().reads_wait(waits);
        self.until = Instant::now().checked_add(if waits { POLL } else { GLANCE });
    }
}

impl Read for Watched {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.until.is_some_and(|until| Instant::now() >= until) {
            return Err(IoKind::WouldBlock.into());
        }
        let read = self.stream.read(buffer)?;
        if read > 0 {
            self.heard = Instant::now();
            self.unfinished = self.unfinished.saturating_add(read);
        }
        Ok(read)
    }
}

impl Write for Watched {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

fn config() -> WebSocketConfig {
    WebSocketConfig::default().max_message_size(Some(MAX_FRAME_BYTES)).max_frame_size(Some(MAX_FRAME_BYTES))
}

fn connect(relay: &str, trust: &Trust) -> Result<Line, String> {
    let request = relay.into_client_request().map_err(|_| "the relay address isn't one NodeCraft can reach".to_string())?;
    let uri = request.uri();
    let secure = uri.scheme_str() == Some("wss");
    let host = uri.host().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_string();
    let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
    let addresses = (host.as_str(), port).to_socket_addrs().map_err(|_| "the relay's host can't be found".to_string())?;
    let mut last = "the relay's host has no address".to_string();
    // Why the relay turned this down says more than that another of its addresses isn't there.
    let mut answered = false;
    for address in addresses {
        let tcp = match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(tcp) => tcp,
            Err(_) if answered => continue,
            Err(e) => {
                last = io_said(&e);
                continue;
            }
        };
        answered = true;
        match open_stream(&host, tcp, secure, trust) {
            Ok(stream) => match tungstenite::client::client_with_config(request.clone(), stream, Some(config())) {
                Ok((mut socket, _)) => {
                    socket.get_mut().stream.socket().tcp().set_read_timeout(Some(POLL)).map_err(|e| io_said(&e))?;
                    return Ok(socket);
                }
                Err(tungstenite::HandshakeError::Failure(e)) => last = said(&e),
                Err(tungstenite::HandshakeError::Interrupted(_)) => last = LATE.to_string(),
            },
            Err(why) => last = why,
        }
    }
    Err(last)
}

/// `tcp` as the WebSocket goes over it: in TLS when the address says so, never less.
fn open_stream(host: &str, tcp: TcpStream, secure: bool, trust: &Trust) -> Result<Watched, String> {
    let _ = tcp.set_nodelay(true);
    let ready = || {
        tcp.set_read_timeout(Some(CONNECT_TIMEOUT))?;
        tcp.set_write_timeout(Some(CONNECT_TIMEOUT))
    };
    ready().map_err(|e| io_said(&e))?;
    let socket = Socket::new(tcp);
    let stream = if secure { tls::secure(host, socket, trust)? } else { Box::new(socket) };
    Ok(Watched { stream, heard: Instant::now(), unfinished: 0, until: None })
}

/// Why a connection failed, in words that hold no address or frame.
fn said(error: &tungstenite::Error) -> String {
    match error {
        tungstenite::Error::Io(e) => io_said(e),
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => "the relay closed the connection".into(),
        tungstenite::Error::Capacity(_) => "the relay sent more than a frame may hold".into(),
        tungstenite::Error::Http(response) => format!("the relay refused the connection ({})", response.status()),
        _ => "the connection to the relay failed".into(),
    }
}

fn io_said(error: &std::io::Error) -> String {
    match error.kind() {
        IoKind::ConnectionRefused => "the relay isn't accepting connections".into(),
        IoKind::TimedOut | IoKind::WouldBlock => LATE.into(),
        IoKind::ConnectionReset | IoKind::ConnectionAborted | IoKind::BrokenPipe | IoKind::UnexpectedEof => "the connection to the relay was lost".into(),
        _ => "the relay can't be reached".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Events as they come, kept until a test looks for them.
    struct Events<'a>(&'a Connection, std::collections::VecDeque<Event>);

    impl Events<'_> {
        /// The events up to and including the first for which `done` holds.
        #[track_caller]
        fn until(&mut self, done: impl Fn(&Event) -> bool) -> Vec<Event> {
            let started = Instant::now();
            let mut seen = Vec::new();
            while started.elapsed() < Duration::from_secs(10) {
                self.1.extend(self.0.events());
                while let Some(event) = self.1.pop_front() {
                    let last = done(&event);
                    seen.push(event);
                    if last {
                        return seen;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("never came: {seen:?}");
        }
    }

    #[test]
    fn frames_go_both_ways_and_a_dropped_connection_comes_back() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("ws://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for round in 0..2u8 {
                let (stream, _) = listener.accept().unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                let hello = socket.read().unwrap();
                socket.send(Message::binary(vec![round, hello.into_data()[0]])).unwrap();
                // The first connection ends here; the client must come back.
            }
        });
        let connection = Connection::open(relay, || {}).unwrap();
        let mut events = Events(&connection, Default::default());
        let first = events.until(|e| matches!(e, Event::Connected(_)));
        assert_eq!(first.last(), Some(&Event::Connected(1)));
        connection.send(1, vec![7]);
        events.until(|e| *e == Event::Frame(vec![0, 7]));
        let dropped = events.until(|e| matches!(e, Event::Dropped { .. }));
        assert!(matches!(dropped.last(), Some(Event::Dropped { retry, .. }) if *retry == Duration::from_secs(1)));
        events.until(|e| *e == Event::Connected(2));
        // A frame for the connection that has gone is dropped; the hello for this one goes.
        connection.send(1, vec![8]);
        connection.send(2, vec![9]);
        events.until(|e| *e == Event::Frame(vec![1, 9]));
        server.join().unwrap();
    }

    /// A large frame that takes long is told of as it comes, so its asker doesn't take it for one
    /// that won't. Small ones, and a relay that only answers, aren't.
    #[test]
    fn a_large_frame_is_told_of_while_it_comes() {
        use tungstenite::protocol::frame::Frame as Piece;
        use tungstenite::protocol::frame::coding::{Data, OpCode};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("ws://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            // Three seconds of small frames and pongs.
            for n in 0..30u8 {
                socket.send(Message::binary(vec![n; 4000])).unwrap();
                let _ = socket.read();
                std::thread::sleep(Duration::from_millis(100));
            }
            // Three seconds of one large frame.
            for n in 0..30u8 {
                let kind = if n == 0 { Data::Binary } else { Data::Continue };
                socket.send(Message::Frame(Piece::message(vec![n; 32 << 10], OpCode::Data(kind), n == 29))).unwrap();
                let _ = socket.read();
                std::thread::sleep(Duration::from_millis(100));
            }
            // Until the client is done with it. A pong it leaves unread, or that comes after it has
            // gone, resets the connection. On Windows every read fails from then on, and none says
            // that the connection is closed.
            loop {
                match socket.read() {
                    Ok(Message::Close(_)) => break,
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), IoKind::WouldBlock | IoKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
        });
        let keepalive = Keepalive { ping: Duration::from_millis(200), silent: Duration::from_secs(5) };
        let connection = Connection::open_with(relay, || {}, keepalive, Trust::System).unwrap();
        let mut events = Events(&connection, Default::default());
        let small = events.until(|e| matches!(e, Event::Frame(bytes) if bytes == &vec![29; 4000]));
        assert!(!small.contains(&Event::Arriving), "a small frame isn't one that takes long");
        let started = Instant::now();
        let large = events.until(|e| matches!(e, Event::Frame(bytes) if bytes.len() == 30 * (32 << 10)));
        let told = large.iter().filter(|e| **e == Event::Arriving).count();
        // At most once a second, however long a busy machine takes over it.
        let most = usize::try_from(started.elapsed().as_secs()).unwrap() + 2;
        assert!((1..=most).contains(&told), "told {told} times");
        drop(connection);
        server.join().unwrap();
    }

    #[test]
    fn a_relay_that_stops_answering_is_dropped_and_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("ws://{}/", listener.local_addr().unwrap());
        // Accepts and then never reads again, so pings go unanswered, as on a half-open socket.
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let socket = tungstenite::accept(stream).unwrap();
            std::thread::sleep(Duration::from_secs(2));
            drop(socket);
        });
        let keepalive = Keepalive { ping: Duration::from_millis(100), silent: Duration::from_millis(400) };
        let connection = Connection::open_with(relay, || {}, keepalive, Trust::System).unwrap();
        let seen = Events(&connection, Default::default()).until(|e| matches!(e, Event::Dropped { .. }));
        assert_eq!(seen.first(), Some(&Event::Connected(1)));
        assert!(matches!(seen.last(), Some(Event::Dropped { why, .. }) if why == "the relay stopped answering"), "{seen:?}");
        server.join().unwrap();
    }

    /// A large frame goes out in small pieces, one after the other, and is whole again before the
    /// next frame begins; a small one goes out as it is.
    #[test]
    fn a_large_frame_goes_out_in_fragments() {
        use tungstenite::protocol::frame::FrameSocket;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("ws://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            // Nothing is sent before the app sends it, so nothing is lost with the handshake's buffer.
            let mut socket = FrameSocket::new(tungstenite::accept(stream).unwrap().into_inner());
            let mut seen = Vec::new();
            while let Ok(Some(frame)) = socket.read(None) {
                let header = frame.header().clone();
                if let OpCode::Data(kind) = header.opcode {
                    seen.push((kind, frame.payload().len(), header.is_final));
                }
                if seen.len() == 6 {
                    break;
                }
            }
            seen
        });
        let connection = Connection::open(relay, || {}).unwrap();
        Events(&connection, Default::default()).until(|e| *e == Event::Connected(1));
        for len in [FRAGMENT, 3 * FRAGMENT + 5, 1] {
            connection.send(1, vec![0; len]);
        }
        let (start, on) = (Data::Binary, Data::Continue);
        assert_eq!(
            server.join().unwrap(),
            [(start, FRAGMENT, true), (start, FRAGMENT, false), (on, FRAGMENT, false), (on, FRAGMENT, false), (on, 5, true), (start, 1, true)]
        );
    }

    /// The largest frame there is comes through whole, as the relay reads it.
    #[test]
    fn a_frame_as_large_as_any_may_be_comes_through() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("ws://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept_with_config(stream, Some(config())).unwrap();
            loop {
                if let Message::Binary(bytes) = socket.read().unwrap() {
                    return *blake3::hash(&bytes).as_bytes();
                }
            }
        });
        let connection = Connection::open(relay, || {}).unwrap();
        Events(&connection, Default::default()).until(|e| *e == Event::Connected(1));
        let largest = noise(MAX_FRAME_BYTES);
        let hash = *blake3::hash(&largest).as_bytes();
        connection.send(1, largest);
        assert_eq!(server.join().unwrap(), hash);
    }

    /// A frame whose connection went while it was going out isn't gone on with on the next one,
    /// which begins with its own hello.
    #[test]
    fn a_frame_cut_off_by_a_lost_connection_never_goes_on_in_the_next() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("ws://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut stream = tungstenite::accept(stream).unwrap().into_inner();
            // Part of the frame, and then the connection breaks.
            stream.read_exact(&mut vec![0; 3 * FRAGMENT]).unwrap();
            drop(stream);
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            // A piece of the one before would be refused here, as it belongs to nothing.
            socket.read().unwrap()
        });
        let connection = Connection::open(relay, || {}).unwrap();
        let mut events = Events(&connection, Default::default());
        events.until(|e| *e == Event::Connected(1));
        connection.send(1, vec![1; 32 << 20]);
        connection.send(1, vec![2; 10]);
        events.until(|e| matches!(e, Event::Dropped { .. }));
        events.until(|e| *e == Event::Connected(2));
        connection.send(2, vec![9]);
        assert_eq!(server.join().unwrap(), Message::binary(vec![9]));
    }

    fn noise(len: usize) -> Vec<u8> {
        let mut bytes = vec![0; len];
        blake3::Hasher::new().update(b"noise").finalize_xof().fill(&mut bytes);
        bytes
    }

    /// Reads at most `left` bytes, then as if nothing more had come.
    struct Bites<S> {
        stream: S,
        left: usize,
    }

    impl<S: Read> Read for Bites<S> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let most = buffer.len().min(self.left);
            if most == 0 {
                return Err(IoKind::WouldBlock.into());
            }
            let read = self.stream.read(&mut buffer[..most])?;
            self.left -= read;
            Ok(read)
        }
    }

    impl<S: Write> Write for Bites<S> {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.stream.write(buffer)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.stream.flush()
        }
    }

    /// While one large frame goes out to a relay that takes it slowly, what the relay sends comes in,
    /// a large frame of its own included, and it gets an answer to its ping. Both arrive as they
    /// were sent, and the next frame after them. `over` is the relay's end of what goes over the
    /// socket.
    fn both_ways_at_once<S: Read + Write + 'static>(scheme: &str, trust: Trust, over: impl FnOnce(TcpStream) -> S + Send + 'static) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("{scheme}://localhost:{}/", listener.local_addr().unwrap().port());
        let came = Arc::new(AtomicUsize::new(0));
        let theirs = Arc::clone(&came);
        let server = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let under = tcp.try_clone().unwrap();
            let stream = Bites { stream: over(tcp), left: usize::MAX };
            let mut socket = tungstenite::accept_with_config(stream, Some(config())).unwrap();
            under.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
            let mine = noise(4 << 20);
            let mut at = 0;
            let mut answered = false;
            socket.send(Message::Ping("still there?".into())).unwrap();
            loop {
                if at < mine.len() {
                    let end = (at + (64 << 10)).min(mine.len());
                    let kind = if at == 0 { Data::Binary } else { Data::Continue };
                    socket.send(Message::Frame(Fragment::message(mine[at..end].to_vec(), OpCode::Data(kind), end == mine.len()))).unwrap();
                    at = end;
                }
                let heard = theirs.load(Ordering::Acquire) > 0;
                // Very slowly once its own frame has gone, until that has come.
                socket.get_mut().left = if heard || at < mine.len() { 128 << 10 } else { 16 << 10 };
                match socket.read() {
                    Ok(Message::Binary(bytes)) => {
                        assert!(theirs.load(Ordering::Acquire) > 0, "nothing was read until the large frame had gone");
                        assert!(answered, "the ping was answered only once the large frame had gone");
                        assert!(bytes == noise(24 << 20), "the large frame isn't what was sent");
                        break;
                    }
                    Ok(Message::Pong(said)) => answered |= &said[..] == b"still there?",
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), IoKind::WouldBlock | IoKind::TimedOut) => {}
                    Err(e) => panic!("{e}"),
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            socket.get_mut().left = usize::MAX;
            loop {
                match socket.read() {
                    Ok(Message::Binary(bytes)) => return bytes.to_vec(),
                    Err(tungstenite::Error::Io(e)) if !matches!(e.kind(), IoKind::WouldBlock | IoKind::TimedOut) => panic!("{e}"),
                    _ => {}
                }
            }
        });
        let keepalive = Keepalive { ping: Duration::from_millis(50), silent: Duration::from_secs(9) };
        let connection = Connection::open_with(relay, || {}, keepalive, trust).unwrap();
        let mut events = Events(&connection, Default::default());
        assert_eq!(events.until(|e| matches!(e, Event::Connected(_) | Event::Dropped { .. })), [Event::Connected(1)]);
        connection.send(1, noise(24 << 20));
        connection.send(1, vec![7]);
        let seen = events.until(|e| matches!(e, Event::Frame(_) | Event::Dropped { .. }));
        assert!(matches!(seen.last(), Some(Event::Frame(bytes)) if *bytes == noise(4 << 20)), "what came isn't what was sent");
        came.store(1, Ordering::Release);
        assert_eq!(server.join().unwrap(), [7]);
    }

    #[test]
    fn others_are_heard_while_a_large_frame_goes_out() {
        both_ways_at_once("ws", Trust::System, |tcp| tcp);
    }

    /// The same over the TLS this platform ships with. Not on Windows, where the test's relay would
    /// need another kind of key.
    #[cfg(not(windows))]
    #[test]
    fn others_are_heard_while_a_large_frame_goes_out_over_tls() {
        let dir = tempfile::tempdir().unwrap();
        let Some(Certificate { cert, key, ca }) = Certificate::make(dir.path()) else { return };
        both_ways_at_once("wss", Trust::Only(ca), move |tcp| accept_tls(&cert, &key, tcp).unwrap());
    }

    /// And over rustls, which it ships with on Linux, also where the system's own TLS is used.
    #[cfg(target_os = "macos")]
    #[test]
    fn others_are_heard_while_a_large_frame_goes_out_over_rustls() {
        let dir = tempfile::tempdir().unwrap();
        let Some(Certificate { cert, key, ca }) = Certificate::make(dir.path()) else { return };
        both_ways_at_once("wss", Trust::OnlyByRustls(ca), move |tcp| accept_tls(&cert, &key, tcp).unwrap());
    }

    /// A relay that takes longer over one large frame than the thread waits for an answer is
    /// slow, not gone.
    #[test]
    fn a_large_frame_a_relay_takes_its_time_over_keeps_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("ws://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let config = WebSocketConfig::default().max_message_size(None).max_frame_size(None);
            let mut socket = tungstenite::accept_with_config(stream, Some(config)).unwrap();
            // Twice as long as the thread waits for an answer to a ping.
            std::thread::sleep(Duration::from_millis(3000));
            loop {
                match socket.read() {
                    Ok(Message::Binary(bytes)) if bytes.len() > 1 << 20 => break,
                    Ok(_) => {}
                    Err(e) => panic!("the thread gave up: {e}"),
                }
            }
            socket.send(Message::binary(vec![4])).unwrap();
            // Reads on, so pings are answered, until the app lets go.
            while socket.read().is_ok() {}
        });
        let keepalive = Keepalive { ping: Duration::from_millis(300), silent: Duration::from_millis(1500) };
        let connection = Connection::open_with(relay, || {}, keepalive, Trust::System).unwrap();
        let mut events = Events(&connection, Default::default());
        events.until(|e| *e == Event::Connected(1));
        connection.send(1, vec![0; 32 << 20]);
        let seen = events.until(|e| *e == Event::Frame(vec![4]));
        assert!(!seen.iter().any(|e| matches!(e, Event::Dropped { .. })), "{seen:?}");
        drop(connection);
        server.join().unwrap();
    }

    /// A full relay is asked again less and less often, though each try does connect.
    #[test]
    fn a_refusal_for_now_is_tried_again_after_longer_each_time() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("ws://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                socket.read().unwrap();
                let refusal = nodecraft_sync::Frame::RefusedForNow("the relay is full".into());
                socket.send(Message::binary(refusal.encode().unwrap())).unwrap();
                let _ = socket.close(None);
                while socket.read().is_ok() {}
            }
        });
        let connection = Connection::open(relay, || {}).unwrap();
        let mut events = Events(&connection, Default::default());
        for (n, wait) in [(1, 1), (2, 2)] {
            events.until(|e| *e == Event::Connected(n));
            connection.send(n, vec![7]);
            let seen = events.until(|e| matches!(e, Event::Dropped { .. }));
            assert_eq!(seen, [Event::Dropped { why: "the relay is full".into(), retry: Duration::from_secs(wait) }]);
        }
        drop(connection);
        server.join().unwrap();
    }

    /// A certificate for `localhost` and its key, made for a test so that no key is kept in the
    /// repository, and the authority that signed it; all PEM.
    #[cfg(not(windows))]
    struct Certificate {
        cert: Vec<u8>,
        key: Vec<u8>,
        ca: Vec<u8>,
    }

    #[cfg(not(windows))]
    impl Certificate {
        /// `None`, having said so, without an `openssl` to make it with.
        fn make(dir: &std::path::Path) -> Option<Self> {
            let at = |name: &str| dir.join(name).to_str().unwrap().to_owned();
            std::fs::write(at("leaf.ext"), "basicConstraints=critical,CA:FALSE\nsubjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n").unwrap();
            // Its own settings, as not every machine with an `openssl` has the file it looks for.
            std::fs::write(at("req.cnf"), "[req]\ndistinguished_name=name\n[name]\n[ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\n")
                .unwrap();
            let openssl = |args: &[&str]| std::process::Command::new("openssl").args(args).output();
            let steps: [&[&str]; 3] = [
                &[
                    "req",
                    "-x509",
                    "-config",
                    &at("req.cnf"),
                    "-extensions",
                    "ca",
                    "-newkey",
                    "rsa:2048",
                    "-nodes",
                    "-days",
                    "1",
                    "-subj",
                    "/CN=NodeCraft test CA",
                    "-keyout",
                    &at("ca.key"),
                    "-out",
                    &at("ca.pem"),
                ],
                &[
                    "req",
                    "-config",
                    &at("req.cnf"),
                    "-newkey",
                    "rsa:2048",
                    "-nodes",
                    "-subj",
                    "/CN=localhost",
                    "-keyout",
                    &at("key.pem"),
                    "-out",
                    &at("leaf.csr"),
                ],
                &[
                    "x509",
                    "-req",
                    "-in",
                    &at("leaf.csr"),
                    "-CA",
                    &at("ca.pem"),
                    "-CAkey",
                    &at("ca.key"),
                    "-CAcreateserial",
                    "-days",
                    "1",
                    "-extfile",
                    &at("leaf.ext"),
                    "-out",
                    &at("cert.pem"),
                ],
            ];
            for step in steps {
                let Ok(made) = openssl(step) else {
                    eprintln!("skipped: no openssl to make a test certificate");
                    return None;
                };
                assert!(made.status.success(), "{step:?}");
            }
            Some(Self { cert: std::fs::read(at("cert.pem")).unwrap(), key: std::fs::read(at("key.pem")).unwrap(), ca: std::fs::read(at("ca.pem")).unwrap() })
        }
    }

    /// A `wss://` relay is reached over TLS, both ways and with large frames, when its certificate
    /// is one this computer trusts and names the address; otherwise nothing is sent to it. Without
    /// `openssl` to make a certificate the test says so and passes. Not on Windows, where the test's relay would need another
    /// kind of key.
    #[cfg(not(windows))]
    #[test]
    fn a_wss_relay_is_reached_only_with_a_certificate_to_trust() {
        let dir = tempfile::tempdir().unwrap();
        let Some(Certificate { cert, key, ca }) = Certificate::make(dir.path()) else { return };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(AtomicUsize::new(0));
        let served = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Some(tls) = accept_tls(&cert, &key, stream.unwrap()) else { continue };
                let Ok(mut socket) = tungstenite::accept_with_config(tls, Some(config())) else { continue };
                served.fetch_add(1, Ordering::AcqRel);
                while let Ok(message) = socket.read() {
                    if let Message::Binary(bytes) = message
                        && socket.send(Message::binary(bytes)).is_err()
                    {
                        break;
                    }
                }
            }
        });
        let connect = |host: &str, trust| Connection::open_with(format!("wss://{host}:{port}/"), || {}, Keepalive::default(), trust).unwrap();
        // One no authority this computer trusts signed, and one for another address.
        for (host, trust) in [("localhost", Trust::System), ("127.0.0.1", Trust::Only(ca.clone()))] {
            let connection = connect(host, trust);
            let seen = Events(&connection, Default::default()).until(|e| matches!(e, Event::Dropped { .. }));
            assert!(matches!(&seen[..], [Event::Dropped { why, .. }] if why.contains("certificate")), "{seen:?}");
        }
        assert_eq!(asked.load(Ordering::Acquire), 0, "no request reached a relay that wasn't trusted");
        let connection = connect("localhost", Trust::Only(ca));
        let mut events = Events(&connection, Default::default());
        assert_eq!(events.until(|e| matches!(e, Event::Connected(_) | Event::Dropped { .. })), [Event::Connected(1)]);
        let large: Vec<u8> = (0..(3u32 << 20)).map(|n| (n % 251) as u8).collect();
        connection.send(1, large.clone());
        connection.send(1, vec![7]);
        let seen = events.until(|e| *e == Event::Frame(vec![7]));
        assert!(seen == [Event::Frame(large), Event::Frame(vec![7])], "what came back isn't what was sent");
    }

    /// The test relay's end of TLS, from a PEM certificate and key.
    #[cfg(target_os = "macos")]
    fn accept_tls(cert: &[u8], key: &[u8], tcp: TcpStream) -> Option<impl Read + Write + use<>> {
        let identity = native_tls::Identity::from_pkcs8(cert, key).unwrap();
        native_tls::TlsAcceptor::new(identity).unwrap().accept(tcp).ok()
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn accept_tls(cert: &[u8], key: &[u8], mut tcp: TcpStream) -> Option<impl Read + Write + use<>> {
        use rustls::pki_types::pem::PemObject;
        let chain = rustls::pki_types::CertificateDer::pem_slice_iter(cert).collect::<Result<_, _>>().unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, rustls::pki_types::PrivateKeyDer::from_pem_slice(key).unwrap())
            .unwrap();
        let mut connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
        while connection.is_handshaking() {
            connection.complete_io(&mut tcp).ok()?;
        }
        Some(rustls::StreamOwned::new(connection, tcp))
    }

    /// A relay that takes the connection and then says nothing holds no one for long, and a
    /// `wss://` address is never tried without TLS.
    #[test]
    fn a_relay_without_tls_is_no_wss_relay() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = format!("wss://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut first = [0; 1];
            stream.read_exact(&mut first).unwrap();
            // What a plain relay says to it.
            stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").unwrap();
            first[0]
        });
        let connection = Connection::open(relay, || {}).unwrap();
        let seen = Events(&connection, Default::default()).until(|e| matches!(e, Event::Dropped { .. }));
        assert!(matches!(&seen[..], [Event::Dropped { why, .. }] if why.contains("secure connection")), "{seen:?}");
        assert_eq!(server.join().unwrap(), 22, "it began a TLS handshake, not a request");
    }

    #[test]
    fn a_relay_that_isnt_there_is_retried_and_its_address_never_shown() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let connection = Connection::open(format!("ws://{address}/"), || {}).unwrap();
        let seen = Events(&connection, Default::default()).until(|e| matches!(e, Event::Dropped { .. }));
        let Some(Event::Dropped { why, .. }) = seen.last() else { panic!("{seen:?}") };
        assert!(!why.contains(&address.port().to_string()), "{why}");
    }
}
