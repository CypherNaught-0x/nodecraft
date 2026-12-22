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
    /// Those signed by the certificate authority a test made (PEM).
    #[cfg(test)]
    Only(Vec<u8>),
}

/// A connection with TLS set up.
pub(super) trait Secure: Read + Write + Send {}
impl<T: Read + Write + Send> Secure for T {}

/// Said for every handshake that fails: the platforms' own words differ, and may name the host.
const REFUSED: &str =
    "a secure connection to the relay can't be set up; its certificate may be out of date, for another address, or not trusted by this computer";
const NO_TLS: &str = "this computer's secure connections can't be used";

/// Shakes hands over `tcp`, under its timeouts, with the relay at `host`.
#[cfg(any(windows, target_os = "macos"))]
pub(super) fn secure(host: &str, tcp: TcpStream, trust: &Trust) -> Result<Box<dyn Secure>, String> {
    let connector = match trust {
        Trust::System => native_tls::TlsConnector::new(),
        #[cfg(test)]
        Trust::Only(ca) => {
            let ca = native_tls::Certificate::from_pem(ca).map_err(|e| e.to_string())?;
            native_tls::TlsConnector::builder().disable_built_in_roots(true).add_root_certificate(ca).build()
        }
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
pub(super) fn secure(host: &str, mut tcp: TcpStream, trust: &Trust) -> Result<Box<dyn Secure>, String> {
    use rustls_platform_verifier::BuilderVerifierExt;
    use std::sync::Arc;
    let builder = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| NO_TLS.to_owned())?;
    let config = match trust {
        Trust::System => builder.with_platform_verifier().map_err(|_| NO_TLS.to_owned())?,
        #[cfg(test)]
        Trust::Only(ca) => {
            use rustls::pki_types::pem::PemObject;
            let mut roots = rustls::RootCertStore::empty();
            roots.add(rustls::pki_types::CertificateDer::from_pem_slice(ca).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            builder.with_root_certificates(roots)
        }
    }
    .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(|_| REFUSED.to_owned())?;
    let mut connection = rustls::ClientConnection::new(Arc::new(config), name).map_err(|_| NO_TLS.to_owned())?;
    while connection.is_handshaking() {
        if let Err(e) = connection.complete_io(&mut tcp) {
            use std::io::ErrorKind::{TimedOut, WouldBlock};
            return Err(if matches!(e.kind(), TimedOut | WouldBlock) { super::connection::LATE } else { REFUSED }.into());
        }
    }
    Ok(Box::new(rustls::StreamOwned::new(connection, tcp)))
}
