## 2026-12-22 · Save and Recover never silently replace newer work

Three paths could put older work over newer without a word: saving over a project file that a sync
client, another machine or another program had changed; recovering an old copy at a file saved since;
and an agent editing the document behind the recovery question. In the browser, a save the browser
then failed to write left nothing to recover.

**A save compares the file with what the session last saw.**

- Native storage keeps a baseline per destination: size, times, file identity and BLAKE3 digest, from
  the open or save that produced it. If the metadata is unchanged, nothing is read. If it moved, the
  file is hashed, and only different content is a conflict: sync clients touch times without changing
  bytes. The check runs before the write and its metadata again just before the file is replaced. A
  program that writes in the moment between that and the rename can still be overwritten.
- The refusal is a `Conflict` error that writes nothing, recognised by `is_changed_on_disk`. A caller
  gets past it only with `overwrite: true` on `file.save` or `file.save_as`, for that one save. The
  window asks: save a copy (Enter), save anyway, reload, or cancel.
- A deleted file isn't a conflict: saving writes it again. Save As to a *different* existing file is
  unchanged; the picker asks there, and a programmatic caller named that path.

**Recovered work carries its baseline and its ancestry.** This replaces "remove only the selected copy
once saved" in the record of 2026-10-19 on recovery copies (#450) with "remove the selected copy and
its recorded ancestors"; the rest of that record stands.

- `<journal>.origin` holds the baseline of the recorded project file and the kept copies this session's
  work was recovered from. It goes with the journal when the journal is kept aside, as `.location`
  does. A copy is named by slot, size and time, and matches only while all three do, so a reused slot
  is never taken for an ancestor.
- Saving recovered work removes every recorded ancestor that still matches. Discarding removes only
  the copy asked about. Unrelated copies stay, as before.
- Work goes back to its file only while the file is unchanged (or gone). Otherwise it is recovered
  untitled, so a save has to name a place. A file replaced while the question is open is noticed at
  the click. A copy with no recorded baseline is judged by dates, and only when it is the last
  session's own; an earlier one is recovered untitled.
- The question gives the date of both versions and never calls an older copy last time's work. For
  work that was never saved, the second answer is "Discard these changes", since there is no last
  save. A kept copy has the modification time of the journal it was made from.

**The question holds the session.** `Session::hold_for_recovery` refuses everything but reads, as
`Busy`, on the one path every surface dispatches through. The window lifts it to carry out the answer
and puts it back if that fails.

**"Untouched" comes from the revision.** `Session::untouched` compares the revision with the one the
document was adopted at. Undo history alone missed edits that arrived from other people in a shared
project, whose journal was then deleted at quit. An edit undone locally still counts as touched, since
it can be redone.

**An unreadable copy is said once.** When a replay proves a copy can't be read, `<copy>.unreadable`
records it with the app's version, and later launches skip the copy without reading it; an update tries
it once more. A cancel, a full drive or an I/O error never marks a copy. The copy stays, in its slot,
until the person deletes it; the question offers that and shows the file in its folder.

**In the browser, a save's checkpoint is held until the file is written** (extends the record of
2026-10-22 on browser recovery, #717). The hold lands in the same batch as the checkpoint, and is let go
only when the write reports success, and only if no later checkpoint has been held since. A page closed
in between offers work that did reach its file, which is harmless. The browser can't yet tell that a
picked file was changed by something else.

A new desktop-only dependency, `chrono` (MIT or Apache-2.0, `clock` and `std` features only), writes
dates in the person's time zone: the standard library can't. The browser uses its own `Date`.
