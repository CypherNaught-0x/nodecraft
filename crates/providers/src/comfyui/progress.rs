//! Live progress from the server's WebSocket (#9). The server sends progress for the prompts a
//! client queued to the socket opened with that client's id, so the socket is opened before a
//! prompt is queued and drained whenever a run is polled. Progress is a bonus: a socket that
//! can't be opened (a browser, a proxy that refuses upgrades, a bad certificate) leaves polling
//! to report queue position and completion, as before.
//!
//! [`Feeds`] opens sockets; [`native`] is the desktop and CLI one. Trackers live in memory, so a
//! run resumed after a restart (or retried after a lost reply) shows no fraction until it ends.
//! The socket is closed once no prompt is tracked, so an idle app never holds a server's
//! broadcasts unread.
//!
//! **Previews.** A sampler can send pictures of what it is making. They are asked for only for a
//! run whose host shows them ([`Feeds::pictures`]), matched to their prompt, and only the newest
//! is kept, under [`MAX_PICTURE_BYTES`]. They are for looking at: never a result.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use nodecraft_comfy::{self as comfy, ApiWorkflow, PromptProgress};

use crate::ProviderError;
use crate::provider::{BoxFuture, Output};

/// Most messages one poll reads, so a chatty server can't hold a poll.
const MAX_DRAIN: usize = 4096;
/// Most prompts tracked at once; the oldest is forgotten first.
const MAX_TRACKED: usize = 64;
/// How long after a failed open, or a lost socket, the next is tried.
const RETRY_MS: u64 = 30_000;
/// Longest node label a run's message shows.
const MAX_LABEL_CHARS: usize = 80;

/// Largest preview picture shown; a bigger one is dropped. A sampler's are small JPEGs.
pub const MAX_PICTURE_BYTES: usize = 4 * 1024 * 1024;
/// Longest side of a preview picture, in pixels, so a small file can't decode to a huge image.
const MAX_PICTURE_SIDE: u32 = 4096;

/// One message from the server, as the socket delivered it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// JSON: what the server is doing.
    Text(String),
    /// A preview picture in ComfyUI's binary framing.
    Binary(Vec<u8>),
}

/// An open socket, read without waiting.
pub trait Feed: Send {
    /// The messages received since the last call, in order, at most `max`. One too large to be of
    /// use is dropped. An error means the connection is gone.
    fn drain(&mut self, max: usize) -> Result<Vec<Message>, ProviderError>;
}

/// Opens sockets to a server.
pub trait Feeds: Send + Sync {
    /// Opens `url` with `headers` (the auth header, a secret: never logged). Resolves quickly: a
    /// feed may still be connecting, and reads nothing until it is.
    fn open(&self, url: String, headers: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Feed>, ProviderError>>;

    /// Whether the host shows preview pictures, so servers are asked to make and send them. A
    /// host that says no gets feeds without [`Message::Binary`].
    fn pictures(&self) -> bool {
        false
    }
}

/// What a running prompt is doing, from [`Live::progress`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Now {
    pub(crate) fraction: f32,
    /// What the node running now is called.
    pub(crate) node: Option<String>,
    /// The newest preview picture, if one came since the last call.
    pub(crate) picture: Option<Output>,
}

#[derive(Default)]
struct State {
    feed: Option<Box<dyn Feed>>,
    opening: bool,
    /// Submits that may yet track a prompt: the socket stays open for them.
    submitting: usize,
    retry_at: u64,
    tracked: VecDeque<Tracked>,
}

struct Tracked {
    prompt_id: String,
    progress: PromptProgress,
    /// What each node is called: its title, or its class.
    labels: BTreeMap<String, String>,
    /// Its run shows preview pictures.
    pictures: bool,
    /// The newest picture not yet handed out.
    picture: Option<Output>,
}

impl Tracked {
    /// The server is working on it: started, and not ended.
    fn is_running(&self) -> bool {
        self.progress.started() && self.progress.outcome().is_none()
    }
}

/// The socket and the prompts it reports on.
pub(crate) struct Live {
    feeds: Arc<dyn Feeds>,
    state: Mutex<State>,
}

/// A submit in progress. However it ends (queued, refused, or its future dropped), the socket is
/// closed when nothing is left that needs it.
pub(crate) struct Submitting<'a>(&'a Live);

impl Drop for Submitting<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.submitting = state.submitting.saturating_sub(1);
        state.close_if_idle();
    }
}

impl State {
    fn close_if_idle(&mut self) {
        if self.tracked.is_empty() && self.submitting == 0 {
            self.feed = None;
        }
    }

    /// Keeps the picture in `message` for the prompt it is of. Newer servers name the prompt;
    /// older ones send only the picture, which is the running prompt's when that is certain.
    fn note_picture(&mut self, message: &[u8]) {
        if !self.tracked.iter().any(|t| t.pictures) || message.len() > MAX_PICTURE_BYTES {
            return;
        }
        let Ok(comfy::WsEvent::Preview { bytes, prompt_id, .. }) = comfy::parse_binary(message) else { return };
        let of = match prompt_id {
            Some(id) => self.tracked.iter_mut().find(|t| t.prompt_id == id),
            None => {
                let mut running = self.tracked.iter_mut().filter(|t| t.is_running());
                let first = running.next();
                if running.next().is_some() { None } else { first }
            }
        };
        let Some(tracked) = of.filter(|t| t.pictures) else { return };
        if let Some(picture) = picture(bytes) {
            tracked.picture = Some(picture);
        }
    }
}

/// `bytes` as a picture to show, if that is what they are, whatever the server called them.
fn picture(bytes: Vec<u8>) -> Option<Output> {
    let mime = nodecraft_media::sniff(&bytes).map(|sniffed| sniffed.mime).filter(|mime| matches!(*mime, "image/jpeg" | "image/png" | "image/webp"))?;
    let meta = nodecraft_media::probe_image(&bytes, &nodecraft_media::Limits::default()).ok()?;
    if meta.width > MAX_PICTURE_SIDE || meta.height > MAX_PICTURE_SIDE {
        return None;
    }
    Some(Output::Bytes { mime: mime.to_owned(), bytes: Arc::from(bytes) })
}

/// Clears `opening` however [`Live::connect`] ends, including when its future is dropped.
struct Opening<'a>(&'a Live);

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        self.0.state().opening = false;
    }
}

impl Live {
    pub(crate) fn new(feeds: Arc<dyn Feeds>) -> Self {
        Self { feeds, state: Mutex::new(State::default()) }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes a submit that will [`Self::connect`] and may [`Self::track`] a prompt.
    pub(crate) fn submitting(&self) -> Submitting<'_> {
        let mut state = self.state();
        state.submitting = state.submitting.saturating_add(1);
        Submitting(self)
    }

    /// Opens the socket unless it is open, being opened, or failed recently. Never fails: without
    /// a socket, runs report no fraction.
    pub(crate) async fn connect(&self, url: String, headers: Vec<(String, String)>, now_ms: u64) {
        {
            let mut state = self.state();
            if state.feed.is_some() || state.opening || now_ms < state.retry_at {
                return;
            }
            state.opening = true;
        }
        let opening = Opening(self);
        let opened = self.feeds.open(url, headers).await;
        drop(opening);
        let mut state = self.state();
        match opened {
            Ok(feed) => state.feed = Some(feed),
            Err(_) => state.retry_at = now_ms.saturating_add(RETRY_MS),
        }
    }

    /// Whether servers may be asked for preview pictures.
    pub(crate) fn pictures(&self) -> bool {
        self.feeds.pictures()
    }

    /// Starts tracking `prompt_id`, which runs `workflow`; `pictures` keeps its previews.
    pub(crate) fn track(&self, prompt_id: &str, workflow: &ApiWorkflow, pictures: bool) {
        let Ok(progress) = PromptProgress::new(prompt_id, workflow.ids()) else { return };
        let labels = workflow
            .nodes
            .iter()
            .map(|(id, node)| (id.clone(), node.title.as_deref().unwrap_or(&node.class_type).chars().take(MAX_LABEL_CHARS).collect()))
            .collect();
        let mut state = self.state();
        state.tracked.retain(|t| t.prompt_id != prompt_id);
        if state.tracked.len() >= MAX_TRACKED {
            state.tracked.pop_front();
        }
        state.tracked.push_back(Tracked { prompt_id: prompt_id.to_owned(), progress, labels, pictures, picture: None });
    }

    /// Stops tracking `prompt_id`; the socket closes with the last one.
    pub(crate) fn forget(&self, prompt_id: &str) {
        let mut state = self.state();
        state.tracked.retain(|t| t.prompt_id != prompt_id);
        state.close_if_idle();
    }

    /// Reads what the server sent and returns `prompt_id`'s progress once it has started.
    pub(crate) fn progress(&self, prompt_id: &str, now_ms: u64) -> Option<Now> {
        let mut state = self.state();
        let messages = match state.feed.as_mut().map(|feed| feed.drain(MAX_DRAIN)) {
            Some(Ok(messages)) => messages,
            // The connection is gone (or never opened); a later submit or poll opens another.
            Some(Err(_)) => {
                state.feed = None;
                state.retry_at = now_ms.saturating_add(RETRY_MS);
                Vec::new()
            }
            None => Vec::new(),
        };
        for message in messages {
            match message {
                Message::Text(message) => {
                    // Unknown or malformed messages are skipped.
                    let Ok(event) = comfy::parse_text(&message) else { continue };
                    for tracked in state.tracked.iter_mut() {
                        // A tracker over its limits stops counting; the run still finishes by polling.
                        let _ = tracked.progress.apply(&event);
                    }
                }
                Message::Binary(message) => state.note_picture(&message),
            }
        }
        let tracked = state.tracked.iter_mut().find(|t| t.prompt_id == prompt_id)?;
        let picture = tracked.picture.take();
        let progress = &tracked.progress;
        let node = progress.current_node().map(|id| tracked.labels.get(id).cloned().unwrap_or_else(|| id.chars().take(MAX_LABEL_CHARS).collect()));
        progress.started().then(|| Now { fraction: progress.fraction(), node, picture })
    }

    #[cfg(test)]
    pub(crate) fn is_open(&self) -> bool {
        self.state().feed.is_some()
    }

    /// True while some prompt is tracked, so a lost socket is worth opening again.
    pub(crate) fn wanted(&self) -> bool {
        !self.state().tracked.is_empty()
    }
}

/// Sockets over TCP, with TLS for `wss://`, opened on a short-lived thread so the run's task never
/// blocks. A server whose certificate isn't trusted gets no socket, and so no header: its runs
/// report progress by polling, if its HTTPS works at all.
#[cfg(not(target_arch = "wasm32"))]
pub mod native {
    use super::{Feed, Feeds, MAX_PICTURE_BYTES};
    use crate::provider::BoxFuture;
    use crate::tls::{self, Secure, Stream};
    use crate::{ErrorKind, ProviderError};
    use std::io::ErrorKind as IoKind;
    use std::net::{TcpStream, ToSocketAddrs};
    use std::sync::mpsc::{self, Receiver, TryRecvError};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;
    use tungstenite::client::IntoClientRequest;
    use tungstenite::http::{HeaderName, HeaderValue};
    use tungstenite::protocol::WebSocketConfig;
    use tungstenite::{Message, WebSocket};

    use nodecraft_comfy::FEATURE_FLAGS;

    const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
    /// Longest a submit or poll waits for the socket; a slower one is used once it is open.
    const OPEN_WAIT: Duration = Duration::from_secs(1);
    /// Previews are the largest messages a server sends; ones over [`MAX_PICTURE_BYTES`] are read
    /// and dropped.
    const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
    /// Progress messages are small; a larger text message is dropped.
    const MAX_TEXT_BYTES: usize = 1024 * 1024;
    /// Most bytes one drain reads, previews included, so a busy server can't hold a poll.
    const MAX_DRAIN_BYTES: usize = 4 * 1024 * 1024;

    #[derive(Debug, Default, Clone, Copy)]
    pub struct NativeFeeds {
        /// Asks servers for preview pictures: only for a host that shows them.
        pub pictures: bool,
    }

    type Opened = Result<WebSocket<Stream>, ProviderError>;

    enum NativeFeed {
        Opening(Receiver<Opened>),
        Open(Box<WebSocket<Stream>>),
    }

    /// A socket, and whether its pictures are kept.
    struct Socket {
        feed: NativeFeed,
        pictures: bool,
    }

    fn failed(why: &str) -> ProviderError {
        ProviderError::new(ErrorKind::Network, format!("the ComfyUI progress socket {why}"))
    }

    impl Feeds for NativeFeeds {
        fn pictures(&self) -> bool {
            self.pictures
        }

        fn open(&self, url: String, headers: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Feed>, ProviderError>> {
            let (result_tx, result_rx) = mpsc::channel();
            let (ready_tx, ready_rx) = futures::channel::oneshot::channel::<()>();
            // Whichever comes first, the socket or the deadline, wakes the caller.
            let ready = Arc::new(Mutex::new(Some(ready_tx)));
            let wake = |ready: &Mutex<Option<futures::channel::oneshot::Sender<()>>>| {
                if let Some(tx) = ready.lock().unwrap_or_else(PoisonError::into_inner).take() {
                    let _ = tx.send(());
                }
            };
            let on_open = ready.clone();
            let pictures = self.pictures;
            let opener = std::thread::Builder::new().name("comfy-progress".into()).spawn(move || {
                let _ = result_tx.send(connect(&url, &headers, pictures, tls::SHIPPED, None));
                wake(&on_open);
            });
            // If the timer can't start, the opener's bounded timeouts still wake the caller.
            let _ = std::thread::Builder::new().name("comfy-progress-wait".into()).spawn(move || {
                std::thread::sleep(OPEN_WAIT);
                wake(&ready);
            });
            Box::pin(async move {
                opener.map_err(|_| failed("couldn't be started"))?;
                let _ = ready_rx.await;
                let mut feed = NativeFeed::Opening(result_rx);
                feed.settle()?;
                Ok(Box::new(Socket { feed, pictures }) as Box<dyn Feed>)
            })
        }
    }

    impl NativeFeed {
        /// Takes the socket if it has opened; an error if it couldn't be.
        fn settle(&mut self) -> Result<(), ProviderError> {
            if let NativeFeed::Opening(rx) = self {
                match rx.try_recv() {
                    Ok(Ok(socket)) => *self = NativeFeed::Open(Box::new(socket)),
                    Ok(Err(e)) => return Err(e),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => return Err(failed("couldn't be opened")),
                }
            }
            Ok(())
        }
    }

    /// Opens `url`; `pictures` tells the server this client reads pictures that name their prompt.
    /// `secure` is the TLS for `wss://`, and `root` one more certificate to trust, for tests.
    fn connect(url: &str, headers: &[(String, String)], pictures: bool, secure: Secure, root: Option<&[u8]>) -> Opened {
        let mut request = url.into_client_request().map_err(|_| failed("address isn't usable"))?;
        let over_tls = match request.uri().scheme_str() {
            Some("ws") => false,
            Some("wss") => true,
            _ => return Err(failed("address isn't usable")),
        };
        for (name, value) in headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| failed("header name isn't valid"))?;
            let value = HeaderValue::from_str(value).map_err(|_| failed("header value isn't valid"))?;
            request.headers_mut().insert(name, value);
        }
        let host = request.uri().host().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_owned();
        let port = request.uri().port_u16().unwrap_or(if over_tls { 443 } else { 80 });
        let addresses = (host.as_str(), port).to_socket_addrs().map_err(|_| failed("host can't be found"))?;
        let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE_BYTES)).max_frame_size(Some(MAX_MESSAGE_BYTES));
        for address in addresses {
            let Ok(stream) = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) else { continue };
            let _ = stream.set_nodelay(true);
            // The handshake is blocking; the timeouts bound it (and are moot once nonblocking).
            if stream.set_read_timeout(Some(CONNECT_TIMEOUT)).is_err() || stream.set_write_timeout(Some(CONNECT_TIMEOUT)).is_err() {
                continue;
            }
            // Nothing is sent before the server has proved who it is, the token least of all.
            let stream = if over_tls { secure(&host, stream, root).map(Stream::Tls) } else { Some(Stream::Plain(stream)) };
            let Some(stream) = stream else { continue };
            if let Ok((mut socket, _)) = tungstenite::client::client_with_config(request.clone(), stream, Some(config)) {
                // Read by servers that know it, as the first message; older ones ignore it.
                if pictures {
                    socket.send(Message::text(FEATURE_FLAGS)).map_err(|_| failed("was lost"))?;
                }
                socket.get_ref().tcp().set_nonblocking(true).map_err(|_| failed("couldn't be set up"))?;
                return Ok(socket);
            }
        }
        Err(failed("couldn't be opened"))
    }

    /// [`Feeds::open`] at once, with this TLS and trusting `root` too.
    #[cfg(test)]
    pub(super) fn open_with(secure: Secure, url: &str, headers: &[(String, String)], root: Option<&[u8]>) -> Result<Box<dyn Feed>, ProviderError> {
        connect(url, headers, false, secure, root).map(|socket| Box::new(Socket { feed: NativeFeed::Open(Box::new(socket)), pictures: false }) as Box<dyn Feed>)
    }

    impl Feed for Socket {
        fn drain(&mut self, max: usize) -> Result<Vec<super::Message>, ProviderError> {
            self.feed.settle()?;
            let NativeFeed::Open(socket) = &mut self.feed else { return Ok(Vec::new()) };
            let mut messages = Vec::new();
            let mut bytes = 0usize;
            while messages.len() < max && bytes < MAX_DRAIN_BYTES {
                match socket.read() {
                    Ok(Message::Text(text)) => {
                        bytes = bytes.saturating_add(text.len());
                        if text.len() <= MAX_TEXT_BYTES {
                            messages.push(super::Message::Text(text.as_str().to_owned()));
                        }
                    }
                    Ok(Message::Binary(data)) => {
                        bytes = bytes.saturating_add(data.len());
                        if self.pictures && data.len() <= MAX_PICTURE_BYTES {
                            messages.push(super::Message::Binary(data.to_vec()));
                        }
                    }
                    Ok(Message::Close(_)) => return Err(failed("was closed")),
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), IoKind::WouldBlock | IoKind::TimedOut) => break,
                    Err(_) => return Err(failed("was lost")),
                }
            }
            Ok(messages)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use crate::tls;
    use futures::executor::block_on;

    /// A socket that hands out scripted messages; `None` in the script loses the connection.
    pub(crate) struct Scripted {
        pub(crate) messages: Arc<Mutex<VecDeque<Option<Message>>>>,
        pub(crate) opens: Arc<Mutex<u32>>,
        pub(crate) refuse: bool,
        pub(crate) pictures: bool,
    }

    struct ScriptedFeed(Arc<Mutex<VecDeque<Option<Message>>>>);

    impl Feed for ScriptedFeed {
        fn drain(&mut self, max: usize) -> Result<Vec<Message>, ProviderError> {
            let mut queue = self.0.lock().unwrap();
            let mut out = Vec::new();
            while out.len() < max {
                match queue.pop_front() {
                    Some(Some(message)) => out.push(message),
                    Some(None) => return Err(ProviderError::new(crate::ErrorKind::Network, "lost")),
                    None => break,
                }
            }
            Ok(out)
        }
    }

    impl Feeds for Scripted {
        fn open(&self, _url: String, _headers: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Feed>, ProviderError>> {
            *self.opens.lock().unwrap() += 1;
            let result: Result<Box<dyn Feed>, ProviderError> =
                if self.refuse { Err(ProviderError::new(crate::ErrorKind::Network, "refused")) } else { Ok(Box::new(ScriptedFeed(self.messages.clone()))) };
            Box::pin(async move { result })
        }

        fn pictures(&self) -> bool {
            self.pictures
        }
    }

    pub(crate) fn text(s: &str) -> Option<Message> {
        Some(Message::Text(s.to_owned()))
    }

    /// A real picture `side` pixels across, in `format`.
    fn image_file(side: u32, format: image::ImageFormat) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(side, side, image::Rgb([200, 30, 30]))).write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    /// The JPEG a sampler would send, `side` pixels across.
    pub(crate) fn jpeg(side: u32) -> Vec<u8> {
        image_file(side, image::ImageFormat::Jpeg)
    }

    /// `bytes` framed as a newer server does: with the prompt and node they are of.
    pub(crate) fn named_picture(prompt_id: &str, bytes: &[u8]) -> Option<Message> {
        let meta = serde_json::json!({"prompt_id": prompt_id, "node_id": "1", "image_type": "image/jpeg"}).to_string();
        let mut out = 4u32.to_be_bytes().to_vec();
        out.extend(u32::try_from(meta.len()).unwrap().to_be_bytes());
        out.extend(meta.as_bytes());
        out.extend(bytes);
        Some(Message::Binary(out))
    }

    /// `bytes` framed as an older server does: only the format and the picture.
    fn plain_picture(bytes: &[u8]) -> Option<Message> {
        let mut out = 1u32.to_be_bytes().to_vec();
        out.extend(1u32.to_be_bytes());
        out.extend(bytes);
        Some(Message::Binary(out))
    }

    fn shown(now: Option<Now>) -> Option<Vec<u8>> {
        match now?.picture? {
            Output::Bytes { bytes, .. } => Some(bytes.to_vec()),
            other => panic!("{other:?}"),
        }
    }

    const START_P1: &str = r#"{"type":"execution_start","data":{"prompt_id":"p1"}}"#;
    const START_P2: &str = r#"{"type":"execution_start","data":{"prompt_id":"p2"}}"#;
    const END_P1: &str = r#"{"type":"execution_success","data":{"prompt_id":"p1"}}"#;

    #[test]
    fn the_newest_picture_goes_to_its_own_prompt_once() {
        let messages = Arc::new(Mutex::new(VecDeque::new()));
        let live = Live::new(Arc::new(Scripted { messages: messages.clone(), opens: Arc::default(), refuse: false, pictures: true }));
        block_on(live.connect("ws://h/ws".into(), vec![], 0));
        live.track("p1", &workflow(&["1"]), true);
        live.track("p2", &workflow(&["1"]), true);
        live.track("quiet", &workflow(&["1"]), false);
        messages.lock().unwrap().extend([
            text(START_P1),
            named_picture("p1", &jpeg(8)),
            named_picture("p1", &jpeg(16)),
            named_picture("someone else's", &jpeg(24)),
            named_picture("quiet", &jpeg(32)),
            text(START_P2),
            named_picture("p2", &jpeg(40)),
        ]);
        assert_eq!(shown(live.progress("p1", 0)), Some(jpeg(16)), "the newest of its own");
        assert_eq!(shown(live.progress("p1", 0)), None, "handed out once");
        assert_eq!(shown(live.progress("p2", 0)), Some(jpeg(40)));
        assert!(live.state().tracked.iter().all(|t| t.picture.is_none()), "a run that shows none keeps none");
    }

    #[test]
    fn a_picture_without_a_prompt_is_the_running_ones_or_nobodys() {
        let messages = Arc::new(Mutex::new(VecDeque::new()));
        let live = Live::new(Arc::new(Scripted { messages: messages.clone(), opens: Arc::default(), refuse: false, pictures: true }));
        block_on(live.connect("ws://h/ws".into(), vec![], 0));
        live.track("p1", &workflow(&["1"]), true);
        live.track("p2", &workflow(&["1"]), true);
        messages.lock().unwrap().extend([plain_picture(&jpeg(8)), text(START_P1)]);
        assert_eq!(shown(live.progress("p1", 0)), None, "nothing was running when it came");
        messages.lock().unwrap().extend([plain_picture(&jpeg(16))]);
        assert_eq!(shown(live.progress("p1", 0)), Some(jpeg(16)));
        // One that ended before the next picture came can't be what it shows.
        messages.lock().unwrap().extend([text(END_P1), text(START_P2), plain_picture(&jpeg(24))]);
        assert_eq!(shown(live.progress("p1", 0)), None);
        assert_eq!(shown(live.progress("p2", 0)), Some(jpeg(24)));
        // Two that both seem to be running: showing a picture on the wrong card is worse than none.
        messages.lock().unwrap().extend([plain_picture(&jpeg(32))]);
        live.track("p3", &workflow(&["1"]), true);
        messages.lock().unwrap().push_front(text(r#"{"type":"execution_start","data":{"prompt_id":"p3"}}"#));
        assert_eq!(shown(live.progress("p2", 0)), None);
        assert_eq!(shown(live.progress("p3", 0)), None);
    }

    #[test]
    fn what_isnt_a_small_picture_is_never_shown() {
        let png = image_file(8, image::ImageFormat::Png);
        // A real header that claims a huge picture in a tiny file.
        let mut huge = png.clone();
        huge.splice(16..24, [0, 0, 0x40, 0, 0, 0, 0x40, 0]);
        let mut heavy = jpeg(8);
        heavy.resize(MAX_PICTURE_BYTES + 1, 0);
        let messages = Arc::new(Mutex::new(VecDeque::new()));
        let live = Live::new(Arc::new(Scripted { messages: messages.clone(), opens: Arc::default(), refuse: false, pictures: true }));
        block_on(live.connect("ws://h/ws".into(), vec![], 0));
        live.track("p1", &workflow(&["1"]), true);
        messages.lock().unwrap().extend([text(START_P1)]);
        for bad in [&b"<html>no</html>"[..], b"", b"\xff\xd8\xff\xe0", &huge, &heavy, b"RIFF\x04\0\0\0WAVEfmt "] {
            messages.lock().unwrap().extend([named_picture("p1", bad)]);
            assert_eq!(shown(live.progress("p1", 0)), None, "{:?}", bad.get(..16));
        }
        // Frames cut anywhere, and lengths that lie.
        let Some(Message::Binary(frame)) = named_picture("p1", &png) else { panic!("a picture is a binary message") };
        messages.lock().unwrap().extend((0..frame.len().min(64)).map(|n| Some(Message::Binary(frame[..n].to_vec()))));
        messages.lock().unwrap().extend([Some(Message::Binary([4u32.to_be_bytes(), u32::MAX.to_be_bytes()].concat()))]);
        assert_eq!(shown(live.progress("p1", 0)), None);
        messages.lock().unwrap().extend([Some(Message::Binary(frame))]);
        assert_eq!(shown(live.progress("p1", 0)), Some(png), "a PNG is fine whatever the server called it");
    }

    /// Opens that never finish, to drop a connect midway.
    struct Hanging(Arc<Mutex<u32>>);

    impl Feeds for Hanging {
        fn open(&self, _url: String, _headers: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Feed>, ProviderError>> {
            *self.0.lock().unwrap() += 1;
            Box::pin(futures::future::pending())
        }
    }

    fn workflow(ids: &[&str]) -> ApiWorkflow {
        let nodes: serde_json::Map<String, serde_json::Value> =
            ids.iter().map(|id| ((*id).to_owned(), serde_json::json!({"class_type": "KSampler", "inputs": {}}))).collect();
        ApiWorkflow::parse(serde_json::Value::Object(nodes).to_string().as_bytes(), None).unwrap()
    }

    #[test]
    fn progress_follows_the_prompts_events() {
        let messages = Arc::new(Mutex::new(VecDeque::new()));
        let feeds = Scripted { messages: messages.clone(), opens: Arc::default(), refuse: false, pictures: false };
        let opens = feeds.opens.clone();
        let live = Live::new(Arc::new(feeds));
        block_on(live.connect("ws://h/ws".into(), vec![], 0));
        block_on(live.connect("ws://h/ws".into(), vec![], 0));
        assert_eq!(*opens.lock().unwrap(), 1, "an open socket is reused");
        live.track("p1", &workflow(&["1", "2"]), false);
        assert_eq!(live.progress("p1", 0), None, "not started yet");
        messages.lock().unwrap().extend([
            text(r#"{"type":"execution_start","data":{"prompt_id":"p1"}}"#),
            text(r#"{"type":"executing","data":{"node":"1","prompt_id":"p1"}}"#),
            text(r#"{"type":"executing","data":{"node":"2","prompt_id":"p1"}}"#),
            text(r#"{"type":"progress","data":{"value":5,"max":10,"node":"2","prompt_id":"p1"}}"#),
            text("not json"),
            text(r#"{"type":"executing","data":{"node":"9","prompt_id":"other"}}"#),
        ]);
        let Now { fraction, node, picture } = live.progress("p1", 0).unwrap();
        assert_eq!(picture, None);
        assert!((fraction - 0.75).abs() < 1e-6, "{fraction}");
        assert_eq!(node.as_deref(), Some("KSampler"));
        assert_eq!(live.progress("unknown", 0), None);
        live.forget("p1");
        assert!(!live.wanted());
        assert!(live.state().feed.is_none(), "the socket closes with the last prompt");
        block_on(live.connect("ws://h/ws".into(), vec![], 0));
        assert_eq!(*opens.lock().unwrap(), 2, "and opens again for the next");
    }

    #[test]
    fn a_lost_socket_is_reopened_after_a_pause() {
        let messages = Arc::new(Mutex::new(VecDeque::from([None])));
        let feeds = Scripted { messages: messages.clone(), opens: Arc::default(), refuse: false, pictures: false };
        let opens = feeds.opens.clone();
        let live = Live::new(Arc::new(feeds));
        block_on(live.connect("ws://h/ws".into(), vec![], 0));
        live.track("p1", &workflow(&["1"]), false);
        assert_eq!(live.progress("p1", 5), None);
        assert!(live.state().feed.is_none(), "a lost socket is dropped");
        block_on(live.connect("ws://h/ws".into(), vec![], 6));
        assert_eq!(*opens.lock().unwrap(), 1, "not reopened at once");
        block_on(live.connect("ws://h/ws".into(), vec![], 5 + RETRY_MS));
        assert_eq!(*opens.lock().unwrap(), 2);
        messages.lock().unwrap().extend([text(r#"{"type":"execution_start","data":{"prompt_id":"p1"}}"#)]);
        assert_eq!(live.progress("p1", 5 + RETRY_MS).map(|now| now.fraction), Some(0.0));
    }

    #[test]
    fn a_connect_dropped_midway_lets_the_next_one_open() {
        let opens = Arc::new(Mutex::new(0));
        let live = Live::new(Arc::new(Hanging(opens.clone())));
        {
            let mut connecting = Box::pin(live.connect("ws://h/ws".into(), vec![], 0));
            let waker = futures::task::noop_waker();
            let mut cx = std::task::Context::from_waker(&waker);
            assert!(connecting.as_mut().poll(&mut cx).is_pending());
        }
        let mut connecting = Box::pin(live.connect("ws://h/ws".into(), vec![], 0));
        let waker = futures::task::noop_waker();
        let mut cx = std::task::Context::from_waker(&waker);
        assert!(connecting.as_mut().poll(&mut cx).is_pending());
        assert_eq!(*opens.lock().unwrap(), 2, "the dropped open didn't block the next");
    }

    #[test]
    fn a_refused_socket_is_retried_later_and_tracking_is_bounded() {
        let feeds = Scripted { messages: Arc::default(), opens: Arc::default(), refuse: true, pictures: false };
        let opens = feeds.opens.clone();
        let live = Live::new(Arc::new(feeds));
        block_on(live.connect("ws://h/ws".into(), vec![], 1_000));
        block_on(live.connect("ws://h/ws".into(), vec![], 1_000 + RETRY_MS - 1));
        assert_eq!(*opens.lock().unwrap(), 1, "not retried at once");
        block_on(live.connect("ws://h/ws".into(), vec![], 1_000 + RETRY_MS));
        assert_eq!(*opens.lock().unwrap(), 2);
        for i in 0..MAX_TRACKED + 5 {
            live.track(&format!("p{i}"), &workflow(&["1"]), false);
        }
        assert_eq!(live.state().tracked.len(), MAX_TRACKED);
        assert!(live.state().tracked.iter().all(|t| t.prompt_id != "p0"), "the oldest is forgotten");
    }

    /// What `feed` delivers within a second, up to `count` messages.
    #[cfg(not(target_arch = "wasm32"))]
    fn read(feed: &mut dyn Feed, count: usize) -> Vec<Message> {
        let mut got = Vec::new();
        for _ in 0..100 {
            got.extend(feed.drain(10).unwrap());
            if got.len() >= count {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        got
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_native_socket_reads_a_real_server() {
        use std::net::TcpListener;
        const STATUS: &str = r#"{"type":"status","data":{}}"#;
        for pictures in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("ws://{}/ws?clientId=c", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                // Only a client that shows pictures says it can read ones that name their prompt.
                let said = pictures.then(|| socket.read().unwrap().into_text().unwrap().as_str().to_owned());
                socket.send(tungstenite::Message::binary(vec![0u8; MAX_PICTURE_BYTES + 1])).unwrap();
                socket.send(tungstenite::Message::binary(vec![7u8; 4096])).unwrap();
                socket.send(tungstenite::Message::text(STATUS)).unwrap();
                socket.flush().unwrap();
                std::thread::sleep(std::time::Duration::from_millis(200));
                said
            });
            let mut feed = block_on(native::NativeFeeds { pictures }.open(url, vec![("x-api-key".into(), "k".into())])).unwrap();
            let status = Message::Text(STATUS.to_owned());
            let expected = if pictures { vec![Message::Binary(vec![7u8; 4096]), status] } else { vec![status] };
            assert_eq!(read(feed.as_mut(), expected.len()), expected, "pictures: {pictures}");
            let said = server.join().unwrap();
            assert_eq!(said.is_some(), pictures);
            if let Some(said) = said {
                let said: serde_json::Value = serde_json::from_str(&said).unwrap();
                assert_eq!(said, serde_json::json!({"type": "feature_flags", "data": {"supports_preview_metadata": true}}));
            }
        }
    }

    /// A server whose HTTPS doesn't work, or that isn't there, refuses the socket; the run then
    /// polls.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_secure_address_that_isnt_secure_opens_nothing() {
        for (_, stack) in stacks() {
            refuses_what_isnt_secure(stack);
        }
    }

    /// The TLS each platform's builds ship with, tried on this one: its own, and rustls.
    #[cfg(not(target_arch = "wasm32"))]
    fn stacks() -> [(&'static str, tls::Secure); 2] {
        [("shipped", tls::SHIPPED), ("rustls", tls::with_rustls::connect)]
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn refuses_what_isnt_secure(stack: tls::Secure) {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("wss://{}/ws?clientId=c", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut got = vec![0u8; 4096];
            let read = stream.read(&mut got).unwrap_or(0);
            got.truncate(read);
            // Not TLS: what a plain server would say.
            let _ = std::io::Write::write_all(&mut stream, b"HTTP/1.1 400 Bad Request\r\n\r\n");
            got
        });
        assert!(native::open_with(stack, &url, &[("authorization".into(), "Bearer fixture-secret".into())], None).is_err());
        let got = server.join().unwrap();
        assert!(!got.windows(14).any(|w| w == b"fixture-secret"), "the token isn't sent before the connection is secure");
        assert!(native::open_with(stack, "wss://127.0.0.1:1/ws", &[], None).is_err());
        assert!(native::open_with(stack, "https://127.0.0.1:1/ws", &[], None).is_err());
    }

    /// `wss://` with a certificate made for the test, on a TLS server from the `openssl` command
    /// (its other end is this test, over pipes): the socket opens only when the certificate is
    /// trusted and names the host, and then the token and the messages go through it. Without
    /// `openssl` the test says so and passes.
    #[cfg(unix)]
    #[test]
    fn a_secure_socket_reads_a_server_whose_certificate_is_trusted() {
        use std::io::{Read, Write};
        use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

        struct Pipes(ChildStdout, ChildStdin);
        impl Read for Pipes {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(buf)
            }
        }
        impl Write for Pipes {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.1.write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.1.flush()
            }
        }
        /// Stops the server when the test ends, however it ends.
        struct Stop(Child);
        impl Drop for Stop {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let openssl = |args: &str| {
            Command::new("openssl").args(args.split(' ')).current_dir(dir.path()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success())
        };
        std::fs::write(dir.path().join("leaf.ext"), "basicConstraints=critical,CA:FALSE\nsubjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n").unwrap();
        for step in [
            "req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 2 -subj /CN=NodeCraft-test-CA",
            "x509 -in ca.pem -outform der -out ca.der",
            "req -newkey rsa:2048 -nodes -keyout leaf.key -out leaf.csr -subj /CN=localhost",
            "x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out leaf.pem -days 2 -extfile leaf.ext",
        ] {
            match openssl(step) {
                Ok(made) => assert!(made, "{step}"),
                Err(_) => return eprintln!("skipped: no openssl to make a test certificate"),
            }
        }
        let root = std::fs::read(dir.path().join("ca.der")).unwrap();
        let serve = || {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let child = Command::new("openssl")
                .args(["s_server", "-quiet", "-accept", &port.to_string(), "-cert", "leaf.pem", "-key", "leaf.key"])
                .current_dir(dir.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            (port, Stop(child))
        };
        // Until the server listens, a connection is refused.
        let open = |stack: tls::Secure, url: &str, root: Option<&[u8]>| {
            let headers = [("authorization".to_owned(), "Bearer fixture-token".to_owned())];
            let mut last = native::open_with(stack, url, &headers, root);
            for _ in 0..20 {
                if last.is_ok() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
                last = native::open_with(stack, url, &headers, root);
            }
            last
        };

        for (name, stack) in stacks() {
            let (port, mut server) = serve();
            let mut pipes = Pipes(server.0.stdout.take().unwrap(), server.0.stdin.take().unwrap());
            assert!(open(stack, &format!("wss://localhost:{port}/ws"), None).is_err(), "{name}: nobody vouches for this certificate");
            assert!(open(stack, &format!("wss://127.0.0.1:{port}/ws"), Some(&root)).is_err(), "{name}: it is for another host");
            let answering = std::thread::spawn(move || {
                let mut token = None;
                #[allow(clippy::result_large_err)] // tungstenite's own error type.
                let mut socket = tungstenite::accept_hdr(&mut pipes, |request: &tungstenite::handshake::server::Request, response| {
                    token = request.headers().get("authorization").map(|v| v.to_str().unwrap().to_owned());
                    Ok(response)
                })
                .unwrap();
                socket.send(tungstenite::Message::text("first")).unwrap();
                socket.send(tungstenite::Message::text("x".repeat(200_000))).unwrap();
                socket.flush().unwrap();
                std::thread::sleep(std::time::Duration::from_millis(500));
                token
            });
            let mut feed = open(stack, &format!("wss://localhost:{port}/ws"), Some(&root)).unwrap();
            assert_eq!(read(feed.as_mut(), 2), [Message::Text("first".into()), Message::Text("x".repeat(200_000))]);
            assert_eq!(feed.drain(10).unwrap(), [], "{name}: a quiet socket doesn't hold the caller up");
            assert_eq!(answering.join().unwrap().as_deref(), Some("Bearer fixture-token"));
            drop(server);
            let lost = (0..100).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                feed.drain(10).is_err()
            });
            assert!(lost, "{name}: a server that went away is noticed");
        }
    }
}
