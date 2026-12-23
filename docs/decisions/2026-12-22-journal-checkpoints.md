## 2026-12-22 · A long recovery journal is replaced by a checkpoint while the project stays unsaved

Every edit adds a frame to the recovery journal, and only a save took frames away. A day of work
without a save left thousands to replay after a crash, media that were deleted long ago, and a ledger
of recorded media that could fill up and refuse edits until the next save.

**The host has it shortened in a pause.** `Session::recovery_wants_checkpoint` says when it is worth
it: after 1,000 edits, and 1,000 more for each GiB the checkpoint would take to write; when the frames
take 64 MiB (16 MiB in the browser) and at least half as much as the checkpoint; or when the ledger is
three quarters full and has grown by a sixteenth of its limit, or half of what was left, since the last
checkpoint. The project's own media are in every checkpoint, so without that a project that nearly fills
the ledger by itself would be written again and again for nothing. The app calls `compact_recovery` once nothing has changed for twenty seconds and no
run is going. The project file isn't written, and the project stays as unsaved as it was.

**It never holds anything up.** It runs on the save runner and is no file operation: nothing shows,
and nothing is refused because of it. An edit, a save, an open or quitting cancels it and goes on;
that costs the step it is in, not the whole write. The browser, which has no threads, does it on the spot;
its projects are at most 48 MiB.

**A checkpoint of unsaved work says so in the same write.** A journal of only a checkpoint is one
of saved work, and a launch offers nothing back from it. So such a checkpoint is written together with
one frame that changes nothing and has a `holds` count, the changes since the last save. Written in
one file and renamed into place, there is no moment at which a crash would find unsaved work that looks
saved. A NodeCraft that doesn't know `holds` counts that frame as one change and offers the work all
the same, so no new journal version is needed.

A failed attempt leaves the journal as it was, and isn't repeated before 200 more edits. The record
beside the journal that names the project file is written a frame after the new checkpoint; a crash
in between recovers the work as an untitled project, which replaces nothing.
