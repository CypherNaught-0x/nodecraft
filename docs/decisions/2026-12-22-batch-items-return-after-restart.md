## 2026-12-22 · Batch items that finish around a restart go back to their card (#1239)

- **What was wrong.** A run that a restart cut off can't be put together again, so the finished
  items of its batch were held for a person to put on the canvas one entry at a time, and running
  the card again bought every item once more.
- **Each item goes into a partial result.** What an item needs to be recorded alone is now saved
  with its job: which item it is, a digest of the batch's items, the hash of its card's inputs, and
  its card's outputs (`ResumeRecipe::item`). When it finishes after a restart, or was saved before
  it, `run::land` puts it into a partial result of its card ([#480](2026-10-20-batch-partial.md)),
  so running the card again plans, quotes and pays only what is missing. That is true of a job
  followed after the restart, and of the results saved while the rest of their step ran.
- **Only where it belongs.** An item completes a partial result of the same items made from the
  same inputs, the active one first. If there is none, one is begun, but only while the card would
  still run the same items on the same inputs. Otherwise (the card or its batch was edited, removed
  or undone, or is in another project) it stays held, says why, and can be kept later with *Keep
  result* or put on the canvas.
- **Exactly once, and nothing is replaced.** An item that is on the card already goes nowhere, so a
  crash between recording it and removing its saved copy, or a copy that is both saved and still
  followed, makes no second one. If the card has another result for that item by now, that stays and
  the older one is held. `run.record {fill: true}` refuses a result that would lose or change a
  value the partial one has.
- **While the card runs, its items wait.** A run records its own result; what came from before it is
  taken in once it is over.
- **By itself, once.** The app does this when it is settled which project is open, never while the
  recovery window asks. An item that can't go on its card is tried once per launch and then listed
  in the queue. One its provider cut short, or left files of behind, waits for a person as before.
- **Techniques.** Where all that a technique gives is what one of its steps makes, that step's
  result is the technique's, alone or as a batch item, and is recorded the same way. A result that
  needs several jobs, or several steps, is held, and the technique's next run uses it
  ([what a technique paid for](2026-12-22-techniques-use-what-was-paid-for.md)).
- **Large batches** go on their card up to 64 MB at a time. If what recording takes is too much to
  save beside the results, the results alone are saved, to be put on the canvas.
- **Free jobs don't wait for held results.** A full list of held results refuses only jobs that cost
  something; free ones go on until as many free results wait.
- **Place all** (`run.held_place_all`) puts every held result of the open project on the canvas, one
  undo step each, below what was put there before.
- **Not done.** A run isn't stopped from making again an item whose earlier result is held because
  the card changed: that result was made from something else. Items kept together stay held together:
  if the card has another result for one of them, none of them goes on it, and **Put on canvas** keeps
  them all.
