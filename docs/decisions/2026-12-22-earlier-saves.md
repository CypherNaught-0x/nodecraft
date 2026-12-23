## 2026-12-22 · A save keeps what it replaced, beside the recovery journal

A save publishes by rename, so until now the file's last content was gone the moment a newer one was
written: a person who deleted the wrong cards, saved and closed had no way back. Named versions
don't help with that, since nobody names a state before losing it.

**The replaced file is linked, not copied.** Right before the rename, `NativeStorage` gives the old
file a second name in `earlier-saves/<project file>/` beside the recovery journal. That costs nothing
until the file is replaced, and then the room the old file took. A file on another drive can't be linked;
it is copied up to 512 MiB, and a larger one isn't kept.

**What is kept is bounded.** The last ten saves of each project, then the last of each day for thirty
days, within 5 GiB for a project and 20 GiB for all of them; the oldest go first. Nothing is kept
while the drive has less than 2 GiB free. The folder isn't beside the project file, where a synced or
shared folder would carry it to others.

**It never fails a save.** Anything that goes wrong means no entry. A save that fails after the
file was already replaced keeps the entry, which is then the only copy of what was there.

**The save on the way to one doesn't drop it.** Opening an earlier save asks about unsaved changes, and
Save then adds an entry, which could push out the very one that was chosen. The app holds that entry
first (`Session::hold_earlier_save`): the next save keeps it whatever the limits say, and it is found
even if that save went to another file. After that it counts like any other.

**The list is the folder.** An entry's name holds when it was saved and how many cards and
canvases it has, read from the manifest when it is kept, so listing opens no archive and there
is no index to disagree with the files.

**A link moves the file's change time,** which the check for changes by other programs reads. The storage takes
the new time only if size, modification time and inode are as they were, so neither a save has to
read a large file again nor is somebody else's write missed.

Restoring opens the earlier save as an untitled copy (`file.restore_version`) and never touches the file:
which of the two to keep is the person's choice. Hosts opt in with `keep_earlier_saves`; the browser
and the CLI keep none.
