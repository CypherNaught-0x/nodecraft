## 2026-12-22 · Different versions of NodeCraft in one shared project

An older build took an entry it couldn't read for damage and deleted it for everyone, and dropped
the fields it didn't know when it rewrote a card.

- **Kept, not repaired away.** A field this build doesn't know stays in an entry it rewrites. An
  entry it can't read stays as it is, with everything that depends on it, and is counted. The app
  says how many parts it can't show. Only what isn't an entry at all (not a JSON object naming the
  part its key names) is still removed.
- **`schema` in the document** is the version of the entries, now 1; a document without it is 1.
  Raise `mirror::SCHEMA` only when a build before the change would damage a document that holds it,
  by what it writes or repairs. A build that meets a higher one reads and doesn't write: its person
  can look, and is asked to update. Whoever may edit the project may still keep a copy. What they
  changed and hadn't sent when it came in can't go out, and isn't undone to match the room either:
  the sharing ends, and the project stays here as they have it. New fields and new kinds of parts
  need no raise.
- **The protocol version is another thing:** it is what a relay and a peer speak. A refusal says
  whether the relay or the app is the older one.
- **A copy saved here leaves out what this build can't read**, and the notice says so.
- **Not covered:** builds up to 0.6.0 still delete what they can't read. The first change that
  adds something they would delete should raise `PROTOCOL` as well, so they can't join.
