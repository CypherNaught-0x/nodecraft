## 2026-12-22 · What an out-of-date result reaches, and what live recompute takes from it

Live recompute (#88) runs until nothing is pending. Three sorts of card were pending for good, so
they were recomputed about 30 times a second, each round a new result in the history and a new
document revision, and no quoted run could start.

- **Staleness stops at a source card.** A run that names a source card (mode `selected`, `field`
  or `all_stale`, as an agent or a script may ask for) records a result on it. Editing the card
  leaves that result out of date, and nothing refreshes it but another run of the card. The cards
  it feeds read what it holds, never that result, and their own input hashes cover what it holds;
  so `staleness::stale` no longer passes the source's old result on to them. It used to: besides
  the loop, a model card after such a source stayed marked out of date after it was run again, and
  **Run changed** would have quoted (and charged for) it each time.
- **Live recompute doesn't look behind a batch.** A batch collects the results that exist and
  never runs what feeds it (#92). A card behind one, whose own inputs are unchanged, is out of
  date for as long as a card before the batch waits for a paid run or can't make its result.
  That is worth showing, so `stale` still says so, but recomputing it makes the same result.
  `staleness::refreshable`, which live recompute plans from, leaves such a card out until its
  inputs really change, which they do as soon as the card before the batch has a new result.
- **Staleness follows what a plan reads.** It used to follow the canvas's wires, while a plan reads
  the inputs `routing::incoming` resolves, and the two differ. An Element whose reference sheet
  card has no result yet is made from its images, so its plan leaves the sheet card out (#104);
  with a card out of date before the sheet card, the Element was stale through a wire its plan
  didn't read. `stale` now walks the resolved inputs. Those include the cards a prompt mentions
  (`@` cards and `#` Elements): a card that mentions an out-of-date card is out of date with it, as
  if it were wired in, and **Run changed** quotes both at once. Before, it was only marked, and
  offered as a second run, after the mentioned card had its new result.
- **No limit on rounds.** A count of rounds would hide the next mistake of this sort. Instead
  `live_actions::tests::settling` checks every kind that refreshes live: one round after what it
  reads changed, nothing is pending. A new action kind is covered when it is registered.
