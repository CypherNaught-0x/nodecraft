## 2026-12-24 · A read-only project says why, and what the system didn't say isn't guessed (#1241)

When the system refused a project's lock file for good, the project opened read-only and nothing said
why, in the window, in the log or to a program.

- **The reason travels with the access.** `ProjectAccess::ReadOnly` can't be made without one, so no
  storage can leave it out. It is typed data: programs get a code, people a sentence made from it.
- **Only what the answer tells apart.** Windows answers "access denied" for a missing permission and
  for a file that is being deleted while something still has it open. Both are `denied`, and the
  advice names both. Anything not known by its kind is `other`, with the system's number.
- **The advice has to work.** Save as needs a lock file in the same folder, so where that folder or its
  disk is the trouble the advice is Save a copy, which writes a file of its own without one. A lock file
  that opens but can't be locked, with an answer that names neither another holder nor a permission, is
  the disk's trouble (a network folder without locks), so it counts as that of every project.
- **One second for all lock files of an open or a save,** not for each. Only the time spent on refusals
  counts, not that spent waiting for another holder, so a wait for a busy folder doesn't use up what a
  scanner's moment needs. A save to a new file takes that file's lock once it is written, with a second
  of its own: the project shouldn't be read-only because the time went before. The recovery journal's
  own lock file is waited for in the same way.
- **A refusal is never taken for another window, or for nobody.** Checking that a lock file is still at
  its name could be refused as well; that counted as "open in another window" once the time was up. It
  is a refusal now, and the project read-only. A journal whose lock the system can't give was said to
  be in use by another window, which offered to bring forward one that isn't there.
- **The log has the reason and not the project**: a warning, or a plain line where somebody marked the
  file or folder or the disk is read-only. The path would be cut out in any case.
- **The notice stays until it is read** when something is wrong, and goes when another project, or a
  file that can be written, takes the place of this one. The project bar and its menu say it as long as
  it is so.

A read-only project isn't tried again by itself: another window may have written it in between, so it
is opened again, which reads it anew.
