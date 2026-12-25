//! The one policy for server addresses a person sets: ComfyUI and LiteLLM servers, and the base
//! URLs of a provider whose API another server can serve (#960), on the desktop and the web.
//!
//! [`ServerUrl::parse`] says whether an address is usable at all, whether its host is local, and
//! whether a key may be sent there ([`ServerUrl::may_send_key`]): over HTTPS, or over plain HTTP
//! only to a local host. A server that works without a key (ComfyUI) may be used over HTTP
//! anywhere, without one. [`BaseUrl`] is an address that always gets a key, so it must pass that
//! check too.
//! - Local ([`ServerUrl::is_local`]) is a
//!   positive list: loopback (`127.0.0.0/8`, `::1`), the RFC 1918 private ranges, link-local
//!   (`169.254.0.0/16`, `fe80::/10`), unique local IPv6 (`fc00::/7`), the IPv4-mapped forms of
//!   the IPv4 ones, and exactly `localhost`. Everything else is remote, including carrier NAT
//!   (`100.64.0.0/10`, which crosses the ISP's network), tunnelled forms (Teredo, 6to4, the 6to4
//!   relay `192.88.99.0/24`), reserved `240.0.0.0/4`, multicast and unspecified addresses. Any
//!   other name counts as remote too, even if it resolves to a private address today: its records
//!   can change, and the browser can't resolve names at all;
//! - a host, and no user name, password, query or fragment (keys belong in the keychain);
//! - at most [`MAX_BASE_URL_BYTES`] bytes and no control characters.
//!
//! Errors never quote the address: it may hold a pasted key, and tools that echo input fail the
//! panic hunt.

use std::net::{Ipv4Addr, Ipv6Addr};

use crate::{ErrorKind, ProviderError};

/// The longest base URL accepted, in bytes.
pub const MAX_BASE_URL_BYTES: usize = 2048;

/// What every refusal says; it never contains the address itself.
pub const INVALID_BASE_URL: &str = "use an HTTPS base URL, or HTTP for a local or private IP address or localhost, \
     with no user name, password, query or fragment; keep keys in API keys";

/// What [`ServerUrl::parse`] says of an address it refuses; it never contains the address itself.
pub const INVALID_SERVER_URL: &str = "use an HTTP or HTTPS server address without a user name, password, query or fragment; keep tokens in API keys";

/// A checked server address, without a trailing slash. Whether a key may go there is
/// [`Self::may_send_key`]'s to say: ask before attaching one.
#[derive(Clone, PartialEq, Eq)]
pub struct ServerUrl {
    url: String,
    local: bool,
    encrypted: bool,
}

impl std::fmt::Debug for ServerUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerUrl").field("url", &crate::http::redact_url(&self.url)).field("local", &self.local).field("encrypted", &self.encrypted).finish()
    }
}

/// A checked base URL, including any version path (such as `https://proxy.example/v1`), without
/// a trailing slash: a [`ServerUrl`] a key may always be sent to.
#[derive(Clone, PartialEq, Eq)]
pub struct BaseUrl(ServerUrl);

impl std::fmt::Debug for BaseUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BaseUrl").field("url", &crate::http::redact_url(self.as_str())).field("local", &self.is_local()).finish()
    }
}

fn invalid() -> ProviderError {
    ProviderError::new(ErrorKind::UnsupportedInput, INVALID_BASE_URL)
}

/// Loopback, RFC 1918 or link-local IPv4.
fn local_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 127 || a == 10 || (a == 172 && (16..32).contains(&b)) || (a == 192 && b == 168) || (a == 169 && b == 254)
}

/// Loopback, link-local or unique local IPv6, or an IPv4-mapped local IPv4 address. Tunnelled
/// forms (6to4, Teredo, NAT64) are never unwrapped: they travel over public relays.
fn local_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return local_v4(v4);
    }
    let [first, ..] = ip.segments();
    ip == Ipv6Addr::LOCALHOST || (first & 0xffc0) == 0xfe80 || (first & 0xfe00) == 0xfc00
}

/// Whether `host` is local in the sense above: never by DNS.
fn local_host(host: url::Host<&str>) -> bool {
    match host {
        url::Host::Domain(name) => name == "localhost",
        url::Host::Ipv4(ip) => local_v4(ip),
        url::Host::Ipv6(ip) => local_v6(ip),
    }
}

impl ServerUrl {
    /// Checks and normalises `value` (surrounding space and a trailing slash are dropped).
    pub fn parse(value: &str) -> Result<Self, ProviderError> {
        let invalid = || ProviderError::new(ErrorKind::UnsupportedInput, INVALID_SERVER_URL);
        let value = value.trim();
        if value.is_empty() || value.len() > MAX_BASE_URL_BYTES || value.chars().any(char::is_control) {
            return Err(invalid());
        }
        let url = url::Url::parse(value).map_err(|_| invalid())?;
        let Some(host) = url.host() else { return Err(invalid()) };
        let local = local_host(host);
        let encrypted = match url.scheme() {
            "https" => true,
            "http" => false,
            _ => return Err(invalid()),
        };
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(invalid());
        }
        let url = url.as_str().trim_end_matches('/').to_owned();
        if url.len() > MAX_BASE_URL_BYTES {
            return Err(invalid());
        }
        Ok(Self { url, local, encrypted })
    }

    pub fn as_str(&self) -> &str {
        &self.url
    }

    /// Whether a key may be sent here without the person's say-so: the connection is encrypted,
    /// or stays on this machine or a private network.
    pub fn may_send_key(&self) -> bool {
        self.encrypted || self.local
    }

    /// The host is a non-public IP literal or `localhost`.
    pub fn is_local(&self) -> bool {
        self.local
    }

    /// `path` under this base, such as `chat/completions`.
    pub fn join(&self, path: &str) -> String {
        format!("{}/{}", self.url, path.trim_start_matches('/'))
    }
}

impl BaseUrl {
    /// Checks and normalises `value` (surrounding space and a trailing slash are dropped).
    pub fn parse(value: &str) -> Result<Self, ProviderError> {
        ServerUrl::parse(value).ok().filter(ServerUrl::may_send_key).map(Self).ok_or_else(invalid)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The host is a non-public IP literal or `localhost`.
    pub fn is_local(&self) -> bool {
        self.0.is_local()
    }

    /// `path` under this base, such as `chat/completions`.
    pub fn join(&self, path: &str) -> String {
        self.0.join(path)
    }
}

/// Addresses and what the policy says of them, for the tests of every place that takes one:
/// whether it is usable at all, and whether a key may be sent there without the person's say-so.
#[cfg(any(test, feature = "testkit"))]
pub const POLICY_CASES: [(&str, bool, bool); 22] = [
    ("https://proxy.example", true, true),
    ("https://proxy.example:8443/path", true, true),
    ("https://gpu-box:8188", true, true),
    ("http://127.0.0.1:8188", true, true),
    ("http://localhost:8188", true, true),
    ("http://[::1]:8188", true, true),
    ("http://192.168.1.5:8188", true, true),
    ("http://10.0.0.5:8188/comfy", true, true),
    ("http://[fd00::1]:8188", true, true),
    ("http://gpu-box:8188", true, false),
    ("http://gpu-box.local:8188", true, false),
    ("http://gpu.example", true, false),
    ("http://203.0.113.5:8188", true, false),
    ("http://100.64.0.1:8188", true, false),
    ("http://0.0.0.0:8188", true, false),
    ("ftp://127.0.0.1", false, false),
    ("127.0.0.1:8188", false, false),
    ("http://", false, false),
    ("https://user@proxy.example", false, false),
    ("https://user:hunter2@proxy.example", false, false),
    ("https://proxy.example/?token=hunter2", false, false),
    ("http://127.0.0.1:8188/#hunter2", false, false),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_anywhere_and_http_only_for_local_hosts() {
        for (value, normal, local) in [
            ("https://proxy.example/v1/", "https://proxy.example/v1", false),
            ("  https://proxy.example:8443/v1  ", "https://proxy.example:8443/v1", false),
            ("http://127.0.0.1:4000/v1", "http://127.0.0.1:4000/v1", true),
            ("http://localhost:1234/v1", "http://localhost:1234/v1", true),
            ("http://LOCALHOST:1234", "http://localhost:1234", true),
            ("http://192.168.1.20:8000/v1", "http://192.168.1.20:8000/v1", true),
            ("http://10.0.0.5", "http://10.0.0.5", true),
            ("http://[::1]:4000/v1", "http://[::1]:4000/v1", true),
            ("http://[fd00::1]/v1", "http://[fd00::1]/v1", true),
            ("https://10.0.0.5/v1", "https://10.0.0.5/v1", true),
            ("http://172.16.0.1/v1", "http://172.16.0.1/v1", true),
            ("http://172.31.255.254/v1", "http://172.31.255.254/v1", true),
            ("http://169.254.10.20/v1", "http://169.254.10.20/v1", true),
            ("http://127.8.9.10:4000", "http://127.8.9.10:4000", true),
            ("http://[fe80::1]/v1", "http://[fe80::1]/v1", true),
            ("http://[fdff::1]/v1", "http://[fdff::1]/v1", true),
            ("https://100.64.0.1/v1", "https://100.64.0.1/v1", false),
            ("https://[2002:a00:1::1]/v1", "https://[2002:a00:1::1]/v1", false),
        ] {
            let url = BaseUrl::parse(value).unwrap_or_else(|e| panic!("{value}: {e:?}"));
            assert_eq!(url.as_str(), normal);
            assert_eq!(url.is_local(), local, "{value}");
        }
        assert!(BaseUrl::parse("http://[::ffff:192.168.0.1]/v1").unwrap().is_local(), "a mapped private address is local");
        assert!(BaseUrl::parse("http://[::ffff:8.8.8.8]/v1").is_err(), "a mapped public address is remote");
        assert_eq!(BaseUrl::parse("https://proxy.example/v1/").unwrap().join("chat/completions"), "https://proxy.example/v1/chat/completions");
    }

    #[test]
    fn other_schemes_remote_http_credentials_and_malformed_urls_are_refused_without_echo() {
        let secret = "sk-live-0123456789";
        for value in [
            "",
            "   ",
            "ftp://proxy.example/v1",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ws://127.0.0.1:4000",
            "http://proxy.example/v1",
            "http://8.8.8.8/v1",
            "http://my-box.localhost/v1",
            "http://localhost./v1",
            "http://100.64.0.1/v1",
            "http://100.127.255.254/v1",
            "http://192.88.99.1/v1",
            "http://240.0.0.1/v1",
            "http://255.255.255.255/v1",
            "http://224.0.0.1/v1",
            "http://0.0.0.0/v1",
            "http://198.18.0.1/v1",
            "http://203.0.113.5/v1",
            "http://172.32.0.1/v1",
            "http://[2001::1]/v1",
            "http://[2001:0:4136:e378:8000:63bf:3fff:fdd2]/v1",
            "http://[2002:a00:1::1]/v1",
            "http://[64:ff9b::a00:1]/v1",
            "http://[ff02::1]/v1",
            "http://[::]/v1",
            "http://[::ffff:100.64.0.1]/v1",
            "http://[2001:db8::1]/v1",
            "http://gpu-box/v1",
            "proxy.example/v1",
            "https://",
            "https://user@proxy.example/v1",
            &format!("https://user:{secret}@proxy.example/v1"),
            &format!("https://proxy.example/v1?key={secret}"),
            &format!("https://proxy.example/v1#{secret}"),
            &format!("https://proxy.example/{secret}\u{7}/v1"),
            &format!("https://proxy.example/{}", "a".repeat(MAX_BASE_URL_BYTES)),
            "https://proxy .example/v1",
        ] {
            let error = BaseUrl::parse(value).unwrap_err();
            assert_eq!(error.kind, ErrorKind::UnsupportedInput, "{value}");
            assert_eq!(error.message, INVALID_BASE_URL);
            assert!(!error.message.contains(secret) && !error.message.contains("proxy.example"));
        }
    }

    #[test]
    fn the_shared_table_holds_for_server_and_base_urls() {
        for (value, usable, key) in POLICY_CASES {
            assert_eq!(ServerUrl::parse(value).map(|url| url.may_send_key()).ok(), usable.then_some(key), "{value}");
            assert_eq!(BaseUrl::parse(value).is_ok(), key, "{value}");
            let shown = ServerUrl::parse(value).map_or_else(|e| e.to_string(), |url| format!("{url:?}"));
            assert!(!shown.contains("hunter2"), "{shown}");
        }
    }

    #[test]
    fn debug_hides_what_a_url_might_carry() {
        let url = BaseUrl::parse("https://proxy.example/v1").unwrap();
        assert!(format!("{url:?}").contains("BaseUrl"));
    }
}
