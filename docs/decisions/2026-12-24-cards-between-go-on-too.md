## 2026-12-24 · Going on after a failed run takes the cards between along (#1256)

**Retry and continue** and **Continue with a higher limit** run the card that failed or reached the
limit together with those that were waiting for it. They named only cards that still said "failed" or
"stopped". A card between two paid ones that had a result again by then, from live recompute for
example, wasn't named: with paid A, local B and paid C the run was A and C, and C was bought with the
B made from the old A.

- **What a card says about its last run and which cards going on runs are two questions.** The first
  one ends with a new result. The second one is answered by the wires: whatever lies between two cards
  of the run belongs to it, however it came by its result.
- **"Between" has one meaning.** It is the rule a run of the whole canvas already had, now
  `nodecraft_exec::planner::Links`: routers, prompt mentions and techniques count as a plan reads them.
  A [bypassed card](2026-12-24-bypassed-cards-and-run-from-here.md) runs nowhere and lies between no
  others; the cards that read something past it are linked as if it weren't there.
- **A card that is there only because it lies between isn't bought again without need.** The window
  names it in `if_outdated` of `run.quote`, `run.estimate` and `run.start`. The engine's reuse rule
  (`run_cmds/reuse.rs`) then decides, whether or not the card has caching on: it keeps its result when
  that is right and nothing it reads runs again, and runs otherwise. After a paid card has run, a paid
  card made from it is out of date, so it is bought again and the quote says so.
- **The quote's token covers `if_outdated`**, so a run can't start with other cards than were priced.

- **What comes after a batch is left for the next run.** A batch only takes results that are there, so
  one run can't make a card and what a batch hands on from it. A card between that sits behind such a
  batch got the whole quote refused. Going on now leaves out that card and what comes after it, as a
  run of the whole canvas does and by the same code (`Links::going_on`), and the question says how many
  cards wait and that Run changed runs them. `run.quote` with named cards still refuses them.
- **The canvas as it is now decides, not as it was when the run failed.** A card bypassed since is left out
  and one that is back is taken along. Where the card that failed is bypassed itself, the queue still
  offers to go on: with the cards that waited for it, which read past it now. A failure that may have
  been charged is told on after its card is bypassed, as nobody has settled it.
- **Where the first card's result is used as it is**, nothing comes that the cards after a batch could
  wait for. The question then says that they aren't part of this, and that Run changed runs them.

Not changed: `run.selected`, and a run of several cards selected by hand, make exactly the cards they
name.
