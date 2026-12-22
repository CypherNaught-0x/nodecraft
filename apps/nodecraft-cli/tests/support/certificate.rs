//! A certificate made for a test, so no key is kept in the repository: a small authority and a
//! certificate for `localhost` signed by it, as an operator's would be. And a client that trusts
//! it.
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;

pub struct Certificate {
    pub cert: PathBuf,
    pub key: PathBuf,
    ca: PathBuf,
}

pub type Client = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

impl Certificate {
    /// Makes one in `dir`; `None`, having said so, without an `openssl` to make it with.
    pub fn make(dir: &Path) -> Option<Self> {
        let made = Self { cert: dir.join("cert.pem"), key: dir.join("key.pem"), ca: dir.join("ca.pem") };
        std::fs::write(dir.join("leaf.ext"), "basicConstraints=critical,CA:FALSE\nsubjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n").unwrap();
        // Its own settings, as not every machine with an `openssl` has the file it looks for.
        std::fs::write(dir.join("req.cnf"), "[req]\ndistinguished_name=name\n[name]\n[ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\n")
            .unwrap();
        // RSA, which every platform's TLS takes.
        for step in [
            "req -x509 -config req.cnf -extensions ca -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 1 -subj",
            "req -config req.cnf -newkey rsa:2048 -nodes -keyout key.pem -out leaf.csr -subj",
            "x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out cert.pem -days 1 -extfile leaf.ext",
        ] {
            let mut openssl = Command::new("openssl");
            openssl.args(step.split(' ')).current_dir(dir).stdout(Stdio::null()).stderr(Stdio::null());
            if step.contains("-x509") {
                openssl.arg("/CN=NodeCraft test CA");
            } else if step.starts_with("req") {
                openssl.arg("/CN=localhost");
            }
            let Ok(status) = openssl.status() else {
                eprintln!("skipped: no openssl to make a test certificate");
                return None;
            };
            assert!(status.success(), "{step}");
        }
        Some(made)
    }

    /// `tcp` with TLS over it, for a client that trusts the authority.
    pub fn connect(&self, tcp: TcpStream) -> Client {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from_pem_file(&self.ca).unwrap()).unwrap();
        #[cfg(not(any(windows, target_os = "macos")))]
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        #[cfg(any(windows, target_os = "macos"))]
        let provider = rustls::crypto::ring::default_provider();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connection = rustls::ClientConnection::new(Arc::new(config), "localhost".try_into().unwrap()).unwrap();
        rustls::StreamOwned::new(connection, tcp)
    }
}
