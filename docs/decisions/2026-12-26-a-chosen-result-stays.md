## 2026-12-26 · A chosen result stays on a card that updates itself (#1285)

Cards that recompute by themselves (Elements, crops and the other local actions, Techniques made only of local
work) went back to the result for their current inputs as soon as somebody chose an older one: it didn't match
the inputs, so the card counted as out of date, and the next live round found the matching result in the card's
own history. An older result now stays once a person chose it.

### What is remembered

`history.select`, `history.previous` and `history.next` write `nodecraft.chosen` into the card's config in the same
undo step: the text `<result> <input hash of the card at that moment>` (`exec::chosen`). It is written only when the
card recomputes live and the chosen result was made from something else than what the card reads now. Choosing the
matching one removes it. All ways of choosing (strip, viewer, Library, CLI, MCP, agent) are these commands.

It holds while that result is the active one **and** the card's input hash is still the recorded one. Then:

- the card isn't out of date, so it has no mark, no live round touches it, and a run of the cards after it neither
  runs nor replaces it. They read the chosen result like any other, live and paid, as input hashes are over the
  active output;
- what is out of date before it goes no further. A model card that waits for a run doesn't make the chosen card or
  what follows out of date, and *Run with upstream* of a card after it doesn't run what is before it. Once the model
  card has a new result, the chosen card reads something else.

Anything else makes the entry mean nothing: other inputs, another active result, a result that is gone, a value that
can't be read, or a card that calls a model. It is no part of the input hash. If the hash can't be told (a canvas over
the budget, an invalid input) or the card has no room for the entry, the result is chosen without it.

### When it ends

- **Inputs or settings change:** the card recomputes as before. Reusing a result that is there already drops the
  entry. So does a live round that finds the chosen result was made from just what the card reads by now;
  otherwise the choice would come back when a setting is moved there and back.
- **The card alone is run or refreshed** (`run.start` where no other step reads it, `run.reuse` naming only it): it is
  brought up to date. Where a run also has a card that reads it, the choice stays even if both are named, so what is
  paid for is made from what the card shows. In `if_outdated` it stays too.
- The chosen result is deleted, or the card cleared.

While a setting before the card is dragged, the preview shows the card as it will be. Bypassing a card before it and
switching that back brings the choice back, as `node.bypass_set` does with every result shown before.

A copied canvas keeps the choice under its new ids. A copied card, a sheet row, a variation's card and a published
version have none, since the results stay behind.

Model cards are unchanged: an older result there is marked as out of date and stays until a run. So are video cards,
which don't recompute live.

### Rejected

- *An active result that isn't the newest was chosen.* Moving a setting back selects an older result with nobody
  choosing it.
- *A switch "don't update" on the card.* It would also hold back later changes of the inputs, which nobody asked for.

### Files

NodeCraft keeps config keys it doesn't know, so an earlier version opens such a project. It counts the key as part of
the input hash, though: the card is out of date there and recomputes once, free of charge, and the choice is lost.
The format number stays. Headless hosts run no live rounds: a card before the chosen one that was edited there waits
until it is run itself.
