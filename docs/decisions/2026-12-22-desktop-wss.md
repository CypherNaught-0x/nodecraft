## 2026-12-22 · The desktop app reaches wss:// relays, and says when a relay is in the open

Replaces "only `ws://` for now" in [desktop live sharing](2026-10-22-desktop-live-sharing.md) and
the desktop half of [the relay serves wss://](2026-11-06-relay-wss.md): sharing over a network sent
the project and the access token unencrypted.

- **The same TLS as the providers' HTTPS:** native-tls on Windows and macOS, rustls with aws-lc and
  the platform's certificates elsewhere. No new TLS library.
- **No way round a bad certificate.** It must be one the computer trusts and name the relay's
  host. A relay of one's own needs a real certificate, or its authority installed in the system.
- **`wss://` unless it is near.** An address given without its start becomes `wss://`, or `ws://`
  when it is this machine, a private address or a name of the local network. A given start is
  kept.
- **A warning, not a refusal, for `ws://` anywhere else.** The panel says that others on the way
  can read the project, before and while it is shared; `share.status` has it as `encrypted`. A
  name that doesn't say it is near counts as far. Refusing would cut off the relays people run
  now.
- **Still not here:** one link that names both addresses of a relay.
