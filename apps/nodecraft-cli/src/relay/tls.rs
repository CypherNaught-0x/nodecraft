//! `wss://` for the relay (#1067): a browser on an HTTPS page may only open a secure WebSocket,
//! so the relay can serve TLS itself with a certificate the operator supplies, and no proxy is
//! needed in front of it. Plain `ws://` stays the default, for local development.
//!
//! The TLS stack is the one the rest of the workspace uses on each platform: rustls (with
//! aws-lc) on Linux and other Unix, the operating system's own (native-tls) on Windows and macOS.
//! Each connection's handshake runs on that connection's own thread, under the same hello
//! deadline as the WebSocket handshake, so a client that stalls in it holds only its own slot.
//!
//! The tests build the rustls half on every platform, so the relay's behaviour over it can be
//! checked on a Mac or a Windows machine too.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;

/// The most bytes read from a certificate or key file: a chain of a few certificates.
const MAX_PEM_BYTES: u64 = 1 << 20;

/// What the relay serves its connections with: TLS from the operator's certificate.
pub struct Tls(Box<dyn Accept>);

/// Shakes hands on a socket, under its read timeout.
trait Accept: Send + Sync {
    fn accept(&self, socket: Socket) -> Option<Box<dyn Secured>>;
}

/// A socket with TLS over it.
pub trait Secured: Read + Write + Send {
    /// The socket under it.
    fn socket(&mut self) -> &mut Socket;
}

impl Tls {
    /// Loads the PEM certificate chain at `cert` and the PEM private key at `key`. The message
    /// says which file is wrong, never what is in it.
    pub fn load(cert: &Path, key: &Path) -> Result<Self, String> {
        let cert = read(cert, "the certificate file")?;
        let key = read(key, "the key file")?;
        #[cfg(any(windows, target_os = "macos"))]
        let acceptor = with_system::Acceptor::new(&cert, &key)?;
        #[cfg(not(any(windows, target_os = "macos")))]
        let acceptor = with_rustls::Acceptor::new(&cert, &key)?;
        Ok(Self(Box::new(acceptor)))
    }

    /// As [`Self::load`] does where the relay ships with rustls, on any platform.
    #[cfg(test)]
    pub fn load_rustls(cert: &Path, key: &Path) -> Result<Self, String> {
        Ok(Self(Box::new(with_rustls::Acceptor::new(&read(cert, "the certificate file")?, &read(key, "the key file")?)?)))
    }

    /// Runs the TLS handshake on `socket`; `None` when it fails or times out.
    pub fn accept(&self, socket: Socket) -> Option<Stream> {
        self.0.accept(socket).map(Stream::Tls)
    }
}

fn read(path: &Path, what: &str) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|_| format!("the relay can't read {what}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_PEM_BYTES.saturating_add(1)).read_to_end(&mut bytes).map_err(|_| format!("the relay can't read {what}"))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PEM_BYTES {
        return Err(format!("{what} is larger than a certificate or key can be"));
    }
    Ok(bytes)
}

/// The socket under a connection. Reads wait, up to its read timeout. So do writes, until
/// [`Self::write_at_once`]: from then on one takes what fits and says so at once, or takes
/// nothing. A write timeout can't stand in for that: Windows doesn't say how much a write that
/// timed out had sent, so there is no going on after one.
pub struct Socket {
    tcp: TcpStream,
    write_at_once: bool,
    /// Whether calls wait now.
    waits: bool,
}

impl Socket {
    pub fn new(tcp: TcpStream) -> Self {
        Self { tcp, write_at_once: false, waits: true }
    }

    /// For its timeouts.
    pub fn tcp(&self) -> &TcpStream {
        &self.tcp
    }

    /// Whether a write says at once what it took, or waits up to the write timeout.
    pub fn write_at_once(&mut self, at_once: bool) {
        self.write_at_once = at_once;
    }

    fn set_waits(&mut self, waits: bool) -> std::io::Result<()> {
        if self.waits != waits {
            self.tcp.set_nonblocking(!waits)?;
            self.waits = waits;
        }
        Ok(())
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.set_waits(true)?;
        self.tcp.read(buf)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.set_waits(!self.write_at_once)?;
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

/// One connection, plain or secure.
pub enum Stream {
    Plain(Socket),
    Tls(Box<dyn Secured>),
}

impl Stream {
    /// The socket under it.
    pub fn socket(&mut self) -> &mut Socket {
        match self {
            Self::Plain(socket) => socket,
            Self::Tls(tls) => tls.socket(),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.read(buf),
            Self::Tls(tls) => tls.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.write(buf),
            Self::Tls(tls) => tls.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(socket) => socket.flush(),
            Self::Tls(tls) => tls.flush(),
        }
    }
}

/// rustls, driven a step at a time rather than through its `StreamOwned`: that one reads inside a
/// write, and when something came and nothing could go out it says it took nothing, which the
/// WebSocket above takes for the end of the connection. Here a write never reads.
#[cfg(any(test, not(any(windows, target_os = "macos"))))]
mod with_rustls {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use rustls::{ServerConfig, ServerConnection};
    use std::io::{Error, ErrorKind, Read, Result as IoResult, Write};
    use std::sync::Arc;
    use std::time::Instant;

    use super::{Accept, Secured, Socket};

    pub struct Acceptor(Arc<ServerConfig>);

    /// The cryptography under it: aws-lc where the relay ships with rustls. Elsewhere only the
    /// tests build this, with ring, which needs no further tools to build.
    fn provider() -> rustls::crypto::CryptoProvider {
        #[cfg(not(any(windows, target_os = "macos")))]
        return rustls::crypto::aws_lc_rs::default_provider();
        #[cfg(any(windows, target_os = "macos"))]
        rustls::crypto::ring::default_provider()
    }

    impl Acceptor {
        pub fn new(cert: &[u8], key: &[u8]) -> Result<Self, String> {
            let chain: Vec<CertificateDer<'static>> =
                CertificateDer::pem_slice_iter(cert).collect::<Result<_, _>>().map_err(|_| "the certificate file isn't a PEM certificate chain".to_owned())?;
            if chain.is_empty() {
                return Err("the certificate file holds no certificate".into());
            }
            let key = PrivateKeyDer::from_pem_slice(key).map_err(|_| "the key file isn't a PEM private key".to_owned())?;
            let config = ServerConfig::builder_with_provider(Arc::new(provider()))
                .with_safe_default_protocol_versions()
                .map_err(|_| "the relay's TLS can't start".to_owned())?
                .with_no_client_auth()
                .with_single_cert(chain, key)
                .map_err(|_| "the certificate and the key don't belong together".to_owned())?;
            Ok(Self(Arc::new(config)))
        }
    }

    impl Accept for Acceptor {
        fn accept(&self, mut socket: Socket) -> Option<Box<dyn Secured>> {
            let mut connection = ServerConnection::new(Arc::clone(&self.0)).ok()?;
            while connection.is_handshaking() {
                connection.complete_io(&mut socket).ok()?;
            }
            Some(Box::new(Stream { connection, socket }))
        }
    }

    struct Stream {
        connection: ServerConnection,
        socket: Socket,
    }

    fn would_block(error: &Error) -> bool {
        matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
    }

    impl Stream {
        /// Gives the socket the records that wait for it; an error while it won't take them all.
        fn send(&mut self) -> IoResult<()> {
            while self.connection.wants_write() {
                match self.connection.write_tls(&mut self.socket) {
                    Ok(0) => return Err(ErrorKind::WriteZero.into()),
                    Ok(_) => {}
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        }
    }

    impl Write for Stream {
        /// Takes some of `buf` once every record before it has gone out, so no more than one
        /// write's worth ever waits here.
        fn write(&mut self, buf: &[u8]) -> IoResult<usize> {
            self.send()?;
            let taken = self.connection.writer().write(buf)?;
            if taken == 0 && !buf.is_empty() {
                return Err(ErrorKind::WouldBlock.into());
            }
            // Those bytes are taken, whatever becomes of them: the next call says if it failed.
            let _ = self.send();
            Ok(taken)
        }

        fn flush(&mut self) -> IoResult<()> {
            self.send()?;
            self.socket.flush()
        }
    }

    impl Read for Stream {
        fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
            // A record that comes a little at a time doesn't make a read wait longer than one of
            // the socket's own would.
            let until = self.socket.tcp().read_timeout()?.and_then(|wait| Instant::now().checked_add(wait));
            loop {
                match self.connection.reader().read(buf) {
                    // Nothing has come that hasn't been read.
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                    read => return read,
                }
                // What came may have asked for an answer. A full socket takes it later.
                if let Err(error) = self.send()
                    && !would_block(&error)
                {
                    return Err(error);
                }
                match self.connection.read_tls(&mut self.socket) {
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    // At the end, the reader says so.
                    read => _ = read?,
                }
                if let Err(error) = self.connection.process_new_packets() {
                    // Tells the peer why, if it can.
                    let _ = self.send();
                    return Err(Error::new(ErrorKind::InvalidData, error));
                }
                if until.is_some_and(|until| Instant::now() >= until) && self.connection.wants_read() {
                    return Err(ErrorKind::WouldBlock.into());
                }
            }
        }
    }

    impl Secured for Stream {
        fn socket(&mut self) -> &mut Socket {
            &mut self.socket
        }
    }
}

/// The operating system's own TLS.
#[cfg(any(windows, target_os = "macos"))]
mod with_system {
    use super::{Accept, Secured, Socket};

    pub struct Acceptor(native_tls::TlsAcceptor);

    impl Acceptor {
        pub fn new(cert: &[u8], key: &[u8]) -> Result<Self, String> {
            let identity =
                native_tls::Identity::from_pkcs8(cert, key).map_err(|_| "the certificate and key aren't a PEM certificate and its PKCS #8 key".to_owned())?;
            native_tls::TlsAcceptor::new(identity).map(Self).map_err(|_| "the relay's TLS can't start with that certificate".to_owned())
        }
    }

    impl Accept for Acceptor {
        fn accept(&self, socket: Socket) -> Option<Box<dyn Secured>> {
            self.0.accept(socket).ok().map(|tls| Box::new(tls) as Box<dyn Secured>)
        }
    }

    impl Secured for native_tls::TlsStream<Socket> {
        fn socket(&mut self) -> &mut Socket {
            self.get_mut()
        }
    }
}
