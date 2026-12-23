## 2026-12-22 · One warm accent, filled buttons, and egui's own widgets styled in full

The interface looked unfinished: thin grey outlines round everything, a green accent that also meant
"running", "selected" and "saved", and egui's stock spacing, text sizes and scroll bars wherever nobody
had styled a widget. The tokens in `docs/ui-design.md` were redrawn as one set. What others build on:

- **One accent, and it isn't a hue.** `accent` is a warm near-white (near-black in the light theme) for
  the main action, focus and selection. Colour is left to mean a data type, a state or a person. Green
  now only means `done`; the mask editor's overlay keeps its own green, being a tool's colour over
  pictures. Status words are `text` with the state's colour on their icon.
- **A resting button is filled, with a soft edge.** This revises #1112, which gave every resting button
  a 3:1 outline so that it wouldn't read as a label. The fill and the padding do that now. What takes a
  value (fields, checkboxes, choices) keeps the 3:1 outline, because an empty box has nothing else.
  `button_stroke` alone switches the old outline back.
- **egui's widgets are styled completely, then replaced over time.** `theme::apply` sets every size and
  colour egui leaves at stock. egui gives buttons and fields one shared outline, and menus the spacing of
  panels, so `stock.rs` has the few calls that tell them apart, and a test refuses the bare ones.
- **The app installs its own theme,** in its frame, when the context has another one. Tests draw what
  people see, and a host can't forget to.
- **Two shadows in the tokens, one on egui's frames.** An egui frame takes a single shadow: menus and
  panels get the wide one and an outline, a surface painted by hand gets both.
- **Contrast is a table in a test,** not a claim here: every text, state, control and wire colour on every
  surface, in both themes. Two of the dark tag colours (red, purple) were lightened a step to stay
  readable on a hovered row.
