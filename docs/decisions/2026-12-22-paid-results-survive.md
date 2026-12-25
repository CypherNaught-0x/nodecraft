## 2026-12-22 · Nothing already paid for is lost or bought twice

Amends the records on partial batches (2026-10-20, #480 and #517), resumed runs (2026-10-20,
#508), held results (2026-10-21, #369 and #614) and unresolved charges (2026-10-28, #298).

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
    saved job (as is `answered`), so what an older build saved is read as before. The other way
    round isn't supported: a build from before this change refuses fields it doesn't know, and
    sets such held records, and a journal with jobs in it, aside. Nothing is deleted, but it
    doesn't list them.
    A record's version is now read before the rest, so a later format can be told from damage.
- **A resumed result whose project is closed is held**, like any result that can't be recorded. It
  was asked for again at every launch before, until the provider had deleted it.
- **A paid job the provider accepted is followed until its deadline.** Lost connections, timeouts,
  rate limits and an overloaded provider (HTTP 429 and 503) while polling don't count towards
  giving up; only the job's own deadline, a cancel or the provider's answer about the job ends it.
  The same goes for a job followed after a restart. Free jobs give up as before. A provider without
  a deadline (ComfyUI on your own machine, whose workflows can use paid partner nodes) is given up
  on once it hasn't been reached for as long as a job may run elsewhere, in each of the scheduler's
  attempts (an hour, three times); the job is kept. The queue panel
  says "Couldn't check on it, retrying" meanwhile, no longer that the connection was lost.
- **A job that failed here but not at the provider is kept, for every provider.** The host keeps
  its handle and a digest of what was asked (`JobRequest`). A later run of the same card that asks
  for the same thing follows that job: nothing is sent, so it doesn't matter whether the provider
  honours idempotency keys. Seeds drawn for the run aren't part of the digest; the later run takes
  the earlier job's seeds, so the recorded settings are the ones the result was made with.
  - Paid ones with something to follow are saved in the journal and followed at the next launch,
    for at most `MAX_PARKED_LAUNCHES` launches, like jobs whose project isn't opened.
  - With no handle (the reply to the submit was lost), the job is sent again under its old key,
    and only to a provider that answers a known key with the job it already has
    (`retry_ambiguous_submit`). At any other provider it is bought again, with its own charge.
  - A provider that turns such a resend away (too many requests, a model it has switched off)
    proves only that this request bought nothing. It says nothing about the job sent before, so
    that job, or the key in its partial result, is kept and its charge stays unresolved. The same
    goes for a run that ends before it asks. The card counts as possibly charged throughout.
  - A stop settles nothing on its own. A job stopped before it was sent again, or before any reply
    came, keeps its old key and seeds: its provider wasn't asked to stop anything, so what it has
    under that key is as it was. A batch item's partial result records it as failed rather than
    cancelled, since only those have keys. A job that ended after its provider took the stop
    ([decision](2026-12-22-a-cancel-never-drops-a-result.md)), or a failure it reported, is what
    gives the next run a new key.
    The same goes across a restart: a request that was stopped before any reply came is not sent
    again by itself, but it stays in the journal, so the card's next run asks for it under its old
    key. It stays until a person decides its charge, also when its model has no known price and the
    usage log has no charge to show for it. A launch that finds its project open and its provider set
    up keeps it on purpose, so only launches in a row without either count towards
    `MAX_PARKED_LAUNCHES`. It is shown as stopped once, not at every launch: the
    journal says which jobs have been shown to end (`ended`), whatever their charge says. A job the provider accepted, whose stop
    can't be delivered after a restart (no connection, an overload), stays in the journal by its
    handle: the card's next run follows it, and each launch until then asks for the stop again.
  - An answer that can't be used, or that is too large to fetch, is asked for once more, then the job
    is bought again.
  - Some results never come: a download link expired, or the key now belongs to another account.
    After `MAX_ANSWERS` (5) runs or launches in which the provider answered without giving the
    result, the job is let go, and its card says that the next run buys a new one. Not reaching
    the provider doesn't count, nor does a rate limit or an overload, since they say nothing about
    the job: such a job stays bounded by the launches above, and a person can decide its charge.
    The count is saved with the job, so restarting doesn't start it over.
  - This replaces the per-session list of 256 handles that only batches used, and #517's rule that
    a job a key-ignoring provider had accepted was bought again.
  - A person can decide the charge of a kept job whenever nothing is following it. That lets go of
    the job, in the journal too, so its card's next run buys a new one. That holds for a batch
    item as well: its partial result still has the key the job went under, but a key with a
    recorded decision isn't sent again, and the item gets one of its own. Refusing the decision for
    as long as a job was kept, as #298 did for handles kept in memory, would hold a charge whose
    result can never be fetched against the budgets for good.
- **A card isn't run again while its job from the last session is being followed.** A run that asks
  for the same thing fails without sending anything and says so. Its result arrives on its own;
  cancelling that job in the queue panel allows a new one. Taking the job over instead would mean
  moving it, its reservation and its reports between two runners.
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
