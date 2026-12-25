## 2026-12-22 · A new project in the same window, and canvases as commands (#1226)

**A new project is a new identity.** `file.new` puts the project a first start shows
(`engine::starter`) in place of the open one, unsaved and without a file, with a random project id.
Budgets, saved jobs, held results and unsettled charges are kept by project id, so all of them stay with
the project they belong to. A run that is still going isn't stopped: it was paid for, and its results are
held for its own project until that one is opened again. Undo starts over, and the recovery checkpoint is
the new project's from the first moment.

**It asks as Open does, and only the window asks.** The command refuses unsaved changes with a conflict
unless `discard_dirty` says so, and never opens a dialog. It is one of the commands only a person runs:
it closes the project the person has open. Being shared live is said before it ends.
A Technique being filled in to publish is in no file, so a new or opened project waits until it is published or cancelled, as
for a shader that isn't applied. It is not a third thing to discard in the question: that would lose it by a button about
something else. The same holds for one set aside because its canvas was removed. When that canvas is back, the notice's
**Show it** opens it there; when it isn't, there is nothing to show it on, and the notice offers **Discard it** instead. Nothing
typed goes without one of these. Recent projects, a kept version, the project of a restored backup and reloading a file that
something else changed ask the same (`ready_to_leave`). The browser asks once more when a chosen file arrives, because the page can be used
while its file field is open; the file isn't kept then and is chosen again.
A program that needs an empty project starts a session of its own.

**Canvases are changed by commands.** `canvas.create`, `canvas.rename`, `canvas.duplicate` and
`canvas.remove` are one undo step each and are open to agents, because undo takes every one of them
back. Sheets are canvases, so all but the first work on them too; `sheet.create` and `sheet.rename` stay.

The Sheets panel is the Canvases panel, with sheets in the same list. Its place in the dock and its command
(`view.sheets`) keep their ids, so a kept layout and scripts go on working, and the palette still finds "Sheets".
Removing asks nothing, since undo takes it back; the notice's Undo button only undoes that removal. "Import folder…" moved into the
project menu's "Copies and backups", which made the room for New project in a window 720 high.

**New canvases are roomy, copies are as they were.** A canvas made here and a new project's first one let every card be
as tall as what it shows ([card heights](2026-12-22-cards-as-tall-as-what-they-show.md)): nothing was arranged on them yet. A copy
keeps the setting of its original, since its cards stand where they stood there, and an undone removal brings it back with
the rest. A sheet is shown as a table, where it makes no difference.

**A copy owes nothing to its original.** Everything on it gets an id derived from the copy's id, in the
order of the old ids, because rows, wires at one place and mentions fall back on that order. An id written
in a text (an `@mention`, a deck's or a layer's source, the settings a result was made with) is replaced
when it names something on the copied canvas, and left alone when it doesn't. Results come along as
history, naming the same media, and one that was up to date stays so: its recipe is recorded again, since
the recipe holds the mentions' ids. Not copied are runs, queued jobs and held results, and the keys a partly
failed result keeps for jobs that may have been charged. Two cards holding one key would ask a provider for
one job twice; running such an item on the copy is therefore a new purchase, and stays free on the original.
The keys a result's own charges are found by stay behind too: what the original cost isn't the copy's cost
([result details](2026-12-22-show-and-reuse-settings.md)).
Nor is the copy a source: Techniques name the canvas they were published from, which is the original
([publishing](2026-12-22-publishing-a-technique.md)), so publishing the copy starts a Technique of its own.

**What a removal refuses, undo couldn't put right.** A canvas stays while a run goes there, while a job of
an earlier session is followed for it and while results are held for it, since what was paid for would have
nowhere to go. That holds for every step made here that would take the canvas away, whichever command makes it:
undoing a copy, redoing a removal and restoring a version from before the canvas are refused with the same
reason, and work again once nothing is under way there. (What someone sharing the project removes is taken in all
the same, or the copies would differ; a result that then has no canvas is held.) It stays when it is the last plain canvas. A Technique version stays while a card on any canvas
uses it; one nothing uses becomes a stub, exactly as `technique.remove` makes it. A plain canvas a Technique
was published from may go: the version is a copy of its own. What was being filled in to publish from a removed canvas is
kept for as long as the project is open, and comes back with the canvas. The notice says both. It takes the place of a publish panel
nobody changed when the person goes back to that canvas. Another panel being filled in, one open for another canvas or an
editor stays, and a notice says that this one waits. A canvas too large for one undo step
(16 MiB) is neither removed nor copied, rather than changed for good without a word.

**Only the person's own undo moves their view.** When the open canvas goes, the window shows another. When it comes
back by an undo or redo made in that window, it is opened again. When someone else or an agent brings it back, or
something is typed and not yet applied or an editor is open, the view stays where it is and a notice offers **Open**:
the canvas can return long after, and changing canvases closes editors and drops unapplied text.

**What a share link allowed ends with its project.** A new project or an opened file is the person's own, also when
a view-only session had ended before.

**Shared live, the last canvas can still go.** Two people may each remove one of the last two canvases
at once. Both removals are valid where they are made, and refusing one on arrival would leave the two
copies different. The project then has none; every window says so and offers a new one.

**The limit of 64 stays, and spent stubs make room.** The limit guards every reader of the format, and
raising it would give files older builds refuse. The stub of a removed Technique version only holds its
number, so that the next version doesn't take it again. When a command needs room (a new canvas,
sheet, copy, Technique version or template), stubs go in the same undo step, and only those that:

- are older than another version of the same Technique in the project, which holds the numbering, and
- no card names; one that does says "removed" because of its stub, and an older file or a pasted card
  may hold such a card.

They are never cleaned up at open or in the background, so a file nobody changes is not changed, and any
build that knows Techniques reads the result. Undo goes back through the step that took the stubs before it
reaches the one that removed their version. While a project is shared live nothing is cleaned up
(`canvas_cmds::SharedLive`), because someone else's undo may still bring that version back into its stub's
place. A named version kept before holds its own state, stubs included.
A Technique all of whose versions are removed keeps its last stub.
