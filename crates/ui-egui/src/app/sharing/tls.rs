//! The desktop's end of a `wss://` relay (#1067): the TLS stack the providers' HTTPS uses on each
//! platform, the operating system's own on Windows and macOS and rustls (with aws-lc) elsewhere.
//! The relay's certificate must be one this computer trusts and name the relay's host; there is
//! no way to go on without.
use std::io::{Read, Write};
use std::net::TcpStream;

/// Whose certificates are taken.
pub(super) enum Trust {
    /// Those this computer trusts.
    System,
    /// Those signed by the certificate authority a test made (PEM); no test does on Windows.
    #[cfg(all(test, not(windows)))]
    Only(Vec<u8>),
    /// The same, over rustls also where the app uses the system's own TLS.
    #[cfg(all(test, target_os = "macos"))]
    OnlyByRustls(Vec<u8>),
}

/// The socket under a connection. A write waits, up to the write timeout. So does a read, unless
/// told to take only what is there: a very short read timeout won't do for that, as Windows may
/// wait much longer than asked.
pub(super) struct Socket {
    tcp: TcpStream,
    reads_wait: bool,
    /// Whether calls wait now.
    waits: bool,
}

impl Socket {
    pub(super) fn new(tcp: TcpStream) -> Self {
        Self { tcp, reads_wait: true, waits: true }
    }

    /// For its timeouts.
    pub(super) fn tcp(&self) -> &TcpStream {
        &self.tcp
    }

    /// Whether a read waits for something to come.
    pub(super) fn reads_wait(&mut self, wait: bool) {
        self.reads_wait = wait;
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
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.set_waits(self.reads_wait)?;
        self.tcp.read(buffer)
    }
}

impl Write for Socket {
    // Also what TLS writes by itself while it is read: a record is never left half sent.
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.set_waits(true)?;
        self.tcp.write(buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

/// What goes over the socket: TLS, or the bytes themselves.
pub(super) trait Secure: Read + Write + Send {
    /// The socket under it.
    fn socket(&mut self) -> &mut Socket;
}

impl Secure for Socket {
    fn socket(&mut self) -> &mut Socket {
        self
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl Secure for native_tls::TlsStream<Socket> {
    fn socket(&mut self) -> &mut Socket {
        self.get_mut()
    }
}

/// Said for every handshake that fails: the platforms' own words differ, and may name the host.
const REFUSED: &str =
    "a secure connection to the relay can't be set up; its certificate may be out of date, for another address, or not trusted by this computer";
const NO_TLS: &str = "this computer's secure connections can't be used";

/// Shakes hands over `tcp`, under its timeouts, with the relay at `host`.
#[cfg(any(windows, target_os = "macos"))]
pub(super) fn secure(host: &str, tcp: Socket, trust: &Trust) -> Result<Box<dyn Secure>, String> {
    let connector = match trust {
        Trust::System => native_tls::TlsConnector::new(),
        #[cfg(all(test, not(windows)))]
        Trust::Only(ca) => {
            let ca = native_tls::Certificate::from_pem(ca).map_err(|e| e.to_string())?;
            native_tls::TlsConnector::builder().disable_built_in_roots(true).add_root_certificate(ca).build()
        }
        #[cfg(all(test, target_os = "macos"))]
        Trust::OnlyByRustls(ca) => return by_rustls::secure(host, tcp, by_rustls::only(ca)?),
    }
    .map_err(|_| NO_TLS.to_owned())?;
    match connector.connect(host, tcp) {
        Ok(stream) => Ok(Box::new(stream)),
        Err(native_tls::HandshakeError::Failure(_)) => Err(REFUSED.into()),
        Err(native_tls::HandshakeError::WouldBlock(_)) => Err(super::connection::LATE.into()),
    }
}

/// Shakes hands over `tcp`, under its timeouts, with the relay at `host`.
#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn secure(host: &str, tcp: Socket, trust: &Trust) -> Result<Box<dyn Secure>, String> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let config = match trust {
        Trust::System => by_rustls::builder()?.with_platform_verifier().map_err(|_| NO_TLS.to_owned())?.with_no_client_auth(),
        #[cfg(test)]
        Trust::Only(ca) => by_rustls::only(ca)?,
    };
    by_rustls::secure(host, tcp, config)
}

/// rustls, which the app ships with where the system has no TLS of its own. Its ready-made stream
/// will do here: it reads inside a write only when the write couldn't go on, and one that can't for
/// as long as the write timeout ends the connection anyway.
#[cfg(any(all(test, target_os = "macos"), not(any(windows, target_os = "macos"))))]
mod by_rustls {
    use std::io::ErrorKind::{TimedOut, WouldBlock};
    use std::sync::Arc;

    // The cryptography under it: aws-lc where the app ships with rustls. Elsewhere only the tests
    // build this, with ring, which needs no further tools to build.
    #[cfg(not(target_os = "macos"))]
    use rustls::crypto::aws_lc_rs::default_provider;
    #[cfg(target_os = "macos")]
    use rustls::crypto::ring::default_provider;
    use rustls::{ClientConfig, ClientConnection, ConfigBuilder, StreamOwned, WantsVerifier};

    use super::{NO_TLS, REFUSED, Secure, Socket};

    impl Secure for StreamOwned<ClientConnection, Socket> {
        fn socket(&mut self) -> &mut Socket {
            &mut self.sock
        }
    }

    pub(super) fn builder() -> Result<ConfigBuilder<ClientConfig, WantsVerifier>, String> {
        ClientConfig::builder_with_provider(Arc::new(default_provider())).with_safe_default_protocol_versions().map_err(|_| NO_TLS.to_owned())
    }

    /// Trusts only the authority `ca` (PEM).
    #[cfg(test)]
    pub(super) fn only(ca: &[u8]) -> Result<ClientConfig, String> {
        use rustls::pki_types::pem::PemObject;
        let mut roots = rustls::RootCertStore::empty();
        roots.add(rustls::pki_types::CertificateDer::from_pem_slice(ca).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok(builder()?.with_root_certificates(roots).with_no_client_auth())
    }

    pub(super) fn secure(host: &str, mut tcp: Socket, config: ClientConfig) -> Result<Box<dyn Secure>, String> {
        let name = rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(|_| REFUSED.to_owned())?;
        let mut connection = ClientConnection::new(Arc::new(config), name).map_err(|_| NO_TLS.to_owned())?;
        while connection.is_handshaking() {
            if let Err(e) = connection.complete_io(&mut tcp) {
                return Err(if matches!(e.kind(), TimedOut | WouldBlock) { super::super::connection::LATE } else { REFUSED }.into());
            }
        }
        Ok(Box::new(StreamOwned::new(connection, tcp)))
    }
}
