## 2026-12-22 · A custom shader's unapplied draft is kept until Apply or Revert

The shader editor's draft was the only copy of what was typed, and closing the window, opening
another shader or switching canvas dropped it without a word. A draft that doesn't compile can't be
applied, so there was no way to keep it. A model's answer also replaced a draft edited while waiting
for it.

- An editor with a draft its card doesn't have is put aside in view state, keyed by project, canvas
  and card, and comes back when that card's shader is opened again. Only **Apply** and **Revert**
  end it. No question is asked on close, since nothing is lost. The project is the one the editor
  was opened in: another surface can replace the document while it is open. A draft whose card is
  missing is kept, since undo can bring the card back.
- Only a draft that differs from the card's shader is one. An editor closed with nothing changed
  keeps its **Ask a model** text and the request it waits for, and loads the card's shader afresh;
  an open one with nothing changed follows the card. So it never holds back opening a project, and
  its **Apply** can't put an old copy over a newer shader.
- A model's answer is used on its own only if the draft is still what it was asked about and the
  editor was open when it came. Otherwise it is offered beside the draft.
- Drafts aren't written to the project or the journal: they last until the app is closed, which
  doesn't ask about them.
- **Opening a project is refused while a draft is pending**, as for other unfinished edits, with a
  button that shows the shader. **Saving isn't**: a shader that doesn't compile must not keep the
  rest of the work from being saved. The save says the changes aren't in the file.
