## 2026-12-22 · Save and Recover never silently replace newer work

Three paths could put older work over newer without a word: saving over a project file that a sync
client, another machine or another program had changed; recovering an old copy at a file saved since;
and an agent editing the document behind the recovery question. In the browser, a save the browser
then failed to write left nothing to recover.

**A save compares the file with what the session last saw.**

- Native storage keeps a baseline per destination: size, times, file identity and BLAKE3 digest,
  from the open or save that produced it. If the metadata is unchanged, nothing is read. If it
  moved, the file is hashed, and only different content is a conflict: sync clients touch times
  without changing bytes. A file without a usable modification time (none, or before 1970) is hashed
  every time, and so is another file that a link in the location leads to now: on Windows, where no
  inode is compared, its size and time could be equal by chance. The check runs before the write and
  again, the same way, immediately before the rename that replaces the file: after the new archive
  is synced to the disk, which takes seconds for a large one, and before every retry of a rename
  that found the file locked (Windows). A program that writes in the moment between that look and
  the rename can still be overwritten; no portable call closes it. So can one that writes just as
  many bytes in the same tick of the system's clock (up to some 16 ms) as this window's own write or
  read: reading the whole file at every look would close that, and leave far more time before the
  rename.
- The refusal is a `Conflict` error that writes nothing, recognised by `is_changed_on_disk`. A caller
  gets past it only with `overwrite: true` on `file.save` or `file.save_as`, for that one save. The
  window asks: save a copy (Enter), save anyway, reload, or cancel.
- The project's own file is the one its location leads to. When a link in that location now leads to
  another file, saving is a conflict unless that file holds the same bytes: nobody chose it.
- The question is about the project as it is when answered, so an edit that arrives from someone
  sharing it doesn't take the question away. Opening another project does. The same goes for the file
  picker of any save: the file gets the project as it is once a place is chosen.
- A deleted file isn't a conflict: saving writes it again. Save As to a *different* existing file is
  unchanged; the picker asks there, and a programmatic caller named that path.

**Recovered work carries its baseline and its ancestry.** This replaces "remove only the selected copy
once saved" in the record of 2026-10-19 on recovery copies (#450) with "remove the selected copy and
its recorded ancestors"; the rest of that record stands.

- `<journal>.origin` holds the baseline of the recorded project file and the kept copies this session's
  work was recovered from. It goes with the journal when the journal is kept aside, as `.location`
  does. A copy is named by slot, size and time, and matches only while all three do, so a reused slot
  is never taken for an ancestor.
- The record names the journal's checkpoint, and nothing in it is believed for a journal with another
  one. Every open, save and recovery starts a checkpoint identified by its content, so a record left
  behind by a failed or interrupted write can't send this work to the earlier project's file, or
  release that project's copies. (The project's id wouldn't do: a Save As copy shares it.) The work is recovered untitled
  then, and the question says the file isn't known. A failed write is tried again after 1 second,
  then less often, up to once a minute. It also empties the record from before: two project files
  with the same bytes have the same checkpoint, so that record would still vouch for the other one.
- `.origin` is written before `.location` and is the authority on the file. `.location` alone is
  believed only where there is no `.origin`, as in a folder from an earlier version.
- Saving recovered work removes every recorded ancestor that still matches. Discarding removes only
  the copy asked about. Unrelated copies stay, as before.
- Work goes back to its file only while the file is unchanged (or gone). Otherwise it is recovered
  untitled, so a save has to name a place. A file replaced while the question is open is noticed at
  the click. A copy with no recorded baseline is judged by dates, and only when it is the last
  session's own; an earlier one is recovered untitled.
- The question gives the date of both versions and never calls an older copy last time's work. For
  work that was never saved, the second answer is "Discard these changes", since there is no last
  save. The same goes for work whose file isn't there now. That may only mean a disconnected drive,
  so the question says so instead of claiming there is no saved version, and it looks at the file
  again every 2 seconds, on a thread of its own, and follows what it finds. "Discard these changes"
  stands apart at the far end, so it never takes the place of an answer that has just gone away
  under the pointer. Once a last save has failed to open, the question offers discarding as a third
  answer, so a file that never opens can't hold every launch. A kept copy has the modification time
  of the journal it was made from.

**The question holds the session.** `Session::hold_for_recovery` refuses everything but reads, as
`Busy`, on the one path every surface dispatches through. The window lifts it to carry out the answer
and puts it back if that fails.

**"Untouched" comes from the revision.** `Session::untouched` compares the revision with the one the
document was adopted at. Undo history alone missed edits that arrived from other people in a shared
project, whose journal was then deleted at quit. An edit undone locally still counts as touched, since
it can be redone. Someone joining a shared project starts untouched with what they take in at first;
everything that arrives later, cards that waited for their images included, counts as work.

**An unreadable copy is said once.** When a replay proves a copy can't be read, `<copy>.unreadable`
records it with the app's version, and later launches skip the copy without reading it; an update tries
it once more. A cancel, a full drive or an I/O error never marks a copy. The copy stays, in its slot,
until the person deletes it; the question offers that and shows the file in its folder.

**In the browser, a save's checkpoint is held until the file is written** (extends the record of
2026-10-22 on browser recovery, #717). The hold lands in the same batch as the checkpoint, and is let go
only when the write reports success, and only if no later checkpoint has been held since. A page closed
in between offers work that did reach its file, which is harmless. The browser can't yet tell that a
picked file was changed by something else.

A new desktop-only dependency, `jiff` (MIT, only its system-zone and zone-table features), writes
dates in the person's time zone: the standard library can't. The browser uses its own `Date`.
