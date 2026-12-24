## 2026-12-24 · A run that ends out of sight calls for attention once, and sends no message (#1233)

A run can take minutes, so people work in another window meanwhile. When one ends, fails or needs a decision while NodeCraft isn't in front, it now asks
the desktop for attention through egui's `ViewportCommand::RequestUserAttention`: one bounce in the dock on macOS, a flashing taskbar entry on
Windows, the window manager's or compositor's mark on Linux. The setting **Call for attention** (`notices.runs`) turns it off.

- **Once for each run.** The run host reads its own notices and says after each pump which runs are over or need a decision
  (`RunHost::news`). That is a reader: it changes no run, and a host that never looks loses nothing. A card that failed while others go on is told with the
  run's end; a held result or a budget that stopped a card is told at once, and then the end of that run isn't told again, unless the
  decision came up while the window was in front. The jobs followed after a restart count as one run, and one
  that can't be followed any more is a failure of it. What the launch itself gives up on is told in the window that has just opened, and calls nobody. News that comes while the window is in front is dropped, not kept for later.
- **Stopped as asked is no news,** by whoever asked: Cancel all, a card's Stop, an agent. The host can't tell them apart, and an agent that stops a run says so
  itself. If other cards of the run go on, its end is news; so is a paid result held after a cancel.
- **A short success just after leaving is no news:** under five seconds long and within five seconds of the window being left, the
  person has just looked. A failure or a decision always asks.
- **A price waiting for a yes is a decision,** once it can be answered: the confirmation after its providers have given their prices, and a
  run the agent's panel asks for. An agent's edits wait until the person looks.
- **The mild kind for everything.** `Informational`, not `Critical`, which bounces on macOS until somebody comes. It is taken back (`Reset`) when the window is in front;
  Windows and macOS do that themselves, X11 doesn't.
- **A window that is closing asks nobody.** It may stay open a moment to save what was paid for.
- **It works without drawing.** eframe calls only `App::logic` for a minimised or covered window. The runs are pumped there and ask for the next call every 50 ms
  while one is going. In that call `input.focused` is still the last drawn frame's, so the raw input's is read. The tests drive the
  app through `Context::run_logic` alone, and only when the app itself asked for another turn; they fail without that request.
  Results wait for a background save that still writes, so that call first takes in what has finished with the project's file (`take_in_files`): a save, an
  open, a recovery. It does all that a drawn frame did for it. The order matters: a result recorded, or a request answered, between a save's end and
  what the window does about it would pass for a change made during the save.
- **The person's own setting,** in `PERSON_ONLY`: an agent that turned it off would keep a failure or a question from them. The file is read again before
  asking, so turning it off in one window counts in all. Each window asks for its own runs.
- **Not in the browser.** A page can't do it, and eframe ignores the request there, so the code isn't built in and the setting isn't shown.

**No system notification.** The issue left it open if a permissive crate without `unsafe` on our side made sense. None does today.
`notify-rust` (MIT/Apache-2.0) is the usual one. On macOS it goes through `mac-notification-sys`, which uses `NSUserNotification`, long deprecated, and replaces the
bundle's identifier at runtime; the current framework needs a signed bundle and the person's permission, a question this feature must never raise, and its
bindings are `unsafe` to call. On Windows a toast needs a registered app id, which the portable zip doesn't have, and the crate then
shows it as PowerShell's. On Linux it would add a D-Bus client. A message would also put a card's name and its cost on the lock screen. What there is needs no dependency, no permission and
no text; the card, the outcome and the cost are in the notice and the queue panel when the person is back.

**Known limit.** On Wayland a compositor may send no frame callbacks to a window it doesn't show, and winit holds back the redraw until one
comes. There the runs of a hidden window are pumped, and asked about, only when the compositor lets it draw. That was so before; it was read in the sources, not tried.

*Rejected:* asking for each job or card (a batch of forty would flash forty times), a sound, and asking again until somebody comes.
