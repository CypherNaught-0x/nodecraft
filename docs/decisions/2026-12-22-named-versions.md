## 2026-12-22 · Named versions live in the project, as states that name their media

A person exploring wants to go back to how a project was on Tuesday, for the same reason they branch a
card: without a drawer full of `final-2.ncraft` files, each a full copy of the media.

**A version is a record and one asset.** `Project.versions` holds each version's name, note, time,
size and the hash of its *state*: the project's graph and skills as JSON, stored content-addressed like
a media file. The record also lists the media the state names. Media is therefore held once however
many versions show it, and a version costs the graph's JSON. The state is outside the manifest, which
is read at every open and limited to 4 MiB, and is read back only when a version is opened, compared or
restored. A project keeps at most 64.

**What a version names is the project's.** `Version::assets` counts wherever the project's own assets
are counted: saving, the recovery journal, `project.remove_unused_media`, undo's retention and the
presence check at open. So cleaning up never takes what a version needs, and deleting the version lets it
go at the next save. A state is checked like a file from a stranger: it may name only media its record
listed.

**Files with versions have their own number.** A build from before versions would open such a file, know
nothing of them and drop them at its next save. Files that hold versions are therefore written with
manifest version 5, which those builds refuse as needing a newer NodeCraft; every other file keeps 3 or
4, and one whose versions are all deleted goes back to it. The next change of the graph's shape takes 6.

**Keeping, restoring and deleting are edits.** They go through changesets, so they undo and are
journalled. Restoring diffs the present against the version and applies it as one step, after keeping
the present as "Before restoring …", because undo ends when the project closes. When a version already holds the
present, no second one is made. A restore too large for one step is refused and says to open the
version as a copy.

**A card put back says nothing about a later run.** What a card says about its last run was about what it
asked for then. Once a version is restored or opened, a failure or a stop is let go of when the card no
longer holds what it held at its end. What was or may have been billed stays said.

**A copy is unsaved and keeps the project's identity,** as Save As does: the spending total and the
jobs of the project go with it. It carries no versions, so it is an ordinary file again. It may be the
only place its state is in, so it is never taken for a project nobody has touched: opening something else
asks, and its recovery checkpoint counts as unsaved work from the first moment, so quitting or a crash
leaves it to be offered at the next start. Copies of earlier saves and recovery copies are the same.

**They aren't shared.** A project shared live sends neither the versions nor their states: what someone
kept may hold what they removed before sharing. A file sent as a copy does hold them. What a restore brings
back while the project is shared is private ([share links](2026-12-24-share-links-in-the-panel.md)).
Agents may keep, compare and restore versions; deleting and opening one are a person's.
