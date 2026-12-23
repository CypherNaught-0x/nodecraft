## 2026-12-22 · Our own controls, and one layout for questions and panels

egui's buttons, checkboxes and combo boxes can be coloured but not reshaped: one outline serves buttons
and fields, a button has no second text or states of its own, and there is no switch, segment, key cap
or labelled field. Every surface filled those gaps by hand, each a little differently. What others build
on now:

- **`controls.rs` is the one family of controls.** A look (`Primary`, `Secondary`, `Quiet`, `Danger`,
  `DangerFinal`) says what a button is for and a size says where it stands, so a call site picks no
  colour, height or padding. Every control does the whole job: hover, press, focus ring, off with its
  reason, keyboard, and its role, name, value and state for a screen reader. Prices and other details
  are the *value* of a button, not part of its name, so names stay what people and tests know them by.
  A size never depends on the state, so nothing moves under the pointer.
- **A question is laid out by `floating::ask`.** The main answer is at the far right and first for the
  Tab key, Cancel is beside it, and an answer that loses something stands `apart` at the far left. Only
  one can: Changed on disk has two, and its Save anyway stands beyond Cancel. Recover
  unsaved work has two that come and go with the file, so they stand below Recover, never in each
  other's place. In a narrow window they stand one below the other, where one can take the other's
  place, and a double-click on Start from last save with a damaged file reached Discard these changes.
  So the answers that lose the work wait until the question has stood unchanged for a second, however
  it came to be there, its first opening included; Recover never waits. A question that merely
  confirms a loss that was asked for (Delete tag) has it as its main answer, in red. The
  row is laid out from the right, so the main answer is where the eye ends whatever the others say.
  What a run costs is in the facts box above the answers and again on the button that spends it. Which
  keys answer is unchanged ([question or tool](2026-11-08-dialogs-question-or-tool.md)).
- **A question's first pass must be its last layout.** egui measures a scroll area in its first pass and
  may show a bar in it, which moved the answers by its width while someone was about to click. `ask`
  shows the bar only once the measured question is taller than the window.
- **A panel has a header, a body that scrolls and, where it has a main action, a footer that doesn't.**
  In a panel area too small for that the footer goes to the end of the body.
- **The icons these need are our own drawings** (`assets/icons/nodecraft/`, listed in `ATTRIBUTION.md`):
  34 signs the vendored set lacks, on its grid and with its strokes. A file can be replaced by its
  counterpart from the vendored set without touching the code.

Bodies of panels, the bars and the cards still use egui's widgets through `stock.rs`; they move over one
surface at a time.
