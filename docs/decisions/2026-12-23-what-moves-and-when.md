## 2026-12-23 · What moves, and when (#1231)

The interface moves in four places: colours under the pointer, what opens, the wires into a card that runs, and a
result that has just arrived. These choices keep that cheap and out of the way.

- **What opens fades and doesn't slide.** The design asked for a rise of 4 points as well. A click goes to what
  is under the pointer in the frame before, so while a menu slides, one near the edge of a row picks the row next to it.
  Drawing it elsewhere than where it takes clicks has the same fault. A menu can start a paid run or delete
  something, so it stands still.
- **egui's `animation_time` is the time for what opens.** egui has one time for everything it animates itself, and that is
  now almost only menus, panels and hints. The shell's own controls ask for theirs with `theme::press_time`.
- **The current has a timer, not a frame loop.** 20 frames a second is how often a running job is followed anyway, so the
  light costs what it draws and no frame of its own. The request is made only after a wire with light on it was drawn, so
  that there is no list of reasons to keep up to date: out of sight, zoomed out, behind a question, in a
  hidden window and with less motion no light is drawn, and so no frame is asked for.
- **A result is new only if its run was seen.** The card's jobs decide that, not what the card shows: a job that this
  window saw at work, and that ended well, names the files that may fade in. Nothing about it is
  saved, so neither undo nor a reopened project can make an old result look new.
- **With less motion the wire keeps its colour.** Mixing it with the light's colour turned a text wire green in the
  light theme, and the colour says what a wire carries. It gets a bright line inside instead.
