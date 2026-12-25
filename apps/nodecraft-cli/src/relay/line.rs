//! One peer's line: the frames waiting to go to it ([`Queue`]) and the socket they go out on
//! ([`Line`]).
//!
//! What waits is bounded twice: per peer, and over every peer together, where each copy in memory
//! counts once however many peers it is going to ([`Meter`]). An asset its room keeps is no copy
//! of its own and waits apart, behind the edits, so a guest taking a project's many images never
//! falls behind for it.
//!
//! A frame goes out in chunks (WebSocket fragments, which every client puts back together), and
//! the line reads between them: a peer that takes a large frame slowly is still heard, and one
//! that sends while it is sent to doesn't deadlock with the relay.
use std::collections::{BTreeSet, VecDeque};
use std::io::{ErrorKind as IoKind, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nodecraft_sync::Frame;
use tungstenite::protocol::frame::Frame as Fragment;
use tungstenite::protocol::frame::coding::{Data, OpCode};
use tungstenite::{Message, WebSocket};

use super::lock;
use super::tls::{Socket, Stream};

/// The most bytes of a frame sent before the line reads again.
const CHUNK: usize = 64 << 10;
/// The most bytes sent in one pass, when the peer takes them as fast as they come.
const BURST: usize = 1 << 20;
/// How long a pass reads when nothing waits to be sent, and when something does. While the peer
/// takes nothing, it goes from the second to the first the longer that lasts.
const POLL: Duration = Duration::from_millis(20);
const GLANCE: Duration = Duration::from_millis(1);
/// How long a peer may take to accept a chunk before the relay gives up on it.
const WRITE_WITHIN: Duration = Duration::from_secs(30);
/// What a waiting frame costs beyond its bytes, so a great many small ones count too.
const ITEM_COST: usize = 128;
/// The most assets waiting for one peer; an ask names no more.
const MAX_ASSETS: usize = 4096;
/// The most every connection together may hold of messages that haven't come whole. Past it, a
/// connection that holds more than its share ([`INCOMING_SHARE`]) is dropped.
const MAX_INCOMING_BYTES: usize = 1 << 30;
const INCOMING_SHARE: usize = 4 << 20;
/// What a ping or pong from a client takes on the wire beyond its payload.
const CONTROL_HEAD: usize = 6;

/// Bytes held by all connections together.
#[derive(Clone, Default)]
pub struct Meter(Arc<AtomicUsize>);

impl Meter {
    pub fn bytes(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }

    /// Counts `bytes` until the charge is dropped.
    pub fn charge(&self, bytes: usize) -> Arc<Charge> {
        self.0.fetch_add(bytes, Ordering::SeqCst);
        Arc::new(Charge { meter: self.clone(), bytes })
    }
}

/// Bytes counted on a [`Meter`] for as long as this lives; whoever holds the same bytes shares it.
pub struct Charge {
    meter: Meter,
    bytes: usize,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.meter.0.fetch_sub(self.bytes, Ordering::SeqCst);
    }
}

/// What a frame counts for while it waits.
pub fn cost(frame: &Frame) -> Option<usize> {
    let (head, body) = frame.wire().ok()?;
    Some(head.len().saturating_add(body.len()).saturating_add(ITEM_COST))
}

/// One frame on its way to one peer.
struct Item {
    frame: Arc<Frame>,
    cost: usize,
    charge: Option<Arc<Charge>>,
    /// Hang up once it is sent.
    close: bool,
}

#[derive(Default)]
struct Waiting {
    frames: VecDeque<Item>,
    /// Assets the room keeps, sent while no frame waits, and which those are.
    assets: VecDeque<([u8; 32], Arc<Frame>)>,
    named: BTreeSet<[u8; 32]>,
    /// The cost of `frames`, and of the one being sent.
    bytes: usize,
    /// The cost and charge of the one being sent.
    sending: Option<(usize, Option<Arc<Charge>>)>,
    /// The peer has left its room: what waits still goes out, then the line ends.
    left: bool,
    /// The peer was put out: the line ends now.
    out: bool,
}

/// The frames waiting for one peer.
#[derive(Default)]
pub struct Queue(Mutex<Waiting>);

/// What the queue has for the line.
enum Next {
    Item(Item),
    Nothing,
    /// Nothing, and nothing more will come.
    Ended,
}

impl Queue {
    /// The bytes waiting, but for assets the room keeps.
    pub fn bytes(&self) -> usize {
        lock(&self.0).bytes
    }

    /// Queues `frame`, which costs `cost` ([`cost`]).
    pub fn push(&self, frame: Arc<Frame>, cost: usize, charge: Arc<Charge>, close: bool) {
        let mut waiting = lock(&self.0);
        if waiting.left || waiting.out {
            return;
        }
        waiting.bytes = waiting.bytes.saturating_add(cost);
        waiting.frames.push_back(Item { frame, cost, charge: Some(charge), close });
    }

    /// Queues an asset the room keeps, unless it waits already.
    pub fn push_asset(&self, hash: [u8; 32], frame: Arc<Frame>) {
        let mut waiting = lock(&self.0);
        if !waiting.left && !waiting.out && waiting.assets.len() < MAX_ASSETS && waiting.named.insert(hash) {
            waiting.assets.push_back((hash, frame));
        }
    }

    /// The peer has left its room: the line sends what waits and ends.
    pub fn leave(&self) {
        let mut waiting = lock(&self.0);
        waiting.left = true;
        waiting.assets.clear();
        waiting.named.clear();
    }

    /// The peer fell behind: what waits is let go of, and the line ends.
    pub fn put_out(&self) {
        *lock(&self.0) = Waiting { left: true, out: true, ..Waiting::default() };
    }

    fn is_out(&self) -> bool {
        lock(&self.0).out
    }

    fn next(&self) -> Next {
        let mut waiting = lock(&self.0);
        if let Some(mut item) = waiting.frames.pop_front() {
            waiting.sending = Some((item.cost, item.charge.take()));
            return Next::Item(item);
        }
        if let Some((hash, frame)) = waiting.assets.pop_front() {
            waiting.named.remove(&hash);
            return Next::Item(Item { frame, cost: 0, charge: None, close: false });
        }
        if waiting.left { Next::Ended } else { Next::Nothing }
    }

    /// The frame [`Self::next`] gave has gone out.
    fn sent(&self) {
        let mut waiting = lock(&self.0);
        if let Some((cost, _)) = waiting.sending.take() {
            waiting.bytes = waiting.bytes.saturating_sub(cost);
        }
    }
}

/// A connection's bytes, watched: when the peer was last heard, and how much of a message it has
/// sent that hasn't come whole.
pub struct Watched {
    stream: Stream,
    heard: Instant,
    /// Until when the pass reads: a peer that sends steadily doesn't keep it from sending.
    until: Option<Instant>,
    incoming: Meter,
    unfinished: usize,
}

impl Watched {
    pub fn new(stream: Stream, incoming: Meter) -> Self {
        Self { stream, heard: Instant::now(), until: None, incoming, unfinished: 0 }
    }

    pub fn socket(&mut self) -> &mut Socket {
        self.stream.socket()
    }

    /// Everything that came is dealt with.
    fn whole(&mut self) {
        self.dealt_with(self.unfinished);
    }

    /// `bytes` of what came are held no longer.
    fn dealt_with(&mut self, bytes: usize) {
        let bytes = bytes.min(self.unfinished);
        self.incoming.0.fetch_sub(bytes, Ordering::SeqCst);
        self.unfinished = self.unfinished.saturating_sub(bytes);
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        self.whole();
    }
}

/// A timeout, whatever the platform calls it.
fn blocked<T>(result: std::io::Result<T>) -> std::io::Result<T> {
    result.map_err(|error| if error.kind() == IoKind::TimedOut { IoKind::WouldBlock.into() } else { error })
}

impl Read for Watched {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.until.is_some_and(|until| Instant::now() >= until) {
            return Err(IoKind::WouldBlock.into());
        }
        let n = blocked(self.stream.read(buf))?;
        if n > 0 {
            self.heard = Instant::now();
            self.unfinished = self.unfinished.saturating_add(n);
            let all = self.incoming.0.fetch_add(n, Ordering::SeqCst).saturating_add(n);
            if all > MAX_INCOMING_BYTES && self.unfinished > INCOMING_SHARE {
                return Err(std::io::Error::other("the relay is taking in too much"));
            }
        }
        Ok(n)
    }
}

impl Write for Watched {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        blocked(self.stream.write(buf))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        blocked(self.stream.flush())
    }
}

/// What a pass of the line brought.
pub enum Heard {
    /// A frame, as bytes.
    Frame(tungstenite::Bytes),
    Nothing,
    /// The line has ended: the peer went, was put out, or stopped answering.
    Ended,
}

/// How sending went.
enum Sent {
    /// Nothing is left to send.
    All,
    Some,
    Ended,
}

/// The connection to one peer that is in a room.
pub struct Line {
    socket: WebSocket<Watched>,
    queue: Arc<Queue>,
    /// The frame being sent, and how many of its bytes have been.
    sending: Option<(Item, usize)>,
    /// Since when the peer hasn't taken what is written to it.
    stalled: Option<Instant>,
    pinged: Instant,
    /// How long a peer may say nothing at all before the line ends; it is asked well before.
    silent: Duration,
    /// The last pass gave a message, which counts as coming in until the next: whoever took it
    /// may have had to wait for the rooms.
    given: bool,
}

impl Line {
    /// The line over `socket`, whose handshake and hello are done.
    pub fn new(mut socket: WebSocket<Watched>, queue: Arc<Queue>, silent: Duration) -> Self {
        // What a peer doesn't take now goes on in the next pass.
        socket.get_mut().socket().write_at_once(true);
        let _ = socket.get_mut().socket().tcp().set_nodelay(true);
        // The handshake's timeout is far too long for anything a pass does.
        let _ = socket.get_mut().socket().tcp().set_read_timeout(Some(POLL));
        Self { socket, queue, sending: None, stalled: None, pinged: Instant::now(), silent, given: false }
    }

    /// Sends some of what waits, then reads for a moment.
    pub fn pass(&mut self) -> Heard {
        if std::mem::take(&mut self.given) {
            self.socket.get_mut().whole();
        }
        let left = match self.send() {
            Sent::All => false,
            Sent::Some => true,
            Sent::Ended => return Heard::Ended,
        };
        if !self.asked() {
            return Heard::Ended;
        }
        let wait = match self.stalled {
            _ if !left => POLL,
            Some(since) => since.elapsed().clamp(GLANCE, POLL),
            None => GLANCE,
        };
        if self.socket.get_mut().socket().tcp().set_read_timeout(Some(wait)).is_err() {
            return Heard::Ended;
        }
        self.socket.get_mut().until = Instant::now().checked_add(wait);
        match self.socket.read() {
            Ok(Message::Binary(bytes)) => {
                self.given = true;
                Heard::Frame(bytes)
            }
            Ok(Message::Close(_)) => Heard::Ended,
            // These may come between the pieces of a message, which is still held.
            Ok(Message::Ping(payload) | Message::Pong(payload)) => {
                self.socket.get_mut().dealt_with(payload.len().saturating_add(CONTROL_HEAD));
                Heard::Nothing
            }
            Ok(_) => {
                self.socket.get_mut().whole();
                Heard::Nothing
            }
            Err(tungstenite::Error::Io(error)) if error.kind() == IoKind::WouldBlock => Heard::Nothing,
            Err(_) => Heard::Ended,
        }
    }

    /// Asks a quiet peer whether it is still there; `false` once it has been quiet too long. A
    /// laptop that slept or lost its network says nothing and closes nothing: without this its
    /// room would stay open, and in memory, for nobody.
    fn asked(&mut self) -> bool {
        let quiet = self.socket.get_ref().heard.elapsed();
        if quiet >= self.silent {
            return false;
        }
        let ask = self.silent / 3;
        if quiet < ask || self.pinged.elapsed() < ask || self.stalled.is_some() {
            return true;
        }
        self.pinged = Instant::now();
        match self.socket.send(Message::Ping(Default::default())) {
            Ok(()) => true,
            Err(error) => self.stall(&error),
        }
    }

    /// Notes that what was written waits for the peer; `false` if the socket failed instead.
    fn stall(&mut self, error: &tungstenite::Error) -> bool {
        match error {
            tungstenite::Error::Io(error) if error.kind() == IoKind::WouldBlock => {
                self.stalled.get_or_insert_with(Instant::now);
                true
            }
            _ => false,
        }
    }

    fn send(&mut self) -> Sent {
        if self.queue.is_out() {
            return Sent::Ended;
        }
        if let Some(since) = self.stalled {
            match self.socket.flush() {
                Ok(()) => {
                    self.stalled = None;
                    // It took what it hadn't: the peer is there.
                    self.socket.get_mut().heard = Instant::now();
                }
                Err(error) if self.stall(&error) && since.elapsed() < WRITE_WITHIN => return Sent::Some,
                Err(_) => return Sent::Ended,
            }
        }
        let mut sent = 0usize;
        while sent < BURST {
            let (item, at) = match self.sending.take() {
                Some(sending) => sending,
                None => match self.queue.next() {
                    Next::Item(item) => (item, 0),
                    Next::Nothing => return Sent::All,
                    Next::Ended => return Sent::Ended,
                },
            };
            // Read back only as it goes out: what waits is the frame itself, shared.
            let Ok((head, body)) = item.frame.wire() else { return Sent::Ended };
            let total = head.len().saturating_add(body.len());
            let end = at.saturating_add(CHUNK).min(total);
            let mut chunk = Vec::with_capacity(end.saturating_sub(at));
            chunk.extend_from_slice(head.get(at..end.min(head.len())).unwrap_or_default());
            chunk.extend_from_slice(body.get(at.saturating_sub(head.len())..end.saturating_sub(head.len())).unwrap_or_default());
            let kind = if at == 0 { Data::Binary } else { Data::Continue };
            let len = chunk.len();
            let written = self.socket.send(Message::Frame(Fragment::message(chunk, OpCode::Data(kind), end == total)));
            let stalled = match written {
                Ok(()) => {
                    // A whole chunk taken says the peer is there, though it may not get to a ping
                    // until it has read what comes before it.
                    if len == CHUNK {
                        self.socket.get_mut().heard = Instant::now();
                    }
                    false
                }
                Err(error) if self.stall(&error) => true,
                Err(_) => return Sent::Ended,
            };
            sent = sent.saturating_add(len);
            if end < total {
                self.sending = Some((item, end));
            } else {
                self.queue.sent();
                if item.close {
                    self.hang_up();
                    return Sent::Ended;
                }
            }
            if stalled {
                return Sent::Some;
            }
        }
        Sent::Some
    }

    /// Says goodbye, once what was written has gone out.
    fn hang_up(&mut self) {
        let socket = self.socket.get_mut().socket();
        socket.write_at_once(false);
        let _ = socket.tcp().set_write_timeout(Some(WRITE_WITHIN));
        // Nothing more goes out after a write that timed out.
        if self.socket.flush().is_ok() {
            let _ = self.socket.close(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    /// The handshake may take long; a pass may not, not even the first. Asked of the line's own
    /// socket: on Windows a clone keeps the timeout it was cloned with.
    #[test]
    fn a_line_reads_briefly_from_its_first_pass() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || tungstenite::client(format!("ws://{addr}/"), TcpStream::connect(addr).unwrap()).unwrap());
        let (tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let socket = tungstenite::accept(Watched::new(Stream::Plain(Socket::new(tcp)), Meter::default())).unwrap();
        let mut line = Line::new(socket, Arc::new(Queue::default()), Duration::from_secs(60));
        let timeout = line.socket.get_mut().socket().tcp().read_timeout().unwrap();
        assert!(timeout.unwrap() < Duration::from_millis(100), "{timeout:?}");
        drop(client.join().unwrap());
    }
}
