## 2026-12-22 · Lists are made of three rows, and egui's own buttons only get fewer

The [own controls](2026-12-22-own-controls-and-questions.md) were there and most lists did not use
them: the model picker, the palette, Turn into and the shortcuts each drew rows of their own, with
their own heights, dots, tooltips and ways to say "not now". In the model picker only a model's name
was a button, so most of a row did nothing, and a row had as many lines as its model had facts.

- **A list is made of `MenuRow`, `ChoiceRow` or `ObjectRow`, and the whole row is the button.** A row
  has two lines at most and one height, so a long list needs no measuring to draw only what is in
  view. What doesn't fit two lines goes to a place of its own, not to a tooltip: a tooltip can't be
  reached by touch, can't be copied from, and covers the next row. For models that is the details
  pane behind the header's **Model details** button.
- **What a row leaves out must not be about money.** The rate's unit and "From" or "Up to" are always
  on the row, and so is the sentence below the list that a rate is not a quote.
- **A row that can't be chosen keeps its place and says why** in its second line, where it can be read
  without hovering.
- **`loading`, `empty` and `cant_load` are three different things** and look different. Loading does not
  move: a still window asks for no frame.
- **The number of bare egui buttons in a file may only fall.** A test compares each file with
  `controls/bare_widgets.txt` and fails both when there are more and when there are fewer than it says,
  so progress is written down and can't be undone by accident. It is a count, not a ban, because the
  surfaces move over one at a time and several people do that at once: two branches that touch
  different files change different lines.
- **Tests reach a panel through `topbar_tests::open_entry`** with the entry's name, unless they are
  about the bar itself. Where an entry stands can then change without changing them.
