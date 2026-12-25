## 2026-12-24 · An empty canvas asks what to make (#1231)

A new window opened on a sample Text card, and an emptied canvas on a list of gestures. Both now ask one
question, with a line to answer it.

- **A new window starts empty.** With a sample card on it the question could only be asked after that card was deleted.
  Headless sessions keep the sample. The tip beside a lone Text card stays for whoever adds one.
- **What the card makes is chosen, not guessed.** Image, Video and Audio stand beside the question. Reading it from the words would
  put down a card for the wrong, and maybe dearer, kind of model.
- **The answer is a card and nothing more.** It goes through `node.add`, as one undo step. No model is called, not even to
  improve the words, and the line under it says so.
- **The line isn't focused at the start.** Its caret would keep an idle window drawing, and single-key shortcuts would type.
- **Files take the way of dropped files**, so there is one set of rules for what a file becomes. A project among them is only
  opened when it is the only file.
