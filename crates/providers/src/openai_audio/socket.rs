//! The WebSocket OpenAI's Realtime API speaks over. [`Sockets`] opens connections; tests script
//! them, and [`native`] is the desktop and CLI one. A browser can't send the key's header on a
//! WebSocket, so the web build has none and the adapter refuses before anything is bought.
use crate::{BoxFuture, ProviderError};

/// An open connection, used one call at a time.
pub trait Socket: Send {
    /// Sends one text message.
    fn send(&mut self, text: String) -> BoxFuture<'_, Result<(), ProviderError>>;
    /// The next text message; an error once the connection is gone or stalls.
    fn receive(&mut self) -> BoxFuture<'_, Result<String, ProviderError>>;
}

/// Opens connections. An error means the server never accepted the connection.
pub trait Sockets: Send + Sync {
    /// `headers` carry the key: never log them or repeat them in an error.
    fn open(&self, url: String, headers: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Socket>, ProviderError>>;
}

/// Longest message read: a delta holds a few seconds of audio at most.
#[cfg(not(target_arch = "wasm32"))]
const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;

#[cfg(not(target_arch = "wasm32"))]
pub mod native {
    use super::{MAX_MESSAGE_BYTES, Socket, Sockets};
    use crate::{BoxFuture, ErrorKind, ProviderError};
    use futures::channel::oneshot;
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpStream, ToSocketAddrs};
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use tungstenite::client::IntoClientRequest;
    use tungstenite::handshake::HandshakeError;
    use tungstenite::handshake::client::Request;
    use tungstenite::http::{HeaderName, HeaderValue};
    use tungstenite::protocol::WebSocketConfig;
    use tungstenite::{Message, WebSocket};

    /// Most of a refused handshake's reply that is read for its reason.
    const MAX_REFUSAL_BYTES: usize = 64 * 1024;
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
    /// Longest silence between messages.
    const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
    /// Longest a whole session lasts: as long as OpenAI keeps one open. The longest readings are
    /// over an hour of sound, and OpenAI doesn't say how fast it sends them.
    const SESSION: Duration = Duration::from_secs(60 * 60);

    /// TLS sockets checked against the system's certificates. Each runs on its own thread, so a
    /// slow server never blocks the run's task.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct NativeSockets;

    enum Ask {
        Send(String, oneshot::Sender<Result<(), ProviderError>>),
        Receive(oneshot::Sender<Result<String, ProviderError>>),
    }

    struct NativeSocket {
        asks: mpsc::Sender<Ask>,
        /// The same connection, closed when the socket is dropped so its thread stops waiting.
        tcp: TcpStream,
    }

    impl Drop for NativeSocket {
        fn drop(&mut self) {
            let _ = self.tcp.shutdown(Shutdown::Both);
        }
    }

    fn failed(kind: ErrorKind, why: &str) -> ProviderError {
        ProviderError::new(kind, format!("The connection to OpenAI {why}"))
    }

    fn lost() -> ProviderError {
        failed(ErrorKind::Network, "was lost")
    }

    impl Sockets for NativeSockets {
        fn open(&self, url: String, headers: Vec<(String, String)>) -> BoxFuture<'static, Result<Box<dyn Socket>, ProviderError>> {
            start(move || connect(&url, &headers))
        }
    }

    type Opened<S> = Result<(WebSocket<S>, TcpStream), ProviderError>;

    /// Connects and then serves the socket on a thread of its own.
    fn start<S: Read + Write + 'static>(connect: impl FnOnce() -> Opened<S> + Send + 'static) -> BoxFuture<'static, Result<Box<dyn Socket>, ProviderError>> {
        let (opened_tx, opened_rx) = oneshot::channel();
        let (asks_tx, asks_rx) = mpsc::channel();
        let thread = std::thread::Builder::new().name("openai-realtime".into()).spawn(move || match connect() {
            Ok((socket, tcp)) => {
                if opened_tx.send(Ok(tcp)).is_ok() {
                    serve(socket, &asks_rx);
                }
            }
            Err(error) => {
                let _ = opened_tx.send(Err(error));
            }
        });
        Box::pin(async move {
            thread.map_err(|_| failed(ErrorKind::Network, "couldn't be started"))?;
            let tcp = opened_rx.await.map_err(|_| lost())??;
            Ok(Box::new(NativeSocket { asks: asks_tx, tcp }) as Box<dyn Socket>)
        })
    }

    impl Socket for NativeSocket {
        fn send(&mut self, text: String) -> BoxFuture<'_, Result<(), ProviderError>> {
            let (tx, rx) = oneshot::channel();
            let asked = self.asks.send(Ask::Send(text, tx));
            Box::pin(async move {
                asked.map_err(|_| lost())?;
                rx.await.map_err(|_| lost())?
            })
        }
        fn receive(&mut self) -> BoxFuture<'_, Result<String, ProviderError>> {
            let (tx, rx) = oneshot::channel();
            let asked = self.asks.send(Ask::Receive(tx));
            Box::pin(async move {
                asked.map_err(|_| lost())?;
                rx.await.map_err(|_| lost())?
            })
        }
    }

    /// Answers the socket's asks until it is dropped or its time is up.
    fn serve<S: Read + Write>(mut socket: WebSocket<S>, asks: &mpsc::Receiver<Ask>) {
        let started = Instant::now();
        while let Ok(ask) = asks.recv_timeout(SESSION.saturating_sub(started.elapsed())) {
            match ask {
                Ask::Send(text, reply) => {
                    let _ = reply.send(socket.send(Message::text(text)).map_err(|_| lost()));
                }
                Ask::Receive(reply) => {
                    let _ = reply.send(read(&mut socket, started));
                }
            }
        }
    }

    fn read<S: Read + Write>(socket: &mut WebSocket<S>, started: Instant) -> Result<String, ProviderError> {
        loop {
            if started.elapsed() >= SESSION {
                return Err(failed(ErrorKind::Timeout, "took longer than an hour"));
            }
            match socket.read() {
                Ok(Message::Text(text)) => return Ok(text.as_str().to_owned()),
                Ok(Message::Close(_)) => return Err(failed(ErrorKind::Network, "was closed")),
                // Pings are answered by the client itself; the API sends no binary messages.
                Ok(_) => {}
                Err(tungstenite::Error::Io(error)) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    return Err(failed(ErrorKind::Timeout, "went quiet for a minute"));
                }
                Err(_) => return Err(lost()),
            }
        }
    }

    fn connect(url: &str, headers: &[(String, String)]) -> Opened<Kept<tls::Stream>> {
        let unusable = || failed(ErrorKind::UnsupportedInput, "couldn't be set up");
        let mut request = url.into_client_request().map_err(|_| unusable())?;
        if request.uri().scheme_str() != Some("wss") {
            return Err(unusable());
        }
        for (name, value) in headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| unusable())?;
            let mut value = HeaderValue::from_str(value).map_err(|_| failed(ErrorKind::Auth, "can't use this API key; check it in Settings"))?;
            value.set_sensitive(true);
            request.headers_mut().insert(name, value);
        }
        let host = request.uri().host().unwrap_or_default().to_owned();
        let port = request.uri().port_u16().unwrap_or(443);
        let addresses = (host.as_str(), port).to_socket_addrs().map_err(|_| failed(ErrorKind::Network, "couldn't be made: its address wasn't found"))?;
        let tcp = addresses
            .into_iter()
            .find_map(|address| TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).ok())
            .ok_or_else(|| failed(ErrorKind::Network, "couldn't be made"))?;
        let _ = tcp.set_nodelay(true);
        tcp.set_read_timeout(Some(IDLE_TIMEOUT)).and_then(|()| tcp.set_write_timeout(Some(IDLE_TIMEOUT))).map_err(|_| unusable())?;
        let closer = tcp.try_clone().map_err(|_| unusable())?;
        let stream = tls::connect(&host, tcp).ok_or_else(|| failed(ErrorKind::Network, "isn't secure or was refused"))?;
        Ok((shake(request, stream)?, closer))
    }

    /// A stream that can still be read after the WebSocket client gave up on it.
    struct Kept<S>(Rc<RefCell<S>>);

    impl<S: Read> Read for Kept<S> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.0.try_borrow_mut().map_err(std::io::Error::other)?.read(buffer)
        }
    }

    impl<S: Write> Write for Kept<S> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.try_borrow_mut().map_err(std::io::Error::other)?.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.try_borrow_mut().map_err(std::io::Error::other)?.flush()
        }
    }

    /// Reads the rest of a refusal's `length` bytes: the WebSocket client only hands on what came
    /// together with its headers, and the reason decides whether trying again can help.
    fn read_rest(stream: &mut impl Read, body: &mut Vec<u8>, length: usize) {
        let started = Instant::now();
        let mut chunk = [0u8; 4096];
        while body.len() < length.min(MAX_REFUSAL_BYTES) && started.elapsed() < CONNECT_TIMEOUT {
            match stream.read(&mut chunk) {
                Ok(read) if read > 0 => body.extend_from_slice(chunk.get(..read).unwrap_or_default()),
                _ => return,
            }
        }
    }

    /// The WebSocket handshake; a server that refuses it says why in an HTTP reply.
    fn shake<S: Read + Write>(request: Request, stream: S) -> Result<WebSocket<Kept<S>>, ProviderError> {
        let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE_BYTES)).max_frame_size(Some(MAX_MESSAGE_BYTES));
        let stream = Rc::new(RefCell::new(stream));
        match tungstenite::client::client_with_config(request, Kept(Rc::clone(&stream)), Some(config)) {
            Ok((socket, _)) => Ok(socket),
            Err(HandshakeError::Failure(tungstenite::Error::Http(reply))) => {
                let mut body = reply.body().clone().unwrap_or_default();
                let length = reply.headers().get("content-length").and_then(|length| length.to_str().ok()?.trim().parse().ok());
                if let (Some(length), Ok(mut stream)) = (length, stream.try_borrow_mut()) {
                    read_rest(&mut *stream, &mut body, length);
                }
                body.truncate(MAX_REFUSAL_BYTES);
                Err(crate::openai_audio::response::refused(&crate::HttpResponse { status: reply.status().as_u16(), headers: Vec::new(), body }))
            }
            Err(_) => Err(failed(ErrorKind::Network, "couldn't be opened")),
        }
    }

    /// The TLS stack the workspace's HTTPS uses on each platform.
    #[cfg(any(windows, target_os = "macos"))]
    mod tls {
        use std::net::TcpStream;
        pub type Stream = native_tls::TlsStream<TcpStream>;
        pub fn connect(host: &str, tcp: TcpStream) -> Option<Stream> {
            native_tls::TlsConnector::new().ok()?.connect(host, tcp).ok()
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    mod tls {
        use rustls_platform_verifier::BuilderVerifierExt;
        use std::net::TcpStream;
        use std::sync::Arc;
        pub type Stream = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;
        pub fn connect(host: &str, mut tcp: TcpStream) -> Option<Stream> {
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .ok()?
                .with_platform_verifier()
                .ok()?
                .with_no_client_auth();
            let name = rustls::pki_types::ServerName::try_from(host.to_owned()).ok()?;
            let mut connection = rustls::ClientConnection::new(Arc::new(config), name).ok()?;
            while connection.is_handshaking() {
                connection.complete_io(&mut tcp).ok()?;
            }
            Some(rustls::StreamOwned::new(connection, tcp))
        }
    }

    #[cfg(test)]
    mod tests;
}
