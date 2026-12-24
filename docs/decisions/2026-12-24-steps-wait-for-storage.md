## 2026-12-24 · A step waits for the project's storage, on a thread of its own (#1256)

Reading a stored file answers Busy at once while an import or a save holds the project's storage.
A step that started in that moment failed with "the input image can't be read", and a Layer Editor
or Timeline left the font out and drew its text with Lato: a wrong result that looked finished.

- **A step waits, and only a step's own thread does.** `LocalActions::read_stored` asks again every
  20 ms, for 30 seconds at most. The runtime has two threads and they poll every paid job, so an
  action that reads any file is `long_running` now and gets a thread of its own; before, only
  videos and 3D captures did. Text actions read no file and still run in place, as does Duplicate,
  which only refers to its video.
- **The 30 seconds are the step's, not the file's.** Only time spent waiting counts, so a step that
  reads sixteen fonts gives up as soon as one that reads a picture, and a long render isn't
  hurried. Each item of a batch is a step.
- **Waiting steps don't hold up others.** Local work ran four at a time in one lane, so four
  waiting steps would have kept a text card from starting. Actions given media have a lane of their
  own (`local_lane`). A card with media in the same run can still wait for a place behind them.
- **A Stop, a quit and a newer live round end the wait** at its next look, since the wait checks
  what every other part of a step checks.
- **Anything timed or shared starts after the reading:** a 3D capture's turn, which the whole app
  shares, and the Turntable's clock.
- **Only Busy waits.** A file that isn't in the project, is too large or is damaged fails at once, as
  before, even while the storage is in use. A font like that is still left out.
- **It says what happened.** After half a second the card says it is waiting. A step that gives up says
  the storage stayed busy and to run the card again. A live round doesn't mark such a card, or one
  that got nothing from it, as failed for its inputs.
- **Money follows the cards that were sent.** A run reserves the price of a paid card just before it
  sends it, so while a step waits only what is at the provider counts against a limit. When the step
  gives up, the paid cards after it are never sent and nothing stays reserved or recorded for them.
  Running again buys only what is missing: a finished paid card is reused, also inside a Technique.
- **A limit on the run stops what costs, not a step that waits.** A step on this computer costs
  nothing, so it goes on waiting and finishes while the run is stopped at its spending limit.
- **A card says "failed" only while it has no newer result.** Live recompute often makes the result of
  a step that gave up as soon as the storage is free. That result ends what the card says about the
  run.
- **Two steps work at once in the whole app** on pictures, PDFs and 3D conversions. The runtime's two
  threads used to see to that, and it matters: a step on a photo of 50 megapixels takes up to about
  1 GiB for a moment. A step takes its turn once everything is read, so one that waits for storage
  holds up nobody, and holds files as they are stored, not decoded. The lane would have been the
  wrong place for the limit, as it would count the waiting steps. Videos and 3D captures have their
  own threads and turns, as before. A live round takes no turn: it is one more at most, also as
  before, and a drag preview mustn't wait behind a batch.
- **A live round waits one second, over all its cards.** It shows nothing before its last card is
  done, so it takes the cards that need no file first, and those that met busy storage don't each
  wait. The app tries them again a second later, with no edit, until the storage is free.
- **An editor doesn't wait; it says so.** The Layer Editor, the slides and the Timeline draw text
  whose font can't be read yet with Lato, say that this is until the storage is free, and look again
  four times a second. They don't ask for a font file that is there.

The browser has one thread. Nothing can hold the storage while a step reads there, so nothing waits.

A step also reads what a paid card before it in the same run made. A run used to read its files from
the project as it was at the start, so an action after a generation in one run said its input image
wasn't in the project (`LocalActions::see_inputs`).

**A save keeps what a run may still need.** A project's media is let go of by what the document and
its history refer to. Inside a Technique nothing refers to a step's result until the last step is
done, so a save in between took away a picture that was paid for, and a later step said it wasn't in
the project. While a run is waiting or going, a save, a save as and the housekeeping that lets go of
media now keep all the session holds, and the run host lets go of the rest after the last run
(`session/run_media.rs`). All of it, and not a list of what each run reads: a list would have to
follow every step, batch item, held part and later round, and one it missed costs money, while keeping
too much for the length of a run costs disk space. The project's file doesn't grow: an archive only
holds what the document refers to.

Not changed: a paid card's uploads. They go through `MediaSource`, which has its own rule for what
may be sent and answers Busy before anything is submitted.
