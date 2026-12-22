## 2026-12-22 · Unused project locks are swept, by way of a second folder

Every project and folder ever opened left an empty file in `project-locks-v1`, never removed because
unlinking a lock file is a race: one process can open the file, another unlink it, and a third create
a new one, and then two hold "the" lock. Tests wrote there too, and one developer's folder reached
415,000 files.

**The rules.** The lock of a project is the operating system's lock on the file *at its name*.

1. Only a process that holds a file's lock, and has checked that the file it holds is the one at that
   name, may move or remove it.
2. A process that takes a lock makes the same check afterwards and starts again if it fails. So
   between processes with these rules, no two hold one project, whatever the timing.
3. Versions before this one don't make the check. A file they opened just before it was moved is
   locked just after, in the belief that it is the lock. So the sweep doesn't delete a file but renames
   it, locked, to `project-locks-v1-retired`. Taking a project's lock includes taking the retired file
   of that name, if there is one. A retired file is deleted once it is ten minutes old and nobody
   holds it.

What this leaves: an older version stalled for over ten minutes between its open and lock calls; and
*two* older copies opening the same project at once, one of them caught in the microseconds in which
its lock file, unused for a day, was moved. In both, the save's check for a file changed since it was
read still refuses to replace the other's work. Neither can happen between current versions.

**Rejected.** A new folder for new versions would have to take the old lock as well for as long as
an older version may run, so it would keep creating the files it was meant to retire. A fixed number
of hashed slots makes unrelated projects exclude each other and has the same problem. Unlinking a file
and holding it for the grace needs a file handle for each of hundreds of thousands of files.

**The sweep** starts ten seconds after the app, on its own thread. It reads the folder as a stream,
handles 32 files at a time and rests in between, and checks for a stop before each, so quitting waits
for one file at most. What it didn't reach, the next launch takes. Only empty regular files with a name
NodeCraft gives, neither taken nor released for a day, are touched; locking a file and releasing it
date it. Older versions don't date theirs, so what they use counts from when it was made.

**Tests and tools stay out of the profile.** `NativeStorage::new` keeps locks beside its journal. Only
the desktop app passes the shared folder (`with_locks`), and only when `NODECRAFT_CONFIG_DIR` isn't
set. Such a profile no longer sees the locks of windows outside it, or of older versions; the check on
save covers that. Portable copies keep using the shared folder: they open the same projects.

**Cut-off writes.** A crash during an atomic write leaves `.<name>.<pid>-<n>.craft_tmp`, for a
recovery journal as large as the project. The journal's own are removed when its lock is taken, since
nobody else can be writing it. The sweep removes others in the settings folder after a day. Kept copies
of unsaved work are not touched: their number is capped at 99, and only the person deletes them.
