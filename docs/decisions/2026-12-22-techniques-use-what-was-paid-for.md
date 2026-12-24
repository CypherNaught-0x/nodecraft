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
- **Not done.** What a technique inside a technique made isn't put on the card after a restart; the
  next run uses it. A paid step shared by all items of a batch keeps the technique from running only
  what is missing: it is run in full, and quoted so, and uses what is held.
