## 2026-12-22 · The relay saves what changed in a room, not the whole room

Replaces **Cost** in [the relay's store](2026-11-06-relay-room-store.md): every 5 s a changed room
was encoded whole while all other rooms waited, and rewritten whole.

- **A log beside the document.** A room keeps the updates it took in since the last save, the same
  copies its peers were sent. The saver takes them under the lock, which costs no more than there
  are of them, and adds them to the room's `log` file with their length and hash.
- **Folded at half the document's size** (and past 1 MiB): the saver reads both files and writes
  one document from them, holding neither the rooms nor the store.
- **A crash loses at most what wasn't saved yet.** A part of the log that was cut off doesn't read
  back and ends it. The new document replaces the old one before the log goes, and an update merged
  twice changes nothing.
- **The whole document is written only when it must be:** after a save failed, or when more changed
  between two saves than a room may hold, or for a room the store let go while someone was coming
  back into it. That still takes the lock. A room the store can't keep is tried again after 60 s or
  once it is empty, not at each change; its links are still written at once. Once a save succeeds,
  the next go by parts again.
- **A room being read back is in use:** the store doesn't let go of it, and one in memory stays
  there until whoever read it is in, so nobody gets an older one than the store has.
- **The rooms' lock isn't split.** With whole documents gone from the normal path, what is done
  under it is short; one lock per room would touch every limit counted across rooms.
- **Going back to an older relay loses the log.** It reads `room` alone. Stop the new one, and
  keep a copy of the folder before a downgrade.
