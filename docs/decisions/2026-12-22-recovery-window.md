## 2026-12-22 · Kept recovery copies are listed, and opening one leaves it

A session that ends uncleanly leaves a copy of its journal in one of 99 slots. The startup question
offers one of them; the others were files in a folder, and with every slot taken the app told people to
sort them out by hand.

- **One list, three actions**: open as a copy, show in the folder, delete. It is reached from the File
  menu and from the startup question, which waits behind it and is asked again.
- **A copy is named by its slot, size and time** (`recovery.list`). Copies never change once made, so a slot
  used again has another id, and an answer about the old one finds nothing.
- **Opening a copy doesn't use it up.** Only recovering the offered work and saving it removes a copy, as
  before; everything else is the person's Delete. What opens is untitled, so a save can't replace a
  newer project file. The window says that the copy stays even once the opened one is saved.
  The copy the startup question is about can be opened from the list too; if that fails, the question isn't
  asked again until the next start, and the copy stays in the list.
- **The list reads without media.** `kept_copies::glance` reads the project and the changes and skips the media, so a
  copy of several gigabytes is described at once and nothing is written. It checks no checksum, so it is
  never adopted: `recovery.open_copy` replays and checks the whole copy.
- **It works without project storage.** With all slots taken the app can't take over the journal and has no
  storage to send a command to. The list then deletes through `kept_copies` directly.
- **Agents may list them, not open or delete them**, for the reasons that hold for versions.
