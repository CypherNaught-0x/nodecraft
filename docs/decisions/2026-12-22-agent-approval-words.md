## 2026-12-22 · An agent's step says in words what it would do before it is approved

The approval prompt named the command and said "changes the project". Whoever approved it couldn't
tell a new card from an emptied canvas.

- **Worked out, not told.** `Session::impact` applies the command to a copy of the document and
  describes the difference: cards by name, values before and after, wires, files written or
  replaced, what a run runs. Nothing the model says about its own step appears as the effect.
- **What is taken away comes first**, in the danger colour, and the prompt's first line says that
  something is removed or replaced and what all the steps may cost together.
- **Text from the canvas is quoted and made plain.** Line breaks and characters that hide text or
  turn its direction around are taken out, so a card's name can't write a line of its own.
- **An approval covers what was shown.** The effects carry a hash over everything they stand for,
  also what the lines cut short. When a step's turn comes and it would do something else, it asks
  again. The id a new card gets doesn't count, since nobody could judge it.
- **Bounded.** A long list is cut and says how much is left out; all parameters are under
  *Details*.
