//! TLS for the `wss://` sockets (ComfyUI's progress, OpenAI's Realtime API), with the stack this
//! crate's HTTPS already uses on each platform (rustls with aws-lc on Linux and other Unix, the
//! operating system's own on Windows and macOS) and the same trust: the computer's certificate
//! store, checked against the host.
//! The tests build the rustls half on every platform, so it can be checked on a Mac too.
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;

/// A connection to the server, plain or secure.
pub(crate) enum Stream {
    Plain(TcpStream),
    Tls(Box<dyn Secured>),
}

/// A socket with TLS over it.
pub(crate) trait Secured: Read + Write + Send {
    /// The socket under it.
    fn tcp(&self) -> &TcpStream;
}

/// Shakes hands with a host on a socket, under its timeouts; one more certificate (DER) to trust
/// is for tests.
pub(crate) type Secure = fn(&str, TcpStream, Option<&[u8]>) -> Option<Box<dyn Secured>>;

/// The stack this platform's builds ship with. `None` when the handshake fails, or the
/// certificate isn't trusted or is for another host.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) const SHIPPED: Secure = with_system::connect;
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) const SHIPPED: Secure = with_rustls::connect;

impl Stream {
    /// The socket under it.
    pub(crate) fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(tcp) => tcp,
            Self::Tls(tls) => tls.tcp(),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.read(buf),
            Self::Tls(tls) => tls.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.write(buf),
            // rustls says it took nothing when its own buffer is full and only a read got
            // through; the WebSocket above would take that for the end of the connection.
            Self::Tls(tls) => match tls.write(buf)? {
                0 if !buf.is_empty() => Err(ErrorKind::WouldBlock.into()),
                taken => Ok(taken),
            },
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Plain(tcp) => tcp.flush(),
            Self::Tls(tls) => tls.flush(),
        }
    }
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
pub(crate) mod with_rustls {
    use super::Secured;
    // The cryptography under it: aws-lc where NodeCraft ships with rustls. Elsewhere only the
    // tests build this, with ring, which needs no further tools to build.
    #[cfg(not(any(windows, target_os = "macos")))]
    use rustls::crypto::aws_lc_rs::default_provider;
    #[cfg(any(windows, target_os = "macos"))]
    use rustls::crypto::ring::default_provider;
    use rustls::pki_types::{CertificateDer, ServerName};
    use rustls::{ClientConfig, ClientConnection, StreamOwned};
    use rustls_platform_verifier::Verifier;
    use std::net::TcpStream;
    use std::sync::Arc;

    impl Secured for StreamOwned<ClientConnection, TcpStream> {
        fn tcp(&self) -> &TcpStream {
            self.get_ref()
        }
    }

    pub fn connect(host: &str, mut tcp: TcpStream, root: Option<&[u8]>) -> Option<Box<dyn Secured>> {
        let provider = Arc::new(default_provider());
        let extra = root.map(|der| CertificateDer::from(der.to_vec()));
        let verifier = Verifier::new_with_extra_roots(extra, Arc::clone(&provider)).ok()?;
        // "Dangerous" is any verifier but rustls's own; this is the one reqwest uses.
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .ok()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        let mut connection = ClientConnection::new(Arc::new(config), ServerName::try_from(host.to_owned()).ok()?).ok()?;
        while connection.is_handshaking() {
            connection.complete_io(&mut tcp).ok()?;
        }
        Some(Box::new(StreamOwned::new(connection, tcp)))
    }
}

/// The operating system's own TLS.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod with_system {
    use super::Secured;
    use std::net::TcpStream;

    impl Secured for native_tls::TlsStream<TcpStream> {
        fn tcp(&self) -> &TcpStream {
            self.get_ref()
        }
    }

    pub fn connect(host: &str, tcp: TcpStream, root: Option<&[u8]>) -> Option<Box<dyn Secured>> {
        let mut connector = native_tls::TlsConnector::builder();
        if let Some(der) = root {
            connector.add_root_certificate(native_tls::Certificate::from_der(der).ok()?);
        }
        connector.build().ok()?.connect(host, tcp).ok().map(|tls| Box::new(tls) as Box<dyn Secured>)
    }
}
