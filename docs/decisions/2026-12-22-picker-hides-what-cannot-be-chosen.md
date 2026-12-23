## 2026-12-22 · The model picker hides what can't be chosen until asked

**Selectable only** is on each time the model picker opens. It hides catalog models, ComfyUI server
entries and imported workflows that can't be chosen for the card. This replaces the part of
[the ComfyUI server list decision](2026-11-03-comfy-server-models-in-picker.md) that kept every
unavailable entry visible: most of the catalog can't be used by any one card, so the models that
can were hard to find among the ones that can't.

- **Nothing is dropped silently.** The picker says how many choices it hides, and turning the filter
  off lists them with their reasons.
- **Missing on the server always shows.** It warns about the card's own checkpoint, so it isn't
  filtered.
- **The toggle is view state.** It lasts while the picker is open, through a server refresh, a model
  review and a changed document. It isn't saved.

Rows are as tall as their content. A row outside the view takes up the height it had when it was
last drawn, or that of the last row of its kind, so a server listing thousands of LoRAs doesn't
cost a layout of each on every frame.

Since the picker's rows became `controls::ObjectRow` the filter is **Fits | All** and its line, with
**Show why**, stands below the list. What it does is unchanged. Every row now has one height, so the
last paragraph's bookkeeping is gone ([decision](2026-12-22-rows-and-the-bare-widget-count.md)).
