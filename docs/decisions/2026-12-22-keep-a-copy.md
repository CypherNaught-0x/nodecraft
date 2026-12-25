## 2026-12-22 · A joined project can be kept as a copy

A joined window holds the project in memory only, so closing it lost it.

- **`file.save_copy {path, overwrite?, background?}`** writes the project with its media through
  the same archive writer as a save. The session keeps its own file and its unsaved changes, and
  the command refuses that file as its target. It writes anywhere on the machine, so it is human
  only.
- **Asked when it would be lost:** when the sharing ends, and when the window is about to close, if
  the project changed since the last copy. Closing waits for the answer, and for the copy.
- **For whoever may edit.** A link to view or discuss doesn't let its holder save a copy, also after
  the sharing has ended, for which what the relay last said counts when it ends without a
  connection. That is a courtesy to whoever shared, not a lock: what a screen shows can be copied.
- **Files still on their way are said.** The copy is the project as this window has it; cards
  whose files hadn't come aren't in it yet, and the question says how many are missing.
- **Not here:** turning the joined window into one with that file open. Open the copy for that.
