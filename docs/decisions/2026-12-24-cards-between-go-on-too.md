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
- **A card that is there only because it lies between isn't bought again without need.** The window
  names it in `if_outdated` of `run.quote`, `run.estimate` and `run.start`. The engine's reuse rule
  (`run_cmds/reuse.rs`) then decides, whether or not the card has caching on: it keeps its result when
  that is right and nothing it reads runs again, and runs otherwise. After a paid card has run, a paid
  card made from it is out of date, so it is bought again and the quote says so.
- **The quote's token covers `if_outdated`**, so a run can't start with other cards than were priced.

Not changed: `run.selected`, and a run of several cards selected by hand, make exactly the cards they
name.
