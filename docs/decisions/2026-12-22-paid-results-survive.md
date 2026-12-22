## 2026-12-22 · Nothing already paid for is lost or bought twice

Amends the records on partial batches (2026-10-20, #480 and #517), resumed runs (2026-10-20,
#508) and held results (2026-10-21, #369 and #614).

- **A finished job of an unfinished step is on disk before its handle goes.** The jobs of a batch,
  of several variations or of a technique finish at different times, and their results stay in
  memory until the step is recorded. Each is now also written to the held store as a *spare*: a
  held record with a `part` (its run, step and job). Spares aren't listed. They go once the step
  is recorded, or is held under a record of its own. A quit or a crash in between leaves them, and
  the next launch puts one step's spares back together as one held result, in job order. A
  variation can be recorded alone, so it is held alone.
  - A finished job's provider handle stays in the run journal until its spare is written, and for
    as long as the step runs when it can't be (no room, a full disk). A restart then asks the
    provider again.
  - Spares may take half of the held store, those of free work a quarter. A finished job whose
    spare finds no room can still be asked for by its handle, but a held result has nothing else,
    so it gets the rest. So does the spare of a paid job that was answered at once and has no
    handle. A held result that found no room is tried again when a record goes, and at a quit.
  - Held records name the keys their jobs were sent under (`sent`), so a result that is both saved
    and still followed after a crash is held or recorded once.
  - `part` and `sent` are optional fields of record version 1, and `request` (below) one of a
    saved job, so what an older build saved is read as before. The other way round isn't
    supported: a build from before this change refuses fields it doesn't know, and sets such held
    records, and a journal with jobs in it, aside. Nothing is deleted, but it doesn't list them.
    A record's version is now read before the rest, so a later format can be told from damage.
- **A resumed result whose project is closed is held**, like any result that can't be recorded. It
  was asked for again at every launch before, until the provider had deleted it.
- **A paid job the provider accepted is followed until its deadline.** Lost connections and
  timeouts while polling don't count towards giving up; only the job's own deadline, a cancel or
  the provider's answer ends it. Free jobs give up as before.
- **A job that failed here but not at the provider is kept, for every provider.** The host keeps
  its handle and a digest of what was asked (`JobRequest`). A later run of the same card that asks
  for the same thing follows that job: nothing is sent, so it doesn't matter whether the provider
  honours idempotency keys. Seeds drawn for the run aren't part of the digest; the later run takes
  the earlier job's seeds, so the recorded settings are the ones the result was made with.
  - Paid ones with something to follow are saved in the journal and followed at the next launch.
    They no longer count down launches.
  - With no handle (the reply to the submit was lost), the job is sent again under its old key,
    and only to a provider that answers a known key with the job it already has
    (`retry_ambiguous_submit`). At any other provider it is bought again, with its own charge.
  - An answer that can't be used is asked for once more, then the job is bought again.
  - This replaces the per-session list of 256 handles that only batches used, and #517's rule that
    a job a key-ignoring provider had accepted was bought again.
  - An unresolved charge the host can still follow can't be decided by hand meanwhile.
- **Headless hosts give held results back.** `RunHost::headless` is for hosts nobody can open a
  queue panel on. Their caller takes the held results after each run and lets go of them. The CLI
  writes them beside the exported files, and `serve` lists them on the run. The CLI keeps no
  journal, so it can't follow a job after it exits; its messages say to look in the provider
  account instead of to run the card again.
- **A deadline doesn't discard what finished.** `batch` and `serve` report `timed_out` with the
  steps, files and held results so far. A failed `serve` run lists its outputs, and they can be
  fetched. The status stays `failed`, so no client mistakes it for a complete result.
- **One run host per batch row, on one shared budget.** Rows share canvas and node ids, so a job
  that outlived its row on a shared host could be recorded on the next row's card.
