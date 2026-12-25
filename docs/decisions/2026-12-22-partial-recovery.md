## 2026-12-22 · An unreadable change ends a recovery instead of refusing it

A recovery journal is a checkpoint and a run of checksummed changes. When a change's checksum was
right but this version couldn't read or apply it (a newer NodeCraft wrote it, or it was wrong when it
was written), the whole journal was refused, and with it every change before that one.

- **The replay stops there and returns what stands before it**, with the reason `UnreadableChange`,
  as it does for a torn or corrupt frame. Nothing of the refused change stays, neither a part of its
  edits nor the media it brought, and nothing after it is replayed: later changes were made to a
  document that includes it.
- **Reasons of this computer stay errors.** A full disk, a read that fails, a cancel or a quota say
  nothing about the change, so they still end the recovery without an offer, and it is tried again.
- **A checkpoint that can't be read is still refused**: nothing stands before it. So is a journal of a
  version this build doesn't know.
- **The offer says it is a part, and the copy outlives the save.** Saving recovered work normally
  removes the copy it came from. A partial copy holds more than was saved, so it is kept and marked
  the way an unreadable one is: this version doesn't ask about it again, and an update does. In the
  browser, which has no such mark, it is offered at each load until it is discarded.

To take a refused change back, replay keeps the document from at most 64 changes earlier and the
changes since. That also means edits go onto one draft: the project is copied once per 64 changes, not
for each one.
