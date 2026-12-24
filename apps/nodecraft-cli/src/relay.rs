//! `relay`: passes shared projects between the people working on them (#119). Each connection
//! is a WebSocket of binary frames (`nodecraft_sync::Frame`); its first frame names a room, and
//! the room merges and forwards what its peers send. Without a store the relay keeps nothing on
//! disk and drops a room when its last peer leaves; given a folder to keep rooms in (#1068), it
//! keeps each room, its links and its media there ([`store`]), so a restart loses nothing and a
//! link works while its owner is away. Room ids are the keys to the rooms: they never reach a log
//! or the disk, where a room is named by a hash of its id.
//! A peer may come in through a share link instead (#121): the relay knows only the link's hash,
//! finds the room that holds it, and lets the peer in with the link's role.
//!
//! No peer can use the relay up for the others: what waits to go to each, and to all of them
//! together, is bounded ([`line`]), and one that has gone without saying so is let go.
mod line;
mod store;
pub mod tls;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use line::{Heard, Line, Meter, Queue, Watched, cost};
use nodecraft_sync::{Frame, MAX_FRAME_BYTES, Out, PROTOCOL, Peer, Role, Room};
use nodecraft_types::{Error, ErrorKind};
use store::{Document, RoomKey, Snapshot, Store};
use tls::{Socket, Stream, Tls};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

/// The most connections at once.
const MAX_CONNECTIONS: usize = 256;
/// The most rooms at once.
const MAX_ROOMS: usize = 64;
/// The most connections from one address that haven't said yet which room they want. Past it,
/// more from there are turned away until some do or give up, so one address that opens many and
/// says nothing can't take every slot (#701). Behind a proxy every peer has its address.
const MAX_WAITING_PER_ADDRESS: usize = 16;
/// How long a new connection has to say which room it wants.
const HELLO_WITHIN: Duration = Duration::from_secs(10);
/// The most bytes waiting for one peer: one frame of the largest size and then some. A peer
/// that falls further behind is dropped, whatever the number of frames. Assets its room keeps
/// don't count: they wait as the room's own copy. Nor is it dropped for others it asked for:
/// they come later ([`Late`]).
const MAX_WAITING_BYTES: usize = MAX_FRAME_BYTES + (32 << 20);
/// The most bytes waiting for every peer together, each copy counted once. Past it, whoever has
/// the most waiting is dropped, not whoever is sent the next frame.
const MAX_QUEUED_BYTES: usize = 1 << 30;
/// A peer's ask for the document waits while more than this is on its way to it, so asking again
/// and again makes no further copies.
const CATCH_UP_BELOW: usize = 1 << 20;
/// How many assets that came while too much waited for their asker are asked for again at once:
/// this many of the largest fit in what may wait. And how long those are waited for before the
/// next are asked for.
const AGAIN_AT_ONCE: usize = 4;
const AGAIN_WITHIN: Duration = Duration::from_secs(60);
/// How long a peer may say nothing at all, not even answer a ping, before the relay takes it for
/// gone.
const SILENT: Duration = Duration::from_secs(60);
/// How long a room nobody has shared anything in keeps its place once every place is taken.
const BLANK: Duration = Duration::from_secs(60);
/// The largest message before the hello: a hello is small.
const MAX_HELLO_BYTES: usize = 4096;
/// The largest message from who may only look: an ask for assets, or what it has of the document.
const MAX_VIEWER_BYTES: usize = 4 << 20;
/// The largest message from a commenter: a discussion, as [`Frame::CommentPut`] bounds it.
const MAX_COMMENTER_BYTES: usize = (16 << 20) + 1;
/// The most every room together may take in; past it, frames that add more are refused, but for a
/// room within its even share ([`ROOM_SHARE`]): one project's media doesn't stop the others' edits.
const MAX_RELAY_BYTES: usize = 2 << 30;
const ROOM_SHARE: usize = MAX_RELAY_BYTES / MAX_ROOMS;
/// How often one peer may say where it is; the app says it at most every 50 ms.
const PRESENCE_EVERY: Duration = Duration::from_millis(25);
/// How often what changed in a room is written to the store. A change to its links is written at
/// once.
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// How long after the store couldn't keep a room it is tried again, or once nobody is in it. That
/// takes the whole document, written out while the others wait, so not at its every change.
const TRY_AGAIN_AFTER: Duration = Duration::from_secs(60);
/// How often the store forgets the rooms nobody used for its keep.
const EXPIRE_STORED_EVERY: Duration = Duration::from_secs(3600);

/// What one peer, one address or one project may use of the relay, and who may open one.
#[derive(Clone, Debug)]
pub struct Limits {
    /// How long a peer may say nothing before the relay takes it for gone.
    pub silent: Duration,
    /// How long a room nobody has shared anything in keeps its place when others need it.
    pub blank: Duration,
    /// The most connections, and open rooms, from one address.
    pub per_address_connections: usize,
    pub per_address_rooms: usize,
    /// Behind a proxy every peer has the proxy's address: nothing is counted by address.
    pub behind_proxy: bool,
    /// Whether this machine's own addresses are counted too.
    pub count_loopback: bool,
    /// The most bytes one room's document, and its media, may each grow to.
    pub room_bytes: Option<usize>,
    /// The hash of the token whoever opens a room must say, if any.
    pub access: Option<blake3::Hash>,
    /// How often the relay says how much of it is in use, when that changed.
    pub status: Option<Duration>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            silent: SILENT,
            blank: BLANK,
            per_address_connections: 64,
            per_address_rooms: 16,
            behind_proxy: false,
            count_loopback: false,
            room_bytes: None,
            access: None,
            status: Some(Duration::from_secs(600)),
        }
    }
}

impl Limits {
    /// The address a peer from `from` counts against, if any: for IPv6 its network, as one
    /// machine has every address of a /64.
    fn counted(&self, from: IpAddr) -> Option<IpAddr> {
        let from = network(from);
        (!self.behind_proxy && (self.count_loopback || !from.is_loopback())).then_some(from)
    }
}

/// `address`, or for IPv6 its /64; an IPv4 address written as IPv6 is the IPv4 one. The IPv6
/// loopback address stays as it is.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) if !v6.is_loopback() => IpAddr::V6(std::net::Ipv6Addr::from_bits(v6.to_bits() & !u128::from(u64::MAX))),
        address => address,
    }
}

/// Whoever opened a room, if they are counted, and when.
struct Opened {
    from: Option<IpAddr>,
    at: Instant,
}

/// Where the relay keeps its rooms, and for how long and how much (#1068).
#[derive(Clone, Debug)]
pub struct Keeping {
    pub dir: PathBuf,
    /// How long a room nobody uses is kept, in seconds.
    pub keep: u64,
    /// The most bytes every room together may take on disk.
    pub max_bytes: u64,
}

/// The peer's place in its room, and the frames that wait for it.
struct Inbox {
    room: RoomKey,
    queue: Arc<Queue>,
}

/// Assets a peer asked for that the room doesn't keep, and that came while there was no room for
/// them in its queue. The relay lets go of them and asks for them again, a few at a time, once
/// the queue is nearly empty: a peer isn't dropped for having asked for a lot.
#[derive(Default)]
struct Late {
    waiting: BTreeSet<[u8; 32]>,
    /// Asked for again and not come yet, and when.
    asked: BTreeSet<[u8; 32]>,
    at: Option<Instant>,
}

#[derive(Default)]
struct Rooms {
    rooms: BTreeMap<RoomKey, Room>,
    peers: BTreeMap<Peer, Inbox>,
    /// The assets that came for a peer while too much waited for it already.
    late: BTreeMap<Peer, Late>,
    /// Who opened each room in memory, and when.
    opened: BTreeMap<RoomKey, Opened>,
    limits: Arc<Limits>,
    /// The bytes waiting for every peer together.
    queued: Meter,
    /// When links were last checked for having run out.
    expired: u64,
    /// With a store: how many times each room in memory changed, and how many of those changes
    /// the store has. An empty room stays in memory until the store has all of it.
    changed: BTreeMap<RoomKey, u64>,
    saved: BTreeMap<RoomKey, u64>,
    /// The rooms whose document the store doesn't have as it was when last taken, so what changed
    /// since won't do: it is written whole.
    rewrite: BTreeSet<RoomKey>,
    /// The assets of each room the store already has.
    stored_assets: BTreeMap<RoomKey, BTreeSet<[u8; 32]>>,
    /// The rooms the store keeps, and which of them holds each share link, as the saver last
    /// said: looked up here, so nobody waits for the disk to be told what isn't there.
    kept: BTreeSet<RoomKey>,
    kept_links: BTreeMap<[u8; 32], RoomKey>,
    /// The rooms being read back from the store, once for each peer that waits for one. The store
    /// doesn't let go of them, nor does one that is in memory already leave it: what was read
    /// would then be older than what the store has.
    reading: Vec<RoomKey>,
    /// Said that a room named another's share link.
    said_taken: bool,
    /// Wakes the saver, when there is a store.
    wake: Option<Sender<()>>,
}

/// Seconds since 1970, by the relay's clock.
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

impl Rooms {
    /// The room in memory holding the link with this hash.
    fn holding(&self, link: &[u8; 32]) -> Option<RoomKey> {
        self.rooms.iter().find(|(_, room)| room.grant(link).is_some()).map(|(key, _)| *key)
    }

    /// The room holding the link with this hash, in memory or in the store.
    fn holding_anywhere(&self, link: &[u8; 32]) -> Option<RoomKey> {
        self.holding(link).or_else(|| self.kept_links.get(link).copied())
    }

    /// Notes that the room `key` changed, for the store; a change to its links is written at once.
    fn touch(&mut self, key: RoomKey, links: bool) {
        let Some(wake) = &self.wake else { return };
        let count = self.changed.entry(key).or_default();
        *count = count.saturating_add(1);
        if links {
            let _ = wake.send(());
        }
    }

    /// Puts out whoever's link ran out, at most once a second.
    fn expire(&mut self) {
        let now = now();
        if now == self.expired {
            return;
        }
        self.expired = now;
        let mut outs = Vec::new();
        let mut changed = Vec::new();
        for (key, room) in &mut self.rooms {
            let before = room.links().count();
            outs.extend(room.expire(now));
            if room.links().count() != before {
                changed.push(*key);
            }
        }
        for key in changed {
            self.touch(key, true);
        }
        self.deliver(outs);
    }

    /// Gives `frame` from `peer` to its room, and sends on what comes of it.
    fn handle(&mut self, peer: Peer, frame: Frame) {
        let Some(room) = self.peers.get(&peer).map(|inbox| inbox.room) else { return };
        let outs = self.rooms.get_mut(&room).map(|state| state.handle(peer, frame)).unwrap_or_default();
        self.deliver(outs);
    }

    fn role_of(&self, peer: Peer) -> Option<Role> {
        self.rooms.get(&self.peers.get(&peer)?.room)?.role_of(peer)
    }

    /// The bytes on their way to `peer`.
    fn waiting_for(&self, peer: Peer) -> usize {
        self.peers.get(&peer).map_or(0, |inbox| inbox.queue.bytes())
    }

    /// Hands each frame to the connections it is for.
    fn deliver(&mut self, outs: Vec<Out>) {
        let mut behind = Vec::new();
        for out in outs {
            let (peers, frame, close) = match out {
                Out::Send(peer, frame) => (vec![peer], Arc::new(frame), false),
                Out::Share(peers, frame) => (peers, frame, false),
                Out::Close(peer, frame) => (vec![peer], Arc::new(frame), true),
            };
            let Some(cost) = cost(&frame) else { continue };
            // One copy, however many it goes to.
            let mut charge = None;
            for peer in peers {
                let Some(inbox) = self.peers.get(&peer) else { continue };
                // An asset, or the first part of one: the start of the answer to an ask.
                let asset = match &*frame {
                    Frame::AssetPut { hash, .. } | Frame::AssetPart { hash, offset: 0, .. } => Some(*hash),
                    _ => None,
                };
                if let Some((hash, late)) = asset.zip(self.late.get_mut(&peer)) {
                    late.asked.remove(&hash);
                    late.waiting.remove(&hash);
                }
                if let Frame::AssetPut { hash, .. } = &*frame
                    && self.rooms.get(&inbox.room).is_some_and(|room| room.has_asset(hash))
                {
                    inbox.queue.push_asset(*hash, Arc::clone(&frame));
                    continue;
                }
                if inbox.queue.bytes().saturating_add(cost) > MAX_WAITING_BYTES {
                    match asset {
                        Some(hash) => _ = self.late.entry(peer).or_default().waiting.insert(hash),
                        None => behind.push(peer),
                    }
                    continue;
                }
                let charge = charge.get_or_insert_with(|| self.queued.charge(cost));
                inbox.queue.push(Arc::clone(&frame), cost, Arc::clone(charge), close);
            }
        }
        for peer in behind {
            self.put_out(peer);
        }
        self.relieve(MAX_QUEUED_BYTES);
    }

    /// Asks for some of the assets that came for `peer` when there was no room for them
    /// ([`Late`]), once there is.
    fn ask_again(&mut self, peer: Peer) {
        let waiting = self.waiting_for(peer);
        let Some(late) = self.late.get_mut(&peer) else { return };
        if waiting >= CATCH_UP_BELOW || (!late.asked.is_empty() && late.at.is_some_and(|at| at.elapsed() < AGAIN_WITHIN)) {
            return;
        }
        late.asked.clear();
        while late.asked.len() < AGAIN_AT_ONCE
            && let Some(hash) = late.waiting.pop_first()
        {
            late.asked.insert(hash);
        }
        late.at = Some(Instant::now());
        let hashes: Vec<[u8; 32]> = late.asked.iter().copied().collect();
        if hashes.is_empty() {
            self.late.remove(&peer);
        } else {
            self.handle(peer, Frame::AssetGet(hashes));
        }
    }

    /// Puts out whoever has the most waiting until no more than `limit` waits in all.
    fn relieve(&mut self, limit: usize) {
        while self.queued.bytes() > limit {
            let most = self.peers.iter().map(|(peer, inbox)| (inbox.queue.bytes(), *peer)).max();
            match most {
                Some((bytes, peer)) if bytes > 0 => self.put_out(peer),
                _ => return,
            }
        }
    }

    /// Drops a peer that fell behind: its line ends at once, and it comes back by itself.
    fn put_out(&mut self, peer: Peer) {
        if let Some(inbox) = self.peers.get(&peer) {
            inbox.queue.put_out();
        }
        self.leave(peer);
    }

    /// Whether the room `key` may not take in more now: every room together holds too much, and
    /// this one more than its share.
    fn full_for(&mut self, key: &RoomKey) -> bool {
        if self.held() <= MAX_RELAY_BYTES {
            return false;
        }
        // Rooms count what they merged until they measure: measure before refusing.
        self.settle();
        self.held() > MAX_RELAY_BYTES && self.rooms.get(key).is_some_and(|room| room.held() > ROOM_SHARE)
    }

    fn held(&self) -> usize {
        self.rooms.values().map(Room::held).fold(0, usize::saturating_add)
    }

    /// Has every room that took in enough since it last measured measure what it holds.
    fn settle(&mut self) {
        for room in self.rooms.values_mut() {
            room.settle();
        }
    }

    /// Takes `peer` out of its room and tells the others it has gone. Each call removes a peer,
    /// so the leaving that delivering can cause ends.
    fn leave(&mut self, peer: Peer) {
        let Some(Inbox { room, queue }) = self.peers.remove(&peer) else { return };
        queue.leave();
        self.late.remove(&peer);
        if let Some(state) = self.rooms.get_mut(&room) {
            // Whoever was taking an asset from the peer asks the others for the rest.
            let again = state.leave(peer);
            // With a store, an empty room goes once the store has all of it.
            if state.is_empty() && self.wake.is_none() {
                self.rooms.remove(&room);
                self.opened.remove(&room);
            } else if state.is_empty() && self.changed.contains_key(&room) {
                // The last peer leaving is the room's last use: the store notes when, at once.
                self.touch(room, true);
            }
            self.deliver(again);
        }
    }
}

pub struct Relay {
    /// Where it serves plain `ws://`.
    pub addr: SocketAddr,
    /// Where it serves `wss://`, when it has a certificate (#1067).
    pub secure: Option<SocketAddr>,
    accepting: Vec<thread::JoinHandle<()>>,
}

impl Relay {
    pub fn wait(self) {
        for accepting in self.accepting {
            let _ = accepting.join();
        }
    }
}

/// What every listener's connections share: the rooms, the store and the connection counts.
#[derive(Clone)]
struct Shared {
    rooms: Arc<Mutex<Rooms>>,
    store: Option<Arc<Mutex<Store>>>,
    open: Arc<AtomicUsize>,
    next: Arc<AtomicU64>,
    waiting: ByAddress,
    /// Every connection, by address, where that is counted.
    here: ByAddress,
    /// What every connection holds of messages that haven't come whole.
    incoming: Meter,
    limits: Arc<Limits>,
}

/// Accepts connections on `listener`, each served on a thread of its own, with TLS when `tls`.
fn accept(listener: TcpListener, tls: Option<Arc<Tls>>, shared: Shared) -> Result<thread::JoinHandle<()>, Error> {
    let Shared { rooms, store, open, next, waiting, here, incoming, limits } = shared;
    thread::Builder::new()
        .name(if tls.is_some() { "relay wss" } else { "relay" }.into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let Ok(from) = stream.peer_addr().map(|addr| addr.ip()) else { continue };
                let Some(hello) = Counted::new(&waiting, network(from), MAX_WAITING_PER_ADDRESS) else { continue };
                let from = limits.counted(from);
                let Ok(counted) = from.map(|from| Counted::new(&here, from, limits.per_address_connections).ok_or(())).transpose() else { continue };
                if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    open.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let (rooms, count, peer) = (Arc::clone(&rooms), Arc::clone(&open), next.fetch_add(1, Ordering::SeqCst));
                let (store, tls, incoming, limits) = (store.clone(), tls.clone(), incoming.clone(), Arc::clone(&limits));
                let spawned = thread::Builder::new().name("relay peer".into()).spawn(move || {
                    connection(stream, tls.as_deref(), Newcomer { peer, from }, &rooms, store.as_deref(), hello, incoming, &limits);
                    lock(&rooms).leave(peer);
                    drop(counted);
                    count.fetch_sub(1, Ordering::SeqCst);
                });
                if spawned.is_err() {
                    // The closure (and its count) never ran.
                    open.fetch_sub(1, Ordering::SeqCst);
                }
            }
        })
        .map_err(|_| Error::new(ErrorKind::Internal, "the relay can't start"))
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    // A connection that failed mid-way leaves the rooms as consistent as any frame does.
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many connections each address has: those waiting to say which room they want, or all.
type ByAddress = Arc<Mutex<BTreeMap<IpAddr, usize>>>;

/// A peer that hasn't said which room it wants.
#[derive(Clone, Copy)]
struct Newcomer {
    peer: Peer,
    /// The address its rooms count against, where they are counted.
    from: Option<IpAddr>,
}

/// One connection counted against its address until it is dropped.
struct Counted {
    counts: ByAddress,
    from: IpAddr,
}

impl Counted {
    /// Counts in a connection from `from`, unless that address has `most` already.
    fn new(counts: &ByAddress, from: IpAddr, most: usize) -> Option<Self> {
        let mut held = lock(counts);
        let count = held.entry(from).or_default();
        if *count >= most {
            if *count == 0 {
                held.remove(&from);
            }
            return None;
        }
        *count = count.saturating_add(1);
        Some(Self { counts: Arc::clone(counts), from })
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        let mut held = lock(&self.counts);
        if let Some(count) = held.get_mut(&self.from) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                held.remove(&self.from);
            }
        }
    }
}

/// Serves plain `ws://` on `listen`, and `wss://` on the second address with the certificate when
/// `tls` is given: both reach the same rooms, so peers on the local network (plain) and those
/// further away or on HTTPS pages (secure) share them.
pub fn start(listen: SocketAddr, keeping: Option<Keeping>, tls: Option<(Tls, SocketAddr)>, limits: Limits) -> Result<Relay, Error> {
    let store = match keeping {
        Some(keeping) => Some(Store::open(&keeping.dir, keeping.keep, keeping.max_bytes, now()).map_err(|message| Error::new(ErrorKind::Internal, message))?),
        None => None,
    };
    let bind = |at: SocketAddr| {
        let listener = TcpListener::bind(at).map_err(|_| Error::new(ErrorKind::Network, "the relay can't listen on that address"))?;
        let addr = listener.local_addr().map_err(|_| Error::new(ErrorKind::Network, "the relay's address isn't known"))?;
        Ok::<_, Error>((listener, addr))
    };
    let (listener, addr) = bind(listen)?;
    let secure = tls
        .map(|(tls, at)| {
            bind(at)
                .map(|(listener, addr)| (tls, listener, addr))
                .map_err(|_| Error::new(ErrorKind::Network, "the relay can't listen for wss:// on that address (--tls-listen)"))
        })
        .transpose()?;
    let limits = Arc::new(limits);
    let rooms = Arc::new(Mutex::new(Rooms { limits: Arc::clone(&limits), ..Rooms::default() }));
    let store = store.map(|store| Arc::new(Mutex::new(store)));
    if let Some(store) = &store {
        let (wake, woken) = channel();
        {
            let mut rooms = lock(&rooms);
            rooms.wake = Some(wake);
            rooms.stored(lock(store).index());
        }
        let (rooms, store) = (Arc::clone(&rooms), Arc::clone(store));
        thread::Builder::new()
            .name("relay store".into())
            .spawn(move || saver(&rooms, &store, &woken))
            .map_err(|_| Error::new(ErrorKind::Internal, "the relay can't start"))?;
    }
    let incoming = Meter::default();
    if let Some(every) = limits.status {
        let (rooms, incoming) = (Arc::downgrade(&rooms), incoming.clone());
        thread::Builder::new()
            .name("relay status".into())
            .spawn(move || say_status(&rooms, &incoming, every))
            .map_err(|_| Error::new(ErrorKind::Internal, "the relay can't start"))?;
    }
    let shared = Shared {
        rooms,
        store,
        open: Arc::default(),
        next: Arc::new(AtomicU64::new(1)),
        waiting: ByAddress::default(),
        here: ByAddress::default(),
        incoming,
        limits,
    };
    let mut accepting = vec![accept(listener, None, shared.clone())?];
    let secure = match secure {
        Some((tls, listener, at)) => {
            accepting.push(accept(listener, Some(Arc::new(tls)), shared)?);
            Some(at)
        }
        None => None,
    };
    Ok(Relay { addr, secure, accepting })
}

fn config(largest: usize) -> WebSocketConfig {
    WebSocketConfig::default().max_message_size(Some(largest)).max_frame_size(Some(largest))
}

/// Serves one peer until it leaves, is refused, or the connection fails.
#[allow(clippy::too_many_arguments)]
fn connection(
    stream: TcpStream,
    tls: Option<&Tls>,
    newcomer: Newcomer,
    rooms: &Mutex<Rooms>,
    store: Option<&Mutex<Store>>,
    hello: Counted,
    incoming: Meter,
    limits: &Limits,
) {
    // The TLS handshake, like the hello, has HELLO_WITHIN to finish.
    if stream.set_read_timeout(Some(HELLO_WITHIN)).is_err() || stream.set_write_timeout(Some(HELLO_WITHIN)).is_err() {
        return;
    }
    let stream = match tls {
        Some(tls) => {
            let Some(secure) = tls.accept(Socket::new(stream)) else { return };
            secure
        }
        None => Stream::Plain(Socket::new(stream)),
    };
    let Ok(mut socket) = tungstenite::accept_with_config(Watched::new(stream, incoming), Some(config(MAX_HELLO_BYTES))) else { return };
    let queue = Arc::new(Queue::default());
    if !enter(&mut socket, newcomer, &queue, rooms, store) {
        return;
    }
    let peer = newcomer.peer;
    drop(hello);
    // Only an editor sends anything large; what a viewer may send is an ask for assets, and a
    // commenter a discussion.
    let largest = match lock(rooms).role_of(peer) {
        Some(Role::View) => MAX_VIEWER_BYTES,
        Some(Role::Comment) => MAX_COMMENTER_BYTES,
        // Turned away: its refusal waits in the queue.
        None => MAX_HELLO_BYTES,
        Some(Role::Edit | Role::Owner) => MAX_FRAME_BYTES,
    };
    socket.set_config(|c| *c = config(largest));
    serve(Line::new(socket, queue, limits.silent), peer, rooms);
}

/// Reads the hello and joins its room; `false` if the peer doesn't get in.
fn enter(socket: &mut WebSocket<Watched>, Newcomer { peer, from }: Newcomer, queue: &Arc<Queue>, rooms: &Mutex<Rooms>, store: Option<&Mutex<Store>>) -> bool {
    let started = Instant::now();
    let hello = loop {
        match socket.read() {
            Ok(Message::Binary(bytes)) => break Frame::decode(&bytes),
            Ok(Message::Close(_)) | Err(_) => return false,
            Ok(_) if started.elapsed() < HELLO_WITHIN => continue,
            Ok(_) => return false,
        }
    };
    let (room, token, name, reads_links, link) = match hello {
        Ok(Frame::Hello { protocol: PROTOCOL, room, token, name, links }) => (Some(store::key(&room)), token, name, links, None),
        Ok(Frame::HelloLink { protocol: PROTOCOL, link }) => (None, None, None, false, Some(link.hash())),
        Ok(Frame::Hello { .. } | Frame::HelloLink { .. }) => return refuse(socket, "this relay speaks another version of the protocol"),
        _ => return refuse(socket, "a connection starts with a hello"),
    };
    // A kept room comes back from the store before the peer goes in. It is read without the
    // rooms held, so a large room doesn't keep everyone else waiting.
    if let Some(store) = store {
        // A link's holder opens the owner's room, not one of their own.
        let from = from.filter(|_| link.is_none());
        let wanted = lock(rooms).start_reading(room.as_ref(), link.as_ref(), from);
        let wanted = match wanted {
            Ok(wanted) => wanted,
            Err(why) => return refuse_for_now(socket, why),
        };
        if let Some(key) = wanted {
            let read = {
                let mut held = lock(store);
                held.load(&key).map(|restored| (restored, held.assets_of(&key)))
            };
            let mut rooms = lock(rooms);
            rooms.stop_reading(&key);
            // Past the relay's limits, the peer waits.
            if let Some((restored, assets)) = read
                && !rooms.bring_back(key, restored, assets, from)
            {
                drop(rooms);
                return refuse_for_now(socket, FULL);
            }
        }
    }
    let mut rooms = lock(rooms);
    // The saver may have let the room go from memory between the two looks: read it again, now
    // with the rooms held, rather than start an empty room over the kept one.
    if let Some(store) = store
        && let Some(key) = rooms.to_bring_back(room.as_ref(), link.as_ref())
    {
        let mut held = lock(store);
        if let Some(restored) = held.has(&key).then(|| held.load(&key)).flatten() {
            let assets = held.assets_of(&key);
            drop(held);
            // Never an empty room over a kept one.
            if !rooms.bring_back(key, restored, assets, from.filter(|_| link.is_none())) {
                drop(rooms);
                return refuse_for_now(socket, FULL);
            }
        }
    }
    if let Some(link) = link {
        let Some(room) = rooms.holding(&link) else {
            drop(rooms);
            return refuse(socket, "that share link doesn't open a project being shared now");
        };
        rooms.peers.insert(peer, Inbox { room, queue: Arc::clone(queue) });
        let outs = rooms.rooms.get_mut(&room).map(|state| state.join_link(peer, link, now())).unwrap_or_default();
        // A join is a use: the store keeps a room people visit, though nobody edits it.
        rooms.touch(room, false);
        let refused = outs.iter().any(|out| matches!(out, Out::Close(p, _) if *p == peer));
        rooms.deliver(outs);
        if refused {
            // The refusal is on its way through the inbox; the peer is no longer anyone's.
            rooms.leave(peer);
        }
        return true;
    }
    let Some(room) = room else { return false };
    if !rooms.rooms.contains_key(&room) {
        // Only opening a room takes the token, so whoever joins needs none.
        match (rooms.limits.access, token) {
            (Some(access), Some(token)) if token.hash() != access => {
                drop(rooms);
                let why = if token.is_none() { "this relay needs an access token to share a project" } else { "this relay doesn't take that access token" };
                return refuse(socket, why);
            }
            // Someone joining, before the project's owner is back.
            (Some(_), None) => {
                drop(rooms);
                return refuse_for_now(socket, "that project isn't open on this relay, and opening one here needs an access token");
            }
            _ => {}
        }
        if let Err(why) = rooms.may_open(from) {
            drop(rooms);
            return refuse_for_now(socket, why);
        }
        rooms.open(room, Room::new(), from);
    }
    rooms.peers.insert(peer, Inbox { room, queue: Arc::clone(queue) });
    // A join of a room the relay has is a use. A new room counts once its owner sends something,
    // so a hello with a made-up id leaves nothing in the store.
    let used = rooms.rooms.get(&room).is_some_and(|room| !room.is_blank());
    let outs = rooms.rooms.get_mut(&room).map(|state| state.join_as(peer, name, reads_links)).unwrap_or_default();
    rooms.deliver(outs);
    if used {
        rooms.touch(room, false);
    }
    true
}

/// Every place in the relay is taken, or what its rooms may take in.
const FULL: &str = "the relay is full; try again in a moment";

/// Says every so often, when it changed, how much of the relay is in use: counts only, never
/// which rooms or who is in them. Ends with the relay.
fn say_status(rooms: &Weak<Mutex<Rooms>>, incoming: &Meter, every: Duration) {
    let mut said = String::new();
    loop {
        thread::sleep(every);
        let Some(rooms) = rooms.upgrade() else { return };
        let status = lock(&rooms).status(incoming.bytes());
        if status != said {
            let _ = writeln!(std::io::stderr(), "{status}");
            said = status;
        }
    }
}

/// Turns a peer away for good: trying again changes nothing.
fn refuse(socket: &mut WebSocket<Watched>, message: &str) -> bool {
    turn_away(socket, &Frame::Refused(message.into()))
}

/// Turns a peer away for now: it comes back by itself.
fn refuse_for_now(socket: &mut WebSocket<Watched>, message: &str) -> bool {
    turn_away(socket, &Frame::RefusedForNow(message.into()))
}

fn turn_away(socket: &mut WebSocket<Watched>, refusal: &Frame) -> bool {
    if let Ok(bytes) = refusal.encode() {
        let _ = socket.send(Message::binary(bytes));
    }
    let _ = socket.close(None);
    let _ = socket.flush();
    false
}

fn serve(mut line: Line, peer: Peer, rooms: &Mutex<Rooms>) {
    // When the peer last said where it is, and the latest it said too soon after: that one is
    // passed on once PRESENCE_EVERY is up, so the others see where it stopped.
    let mut moved: Option<Instant> = None;
    let mut held: Option<Frame> = None;
    // The latest ask for the document, while more than CATCH_UP_BELOW is on its way already.
    let mut catching_up: Option<Frame> = None;
    let mut swept = Instant::now();
    loop {
        if !moved.is_some_and(|at| at.elapsed() < PRESENCE_EVERY)
            && let Some(frame) = held.take()
        {
            moved = Some(Instant::now());
            lock(rooms).handle(peer, frame);
        }
        if catching_up.is_some() {
            let mut rooms = lock(rooms);
            if rooms.waiting_for(peer) < CATCH_UP_BELOW
                && let Some(frame) = catching_up.take()
            {
                rooms.handle(peer, frame);
            }
        }
        // Links run out by the second; each line looks for the others too.
        if swept.elapsed() >= Duration::from_secs(1) {
            swept = Instant::now();
            let mut rooms = lock(rooms);
            rooms.expire();
            rooms.ask_again(peer);
        }
        let bytes = match line.pass() {
            Heard::Frame(bytes) => bytes,
            Heard::Nothing => continue,
            Heard::Ended => return,
        };
        let frame = Frame::decode(&bytes);
        // The decoded frame holds its own bytes.
        drop(bytes);
        let mut rooms = lock(rooms);
        let Some(room) = rooms.peers.get(&peer).map(|inbox| inbox.room) else { continue };
        // What the store keeps of a room: its document, its media and its links.
        let changes = matches!(
            frame,
            Ok(Frame::Update(_) | Frame::Step2(_) | Frame::AssetPut { .. } | Frame::CommentPut { .. } | Frame::LinkPut { .. } | Frame::LinkRevoke(_))
        );
        let links = matches!(frame, Ok(Frame::LinkPut { .. } | Frame::LinkRevoke(_)));
        match frame {
            Ok(frame @ Frame::Presence(_)) if moved.is_some_and(|at| at.elapsed() < PRESENCE_EVERY) => held = Some(frame),
            // A presence replaces the one the room holds for this peer, so it isn't weighed
            // against MAX_RELAY_BYTES.
            Ok(frame @ Frame::Presence(_)) => {
                moved = Some(Instant::now());
                rooms.handle(peer, frame);
            }
            Ok(frame @ Frame::Step1(_)) if rooms.waiting_for(peer) >= CATCH_UP_BELOW => catching_up = Some(frame),
            // What would add to what the relay holds waits until there is room for it.
            Ok(Frame::Update(_) | Frame::Step2(_) | Frame::AssetPut { .. } | Frame::CommentPut { .. }) if rooms.full_for(&room) => {
                rooms.deliver(vec![Out::Close(peer, Frame::RefusedForNow("the relay is full".into()))]);
            }
            // A link names one room, whether that is open or only in the store: another room may
            // not take it over. The link is passed over and the rest goes on, so whoever took a
            // link's hash first can't keep its owner out.
            Ok(Frame::LinkPut { hash, .. })
                if rooms.rooms.get(&room).and_then(|state| state.role_of(peer)) == Some(Role::Owner)
                    && rooms.holding_anywhere(&hash).is_some_and(|holder| holder != room) =>
            {
                if !std::mem::replace(&mut rooms.said_taken, true) {
                    let _ = writeln!(std::io::stderr(), "The relay passed over a share link that belongs to another project.");
                }
            }
            Ok(frame) => rooms.handle(peer, frame),
            Err(_) => rooms.deliver(vec![Out::Close(peer, Frame::Refused("a frame the relay can't read".into()))]),
        }
        if changes {
            rooms.touch(room, links);
        }
    }
}

/// Writes what changed in each room to the store, every [`SAVE_EVERY`] or when woken, and lets an
/// empty room go once the store has all of it. Only this thread writes the store, so what it
/// writes is always the latest it took. Rooms are written one after another, each one's changes
/// taken under the rooms' lock, which costs no more than there are of them, and written without
/// it.
fn saver(rooms: &Mutex<Rooms>, store: &Mutex<Store>, woken: &Receiver<()>) {
    let mut saver = Saver::default();
    let mut expired = Instant::now();
    loop {
        match woken.recv_timeout(SAVE_EVERY) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        // Whatever else woke it meanwhile is in this pass.
        while woken.try_recv().is_ok() {}
        if expired.elapsed() >= EXPIRE_STORED_EVERY {
            expired = Instant::now();
            let busy = lock(rooms).busy();
            let index = {
                let mut store = lock(store);
                store.expire(now(), &busy);
                store.index()
            };
            lock(rooms).stored(index);
        }
        saver.pass(rooms, store);
    }
}

#[derive(Default)]
struct Saver {
    /// The rooms the store couldn't keep, and when it last tried.
    failed: BTreeMap<RoomKey, Instant>,
    /// Said that it couldn't, since a save last succeeded.
    said: bool,
}

impl Saver {
    /// Writes each room that changed once.
    fn pass(&mut self, rooms: &Mutex<Rooms>, store: &Mutex<Store>) {
        let changed = {
            let mut held = lock(rooms);
            self.failed.retain(|key, at| {
                let waits = at.elapsed() < TRY_AGAIN_AFTER;
                if !waits {
                    held.saved.remove(key);
                }
                waits
            });
            held.unsaved()
        };
        for key in changed {
            if self.failed.contains_key(&key) && lock(rooms).peopled(&key) {
                let Some((at, links)) = lock(rooms).links_now(&key) else { continue };
                let index = {
                    let mut store = lock(store);
                    store.keep_links(&key, &links, now());
                    store.index()
                };
                let mut held = lock(rooms);
                held.saved.insert(key, at);
                held.stored(index);
                continue;
            }
            let Some((at, snapshot, busy)) = lock(rooms).snapshot(&key) else { continue };
            let hashes: BTreeSet<[u8; 32]> = snapshot.assets.iter().map(|(hash, _)| *hash).collect();
            let (links, used) = (snapshot.links.clone(), snapshot.used);
            let mut held_store = lock(store);
            let assets = match held_store.save(key, snapshot, &busy) {
                Ok(()) => {
                    self.said = false;
                    self.failed.remove(&key);
                    None
                }
                Err(not_kept) => {
                    // Said once until a save succeeds again, without naming the room.
                    if !self.said {
                        let why = if not_kept == store::NotKept::Full { "the store is full" } else { "it can't write its store folder" };
                        let _ = writeln!(std::io::stderr(), "The relay couldn't keep the latest of a room: {why}.");
                    }
                    self.said = true;
                    self.failed.insert(key, Instant::now());
                    // What the store had of the room stays, but never with a link taken back since.
                    held_store.keep_links(&key, &links, used);
                    Some(held_store.assets_of(&key))
                }
            };
            let index = held_store.index();
            let folding = held_store.to_fold(&key);
            drop(held_store);
            let mut held = lock(rooms);
            // The room counts as saved, so an empty one leaves memory; the next change tries again.
            held.saved.insert(key, at);
            match assets {
                None => {
                    held.stored_assets.entry(key).or_default().extend(hashes);
                    held.rewrite.remove(&key);
                }
                Some(assets) => {
                    held.stored_assets.insert(key, assets);
                    held.rewrite.insert(key);
                }
            }
            held.stored(index);
            let unchanged = held.changed.get(&key).copied().unwrap_or(0) == at;
            if unchanged && held.rooms.get(&key).is_some_and(Room::is_empty) && !held.reading.contains(&key) {
                held.forget(key);
            }
            drop(held);
            if let Some(folding) = folding {
                // From the files alone: neither the rooms nor the store wait for it.
                let folded = folding.run();
                lock(store).folded(&key, folded);
            }
        }
    }
}

impl Rooms {
    fn peopled(&self, key: &RoomKey) -> bool {
        self.rooms.get(key).is_some_and(|room| !room.is_empty())
    }

    /// The links of a room the store can't keep now, and which change they are as of. What it
    /// took in meanwhile isn't held for later: from here on only the whole document has it.
    fn links_now(&mut self, key: &RoomKey) -> Option<(u64, store::Links)> {
        let at = self.changed.get(key).copied()?;
        let room = self.rooms.get_mut(key)?;
        let _ = room.take_log();
        self.rewrite.insert(*key);
        Some((at, room.links().map(|(hash, grant)| (*hash, grant.clone())).collect()))
    }

    /// The rooms someone is in, or is about to be.
    fn busy(&self) -> BTreeSet<RoomKey> {
        self.peers.values().map(|inbox| inbox.room).chain(self.reading.iter().copied()).collect()
    }

    /// Takes note of what the store keeps now. A room it let go to make space is written whole
    /// again at its next save.
    fn stored(&mut self, (kept, links): (BTreeSet<RoomKey>, BTreeMap<[u8; 32], RoomKey>)) {
        for key in self.kept.difference(&kept) {
            self.stored_assets.remove(key);
            self.saved.remove(key);
            if self.rooms.contains_key(key) {
                self.rewrite.insert(*key);
            }
        }
        self.kept = kept;
        self.kept_links = links;
    }

    /// The rooms with changes the store hasn't got. An empty room with none leaves memory.
    fn unsaved(&mut self) -> Vec<RoomKey> {
        let mut unsaved = Vec::new();
        let mut gone = Vec::new();
        for (key, room) in &self.rooms {
            // A room nobody changed (or joined) since it came into memory has nothing to keep:
            // a stranger's hello with a new id never takes a place in the store.
            match self.changed.get(key) {
                // A damaged room is kept as it was last written.
                Some(at) if self.saved.get(key) != Some(at) && !room.is_damaged() => unsaved.push(*key),
                _ if room.is_empty() && !self.reading.contains(key) => gone.push(*key),
                _ => {}
            }
        }
        for key in gone {
            self.forget(key);
        }
        unsaved
    }

    /// What the store is to keep of the room `key`, which change that is, and the rooms someone
    /// is in. Its updates and media are the room's own copies.
    fn snapshot(&mut self, key: &RoomKey) -> Option<(u64, Snapshot, BTreeSet<RoomKey>)> {
        let room = self.rooms.get_mut(key)?;
        let at = self.changed.get(key).copied()?;
        let document = match room.take_log() {
            Some(updates) if !self.rewrite.contains(key) => Document::More(updates),
            _ => Document::Whole(room.document()?),
        };
        let stored = self.stored_assets.get(key);
        let assets =
            room.assets().filter(|(hash, _)| stored.is_none_or(|stored| !stored.contains(*hash))).map(|(hash, asset)| (*hash, asset.clone())).collect();
        let links = room.links().map(|(hash, grant)| (*hash, grant.clone())).collect();
        Some((at, Snapshot { document, links, assets, used: now() }, self.busy()))
    }

    /// Whether one more room may be open, for a peer from `from`; else why not now. A room nobody
    /// has shared anything in for a while makes way when every place is taken.
    fn may_open(&mut self, from: Option<IpAddr>) -> Result<(), &'static str> {
        if from.is_some() && self.opened.values().filter(|opened| opened.from == from).count() >= self.limits.per_address_rooms {
            return Err("your address has as many projects open on this relay as it may");
        }
        if self.rooms.len() < MAX_ROOMS {
            return Ok(());
        }
        let blank = self.rooms.iter().filter(|(_, room)| room.is_blank()).filter_map(|(key, _)| Some((self.opened.get(key)?.at, *key))).min();
        match blank {
            Some((at, key)) if at.elapsed() >= self.limits.blank => {
                self.close(key);
                Ok(())
            }
            _ => Err("the relay has no room for another project"),
        }
    }

    /// Lets go of a room nobody shared anything in, with whoever is in it: they come back.
    fn close(&mut self, key: RoomKey) {
        let peers: Vec<Peer> = self.peers.iter().filter(|(_, inbox)| inbox.room == key).map(|(peer, _)| *peer).collect();
        for peer in peers {
            self.deliver(vec![Out::Close(
                peer,
                Frame::RefusedForNow("the relay gave this project's place to another, as nothing was shared in it yet".into()),
            )]);
            self.leave(peer);
        }
        self.forget(key);
    }

    fn open(&mut self, key: RoomKey, mut room: Room, from: Option<IpAddr>) {
        if let Some(bytes) = self.limits.room_bytes {
            room.limit_to(bytes);
        }
        if self.wake.is_some() {
            room.keep_log();
        }
        self.rooms.insert(key, room);
        self.opened.insert(key, Opened { from, at: Instant::now() });
    }

    /// How much of the relay is in use, in one line that names no one.
    fn status(&self, incoming: usize) -> String {
        let mib = |bytes: usize| bytes.div_ceil(1 << 20);
        format!(
            "In use: {} of {MAX_ROOMS} projects, {} people, {} of {} MiB held, {} of {} MiB on its way out, {} MiB on its way in.",
            self.rooms.len(),
            self.peers.len(),
            mib(self.held()),
            mib(MAX_RELAY_BYTES),
            mib(self.queued.bytes()),
            mib(MAX_QUEUED_BYTES),
            mib(incoming)
        )
    }

    /// The room a hello asks for, by its key or a link, when only the store has it.
    fn to_bring_back(&self, room: Option<&RoomKey>, link: Option<&[u8; 32]>) -> Option<RoomKey> {
        let key = match (room, link) {
            (Some(key), _) => *key,
            (None, Some(link)) => self.holding_anywhere(link)?,
            (None, None) => return None,
        };
        (self.kept.contains(&key) && !self.rooms.contains_key(&key)).then_some(key)
    }

    /// The room a hello asks for ([`Self::to_bring_back`]), now being read from the store until
    /// [`Self::stop_reading`]; why not now, if no more rooms may be open.
    fn start_reading(&mut self, room: Option<&RoomKey>, link: Option<&[u8; 32]>, from: Option<IpAddr>) -> Result<Option<RoomKey>, &'static str> {
        let Some(key) = self.to_bring_back(room, link) else { return Ok(None) };
        self.may_open(from)?;
        self.reading.push(key);
        Ok(Some(key))
    }

    fn stop_reading(&mut self, key: &RoomKey) {
        if let Some(at) = self.reading.iter().position(|reading| reading == key) {
            self.reading.swap_remove(at);
        }
    }

    /// Puts a room read back from the store into memory, as the store has it, if there is room
    /// for it: no more rooms than [`MAX_ROOMS`] and no more bytes than [`MAX_RELAY_BYTES`].
    /// Whether it is in memory now. One the store let go since it was read is all here is of it,
    /// so it is written whole again.
    fn bring_back(&mut self, key: RoomKey, restored: Room, assets: BTreeSet<[u8; 32]>, from: Option<IpAddr>) -> bool {
        if self.rooms.contains_key(&key) {
            return true;
        }
        if self.may_open(from).is_err() || self.held().saturating_add(restored.held()) > MAX_RELAY_BYTES {
            return false;
        }
        self.open(key, restored, from);
        self.changed.insert(key, 0);
        if self.kept.contains(&key) {
            self.saved.insert(key, 0);
            self.stored_assets.insert(key, assets);
        } else {
            self.rewrite.insert(key);
        }
        true
    }

    /// Lets an empty room go from memory; the store keeps it.
    fn forget(&mut self, key: RoomKey) {
        self.rooms.remove(&key);
        self.opened.remove(&key);
        self.changed.remove(&key);
        self.saved.remove(&key);
        self.rewrite.remove(&key);
        self.stored_assets.remove(&key);
    }
}

#[cfg(test)]
mod tests;
