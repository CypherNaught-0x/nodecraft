## 2026-12-22 · Media is packed and sealed beside the editor, and the limits are shown

A project holds at most 1,024 media files, with what undo keeps, in at most 32 open backing files.
All the work this takes used to happen inside whichever call hit it, on the UI thread: the 25th import
made the next edit copy all of the project's media, a new file was read four times to reach the
recovery journal, and a paid result was copied and synced between two frames. The limits themselves
appeared only as refusals, some of them after a model had been paid.

**Packing a few at a time, beside the editor.** Once 24 of the 32
backing files are in use and two seconds have passed without a new one, a thread of its own packs
them. Only files of similar size are joined, and a large pack is left alone until
what would join it is about as large, so each byte is rewritten a few times over a session and not at
every pack. It holds neither the operation lock nor the staging gate while it copies. Only an import
that finds 30 files in use still packs by itself, first. A pack writes its copy before the files it
replaces go, so the thread leaves it until the disk has room for the copy and 1 GiB more: an edit
that finds the disk full breaks the recovery journal until the next save.

**Results are sealed on threads of their own.** `AssetStore::seal_aside` copies, hashes and
syncs a result without the operation lock or the staging gate, so nothing else is told that storage is
busy. It waits for a pack only when there is no room for one more file, and cancelling ends the wait.
The last of the open files is left for a pack, which needs one itself. That pack may use the 1 GiB
too; if the disk has no room even so, the result is held with a message that says how much to free.
Each result gets a thread for this: the run host's runtime has two, which poll every other job. The
pump only adopts receipts. This covers model results of any size and the images and
videos local actions make. A small result whose sealing fails is still taken in by the pump: a full
disk must not lose what was paid for.

**An appended file is read once.** A journal frame starts with the hash of its body, which took a pass
over the media of its own. The body is now hashed as it is written and the hash filled in after
it. Until then it is zero, which no body hashes to, so a frame cut off anywhere is a torn tail, as
before, and the format is unchanged.

**Room is checked before paying.** `run.quote` refuses a run whose media would not fit, counting
what runs in progress still bring. It knows how many files a run makes at least but not how
large they will be, and takes 256 KiB for each. The quote says it in `no_room`, apart from the
budgets in `blocks`, since raising a budget doesn't help. So a run can still end with a result that finds no
room; that one is held, not lost.

**The limits are shown, and unused media can go.** `project.storage` and the Project storage panel
show each limit, and from 80% the window title and the File entry say so. `project.remove_unused_media`
drops what only undo and redo keep, together with the steps that need it and the steps behind them:
history is a stack, so nothing behind a missing step could be reached. It is human-only and asks
for `confirm`, since it can't be undone. It is refused while a run is waiting or going: the results of
a step's first jobs are in the project, on no card, until its last job ends, and taking them would
make the paid step fail to record.

**Not changed: the 1,024-file limit.** It is part of the file format's admission rules, so raising
it needs a format version that older builds refuse. That is a change of its own.
