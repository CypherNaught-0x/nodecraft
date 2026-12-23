## 2026-12-23 · The right side: a run bar, one dock, a zoom pill, and notices in the middle

Panels opened over each other, the map was the largest thing on every new window, and notices lay on whatever was at
the lower left. Each of them now has one place, worked out by `shell::Frame::lay` like the
[rest of the frame](2026-12-23-one-frame-around-the-canvas.md).

- **One panel at a time, beside the canvas.** The panels the bars and the menu open share a dock. Opening one closes the
  one before through its own close, so drafts are kept or forgotten by the rule each panel has. The dock takes room
  from the canvas instead of covering it, and only a window under 720 wide has it over the canvas. Whoever needs two
  drags one out by its header; it then floats by the [rule for floating panels](2026-10-28-floating-panel-rule.md).
- **Panels keep their own `open`.** Commands, notices and tests open them in many ways, so the dock doesn't ask to be
  told: `arrange_dock` compares what is open with the frame before. Adding a panel is one `Dockable`.
- **What costs money or waits for a person never hides.** The run bar gives up words, then faces and entries, but
  "2 running", "1 needs you" and Run changed stay at every size.
- **What needs the person comes from the spending log.** "1 needs you" and the queue count `UsageLog::unresolved_charges`,
  because the queue's rows go with **Clear finished**, with newer jobs and with a restart, and money that may have been
  taken must not go with them. A refusal that proves nothing was taken releases its charge and isn't counted. Only where the
  log knows nothing, as for a job that never had a price or in the browser, does the row decide.
- **The price on Run changed is a local quote.** It is `quote_ahead` in mode `pending`, which reads the catalog and
  the document and sends nothing. `run.estimate` would send inputs to providers without anybody having asked.
  The confirmation still quotes for itself and is what decides. Where a part has no known price the
  button says "so far" behind the sum, or "unknown", as the confirmation does.
- **The map is closed until it is opened, and that is remembered** with the settings, not the project: it is a
  habit of the person. Its command and shortcut are the same; an agent may do no more or less than before.
- **Notices look for room, not for a corner.** `notice_place` puts them in the widest part of the bottom that nothing
  has, as near the middle as it can, and only when that is too narrow do panels give up a strip. What goes on
  for a while stands above them, one above the other, where three used to share one spot.

This replaces the map's size in [2026-11-08](2026-11-08-small-window-layout.md), the place of Comments in
[2026-10-23](2026-10-23-compact-card-controls-and-right-comments.md), and where notices stand.
