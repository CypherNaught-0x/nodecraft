## 2026-12-22 · A relay bounds what each peer, address and project may use (#701)

The relay bounded each peer's queue and the number of rooms and connections, but not who used
them up. This record says what is bounded now, and by whom. The protocol version stays 5: peers
and relays of 0.6.0 work with these.

- **What waits is counted once, and the one furthest behind goes.** A frame for several peers is
  one shared copy ([`Out::Share`](../../crates/sync/src/room.rs)), and media the room keeps waits
  as the room's own copy, outside the queue's budget, sent after edits. Up to 96 MiB may wait for
  one peer and 1 GiB for all. Past the total, whoever has the most waiting is let go, not whoever
  the next frame is for. A peer asking for the document again waits until its last answer is
  nearly out. Messages still coming in count too: 1 GiB for all, and one from someone who may
  only look or discuss is refused by size before it is read.
- **Large frames go out in pieces.** The relay writes a frame as WebSocket fragments between
  reads, so a slow reader's connection goes on hearing it, and so pings keep going through. Every
  client puts fragments together already. What a slow reader doesn't take at once goes on in the
  next pass, so once in a room the socket is written to without waiting. A short write timeout
  won't do: Windows doesn't say what a write that timed out had sent, and asks for the connection
  to be closed.
- **The desktop app sends them the same way**, 16 KiB at a time, and reads in between: what others
  do shows while an image goes out, and an app and a relay with much to send each other never wait
  for one another. Its writes do wait, for up to ten seconds a piece, and a frame that was cut off
  is never gone on with on the next connection. The browser's own WebSocket does this by itself.
- **The relay drives rustls itself**, a step at a time, instead of through its ready-made stream.
  That one reads inside a write, and when something came and nothing could go out it says it took
  nothing, which reads as a closed connection. Here a write never reads, and one that can take
  nothing says it would wait. The relay ships with rustls everywhere but on macOS and Windows; the
  tests build that half there too, with ring in place of aws-lc, so it is checked on every platform.
- **Clients ask for a few assets at a time**: four, and up to 64 while they are small. Four of the
  largest are less than a relay, of 0.6.0 too, lets wait. What nobody in the room has must not hold
  up the rest, but what is only slow must not be taken for it. So part of a large frame counts as
  something coming, and when nothing has come for about twenty seconds the client first asks the
  relay for the document again. The answer comes after whatever already waited there for this
  client; only if no asset came before it are the next ones asked for. The browser, which can't see
  part of a frame, relies on that answer alone.
- **Asking for a lot is no reason to be let go.** An asset the room doesn't keep, coming for someone
  who has too much waiting already, isn't queued: the relay notes it and asks for it again, four at
  a time, once that peer has nearly caught up. So what waits stays within the 96 MiB whatever was
  asked for and however late it was sent, at the price of its sender sending it twice. Edits, and
  the later parts of an asset, can't be left out: someone too far behind for those is let go.
- **A quiet peer is asked.** The relay pings, and lets go of a peer it has heard nothing from for
  60 s, bytes of an unfinished message included. The client counts the same way, and doesn't count
  the time it is itself blocked sending.
- **A refusal says whether it passes.** `Frame::RefusedForNow` (a full relay or room, a share link
  whose terms changed) makes the client keep its session and link, wait and connect again; the
  wait keeps doubling while refusals follow at once. On the wire it is the refusal frame
  0.6.0 knows, its reason followed by a control character that 0.6.0 doesn't show, so an older
  client ends the session as before. *A share link the relay doesn't know stays a final refusal*:
  a guest who comes back to a relay without a store before the owner does has to join again.
  Sharing again after a final refusal makes a new room: a document can't safely be put into a room
  that already holds an earlier copy of it.
- **A room nobody shared anything in gives up its place** once it is a minute old and all 64 are
  taken, and is never kept in the store.
- **By address, unless told otherwise:** 64 connections and 16 rooms, an IPv6 /64 counting as one.
  Loopback isn't counted, and `--behind-proxy` turns this off. The relay doesn't read forwarding
  headers: a peer could write them itself.
- **An access token is for opening a room**, not for joining one: `--access-token-file`. The hello
  gained an optional `token`, which a relay of 0.6.0 passes over. Whoever shares says a token or
  that they have none, whoever joins says nothing, so the relay can tell an owner that a token is
  needed and tell a guest who is early to come back. The relay keeps only the token's hash. The
  app keeps the token in the keychain under the relay's address, never in settings, and it is no
  command's parameter.
- **The store:** a kept room that grows takes the place only of rooms nobody used for seven days.
  This replaces the rule of [`2026-11-06-relay-room-store.md`](2026-11-06-relay-room-store.md)
  that it takes any room no one is in. If all of those together wouldn't make enough space, none
  is taken. A room that can't be kept as it is now stays as the store last had it, with its links
  written anew so that a revoked one stays revoked; only if they have changed and can't be written
  either is it forgotten. A share link held by a kept room can't be registered by
  another room, and one that is passed over no longer ends its owner's session.
