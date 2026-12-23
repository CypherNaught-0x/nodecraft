## 2026-12-22 · ComfyUI progress over wss:// uses the platform's TLS

`tungstenite` has no TLS here, so an `https://` ComfyUI server reported progress by polling only.
The adapter now makes the TLS connection itself and hands it to `tungstenite`. The code is
`crates/providers/src/tls.rs`, which OpenAI's Realtime speech uses for its `wss://` socket too.

**The stack is reqwest's.** native-tls on Windows and macOS, rustls with aws-lc and the platform
verifier elsewhere: both were already in the tree at these versions, so nothing new ships, and a
server is trusted for its progress exactly when it is trusted for its requests.
`tungstenite`'s own rustls features read certificates another way than reqwest does, and add crates.

**rustls is tested everywhere.** Development and most test runs happen on macOS, where the shipped
stack is native-tls. The rustls half is therefore also built for tests on macOS and Windows, with
ring, and the same test runs over both. `Stream::write` turns rustls's "took nothing" into
`WouldBlock`, because `tungstenite` reads a zero-byte write as the end of the connection.

**A failure means polling, as before.** An untrusted certificate, a wrong host or a refused upgrade
opens no socket, and no header is sent before the certificate was checked.
