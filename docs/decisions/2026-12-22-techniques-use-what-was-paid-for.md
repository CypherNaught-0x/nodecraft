## 2026-12-22 · A technique's next run uses what the last one paid for (#1239)

- **What was wrong.** A technique that finished only some items of a batch recorded those, and said
  nothing about the rest: what its first steps had already made for the other items, and been paid
  for, was dropped. One that failed as a whole held such results, but running it again bought them
  anew.
- **Nothing paid for is dropped.** A result that a card inside a technique gave, and that no recorded
  item was made from, is held: when the run stops at its limit, a later step fails, a job or the run
  is cancelled, or the app quits. It carries which batch items it was made for and what exactly was
  asked for. The limit on how many results are held is the same as for any other: once it is reached,
  nothing that costs something is sent.
- **The next run uses it.** When a job of the technique would ask the same provider for exactly the
  same, for the same inner card (the request's digest, and the plugin's grant where one is used), it
  gets the held result. Nothing is sent and nothing is charged, and `run.jobs` says `paid_before`.
  One held for the same item goes first. If anything it was made from changed, it isn't used and
  stays held.
- **Lent, not taken.** While a run has it, a held result stays held and on disk, and can't be kept,
  placed or discarded (`pending: "use"`). It is let go of once the item it went into is recorded. If
  that never happens, it is free again. One that can't be used for a reason of its own (its files
  can't be read, say) is given back with that reason and isn't tried again.
- **The recorded result still names every call** behind it with its cost, those of the earlier run
  too: a recipe says whether it belongs to a technique (`ResumeRecipe::technique`), and one saved
  before that was recorded never claims a complete cost.
- **After a restart** an item goes on its card by itself where the technique gives exactly what one
  step makes. What the steps before it gave for that item is then let go of too.
- **A price doesn't count on it.** Quotes and spending caps count such a job at its full price, and
  the price dialog says that a paid result waits: whether a request is exactly the same is known only
  once the steps before it have run. So a quote is the most it costs, never too little.
- **Only what is known to be a technique's.** The journal entry of a job says whether it is of a card
  inside a technique (`technique`, with its batch item), written only for those. An entry saved before
  that is judged by its recipe, and without one by the card it is for, while its project is open and
  the card is there. If none of them tells, nothing promises that the result is used: it waits for a
  person, as a plain card's does, whose next run would buy it again.
- **Not what was cut short.** What its provider cut short is never given to another run, however it
  came: a person decides about it.
- **What App mode says.** The form shows the card's messages, and says of the result under them what is
  true: "What it did finish is below.", or that it is from an earlier run. "The result below is
  another one." stands only beside a result that a person can keep. What the next run uses has gone
  into no result yet, so there it says "The result below was made without it."
- **Which results are a run's own.** What comes back after a restart, and what a person keeps, belongs
  to the run that asked for it, not to one that was started since.
- **Not done.** What a technique inside a technique made isn't put on the card after a restart; the
  next run uses it. A paid step shared by all items of a batch keeps the technique from running only
  what is missing: it is run in full, and quoted so, and uses what is held.

### Going back to an earlier release, and updating again

Saved records refuse fields they don't know, so every field this adds was checked against what
NodeCraft 0.6.0 does with it. Raising a version only for a technique's records wouldn't have been
enough: a followed job, a batch item and a card with variations each save something new too.

- **Held results** (`held/`). 0.6.0 reads the whole header before it looks at the version, takes a
  field it doesn't know for damage and sets the record aside, where nothing brings it back. Records
  now have version 2 and begin with a small header it can read: it sees that a newer NodeCraft wrote
  them, says so and leaves them in place. After updating again they are all there. Version 1 is still
  read. A later version changes only the number in the first header.
- **The run journal** (`runs.json`: what was spent, and the jobs that are followed). 0.6.0 moves one
  it can't read to `runs.json.damaged` and begins an empty one. That can't be avoided from here, since
  it treats another version the same, and records without the new fields would lose what a job was for.
  So the way back is what loses nothing: at the next start of this version a journal that was moved
  aside, and that it can read, is put together with the one 0.6.0 began, and the charges, the spending
  against a cap and the followed jobs are all there. One moved aside is never written over any more;
  one that is really damaged stays where it is. **While 0.6.0 runs**, it knows neither the charges nor
  the jobs of the time before it, so its caps count from zero.
- **Settings and projects.** This adds no field to either. What the app, the CLI and `serve` share of
  their spending is in files of its own (`spending/`), which 0.6.0 doesn't look at.
