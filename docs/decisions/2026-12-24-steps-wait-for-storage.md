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
  the storage stayed busy and to run the card again. A live round doesn't mark such a card as failed
  for its inputs, so the next round tries it again.

Up to four picture steps of a run now work at once, where the runtime's two threads allowed two.

The browser has one thread. Nothing can hold the storage while a step reads there, so nothing waits.

Not changed: a paid card's uploads. They go through `MediaSource`, which has its own rule for what
may be sent and answers Busy before anything is submitted.
