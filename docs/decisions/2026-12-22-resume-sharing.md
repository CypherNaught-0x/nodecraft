## 2026-12-22 · A project can be shared again in the room it was in

Restarting meant a new room and a new link for everyone. `share.resume` goes back into the last
one.

- **What both sides last agreed on is the point.** Joining the room as if new would put this side's
  old values back over what others did since. So the last state both had is kept, as the document
  and the project it stood for. On resuming, what changed here since is a change made here, and
  everything else is theirs.
- **Kept as of a save.** A project file goes on from its last save, so what was agreed is kept when
  the project is saved, and not in between.
- **What is kept is what the file holds.** Others go on editing while a file is written. What they
  send meanwhile waits until the save is kept with the room, so the record never holds a change the
  file lacks: on resuming, that would be sent out as one undone here. A file asked for by resuming
  while a save is still being written stays the one on record until the room is open.
- **Only the file it goes with.** The record names the file the project was last saved as, by a hash
  of its bytes (`Session::saved_file`), and follows it when it is saved again without being shared.
  Going back is offered from that file alone. A project recovered after a crash holds what others
  did since the save, and an older copy lacks it: compared with the record, both would send that
  out as changes made here and undo theirs. The panel then says why, and offers a new room; opening
  the file last saved still goes back. It also covers a record that couldn't be written after the
  file was, or an app stopped between the two.
- **Outside the project file**, which people send to others: the settings folder's `shared-rooms/`
  holds the relay, the share links by their hashes and what was agreed, one record per project id,
  at most 64. The room id lets anyone in as the owner, so it goes to the system's keychain and
  nowhere else. The record doesn't hold it, and is checked against it when read.
- **One room per project,** the last one shared from here. A new room takes its place once the
  relay has let this window in, and what the old room holds stays on its relay until that forgets
  it. Whoever has an old link meets nobody new there.
- **Only a window that shared** can resume. Who joined uses the link again.
- **A record that is missing, damaged or without its key** is refused with words that point to a
  new room. A relay that kept nothing takes the project from here as it is now.
- **Known limits.** Work recovered after a crash isn't resumed even when nobody else changed
  anything: what others did isn't told apart in it. The browser resumes only until the page is
  closed.
