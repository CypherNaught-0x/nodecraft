## 2026-12-24 · Small runs can start without a question (#1261)

Every run asked, also one that costs nothing. **Start without asking** in Settings, under Runs, lets a run begin at
once when its price is known and at most **Amount per run**. It is off, and at 0.00 USD it covers free runs only. It adds to
[questions and tools](2026-11-08-dialogs-question-or-tool.md) and to the
[quotes and budgets](2026-10-17-cost-quotes-and-budgets.md), and changes neither.

- **The question is skipped, not the quote.** The run is quoted, accepted by that quote's token and amounts, and admitted
  as from the dialog. A price that went up in between is refused there, and the dialog opens and says so.
- **Only the person's own press here.** `press_run` in `app/generate/start_at_once.rs` is the one way in: a card's run button and its
  key, Run changed, Run workflow, a refresh, the rows of a sheet. Whatever else asks for a run calls `request_runs`, which
  always asks. Agents, MCP, the control channel, the command line and scripts never pass here: they accept a price as before.
  Nor does a run the app begins by itself, the one asked for again when a key was saved, or one whose button promises a look first
  (**Review and run**).
- **Run from here always asks,** whatever it costs. It takes in cards the person may not have in view, uses what is before
  them as it is even where that is out of date, and its button promises the price first
  ([how it works](2026-12-24-bypassed-cards-and-run-from-here.md#run-from-here)). Its question says so in its own words and adds no reason.
- **Past a bypassed card** a run is one like any other, at the price of the cards it runs. An outdated result is one the
  run would read as it is, also past routers and bypassed cards, out of a batch or by a mention. A bypass switched between the press and
  the price asks, as any change does; one switched after the price was taken makes its token worth nothing. How a card's last run
  ended is asked about whatever its bypass was since, and not for a run that leaves the card out.
- **App mode always asks.** Its form hides the canvas, the cards and their models, and may come from someone else's Technique. NodeCraft
  keeps no record of a Technique that was approved, so there is none to go by.
  A card with a Technique that stands on the canvas is a card like any other, and its whole price is in the quote. While
  a Technique is being filled in to publish, its canvas asks.
- **A guest of a shared project is always asked**, since the cards aren't theirs. Who shares the project isn't, for that alone.
- **What asks as before:** a price that is unknown, usual, estimated or quoted by a provider; one in another currency than US dollars; a run
  with **Stop at**; continue, repeat and further variations; anything that may have been charged already, is held or still
  runs; a card whose last run failed or was stopped, if that was charged or may have been (a free card on a ComfyUI of one's own
  starts again, and so does one that was never sent, that its provider provably refused or whose charge a person released; so
  does one whose result live recompute made since, unless that run may have been charged; where nothing is left to tell what
  it cost, a card that costs something asks); a run that may pay again for what the last one may have been charged for, also when it is
  free itself; a run that goes on after a failure or a limit, with the
  [cards between](2026-12-24-cards-between-go-on-too.md); an outdated result that the run would use as it is; drafts and text that
  isn't saved to the card; a missing input, key or server; and whatever else the question warns about. When in doubt it asks.
- **Near a cap it asks.** At least a fifth of every cap that adds up (this session, this project, in total) must be
  left once the run is counted at its highest price, with what is still running.
- **Runaway presses.** The same run pressed for again within a second is the same press: a held key and a double click start one
  run, for as long as the key is down. And what started without a question in one hour comes to ten times the amount at most;
  then runs ask again. That counts the highest price of each, a window at a time, and starts over with the app. The caps
  hold over all windows. The amount goes up to 2.00 USD.
- **A notice says what started**, for how much, with **Stop**. Stop is what the queue's Stop is, and the answer says that a job a
  provider already took may be charged.
- **The question says why it came** where its own words don't: over the amount, over the hour's limit, near a cap, another currency,
  a card that still runs, whose result waits or whose last run failed or was stopped, an outdated result, a guest, a canvas being
  published, or something that changed since the press. A run that may pay again has its own warning, and then no second word on the
  last run. A form and a run asked for again are always asked about, and say nothing of it.
- **A person's setting.** Both keys are `PERSON_ONLY`. Anything the file holds that can't be read counts as off, and as 0. A version that doesn't
  know `[runs]` keeps it as it is and asks for every run. Another window's switching it off holds from the next press; its
  switching it on, once this window follows the settings as for any other.

Not done: a yes that lasts for one card or one model. It would need its own list to look through and take back.
