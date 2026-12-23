## 2026-12-22 · Publishing a Technique starts from a draft and keeps its keys (#93, #94)

- **The engine drafts, the window edits.** `technique.draft` reads a selection and answers with
  the fields `technique.check` and `technique.publish` take, already filled in: cards nothing is
  made from are outputs (for a source alone, what is made from it), the text and media sources
  behind them inputs, a prompt typed on a generation card a setting, named after their cards. It
  also lists what else could be chosen. That list ends somewhere and leaves out what a card
  doesn't show at the moment, but it always has what the draft itself uses: whether something of
  the last version still exists is up to its card, not to the list.
  The publish window, the CLI and an agent all start from the same draft, so none of them has
  rules of its own.
- **The window asks in Rust, not in JSON.** It checks on every key press, so it calls
  `technique_cmds::suggestion` and `technique_cmds::check`, which read the document and answer with
  types. The two commands are the same functions with JSON around them, and the tests compare the
  answers. Whatever changes the document (publishing, placing, upgrading) is dispatched as a command.
- **A check says where a problem belongs.** `problems` stays as it was; `issues` has the same
  problems with the list and the place in it, so a window can show each beside its field.
  `price` is the cost of one whole use by the local catalog and the quotes already fetched. A
  check never asks a provider for one.
- **A port is what its key says, not what it is called.** Placed cards know a port or parameter by
  a name made from the published one ("Photo" is `photo`). `TechniquePort` and `TechniqueParam`
  can now store that key when the name no longer gives it. `technique.draft` for the next version
  hands out the last version's keys and the caller passes them on, so renaming "Photo" to
  "Portrait" keeps the wires of the cards that are upgraded. Without a `key` nothing changed: a
  renamed port is a new one. That is on purpose. A script that publishes by name goes on meaning
  what it meant.
- **Keys are only stored when they say something**, so files of Techniques nobody renamed are the
  same as before. An app older than this can't open a project with a stored key; it refuses the
  file rather than dropping the wires.
- **A copy's id says which card it was made from.** It is derived from the published canvas and the
  card's own id, where it used to be derived from the seed and a counter. The next draft can then
  find the cards again after they were moved, renamed or changed, with nothing added to the file.
  Versions published before this are matched by kind, title and place.
- **What a new version takes away is a warning.** Removing an input that placed cards have wired is
  allowed, since those cards stay on the version they pin until they are upgraded. The check
  counts them first and says what an upgrade costs them.
- **A prompt that mentions a card is refused.** `@[Title](id)` names a card by its id, which its copy
  doesn't have, so the published version could never run. An Element is mentioned by name and is
  fine. Once a wire feeds the prompt the typed text is unused; then it is left out of the copy and
  refuses nothing.
- **A provider needn't be set up to publish.** Publishing sends nothing, and whoever uses the version
  runs it on providers of their own. A session sets up a provider only when a run asks for it, so
  a check plans as if they were there. The window passes on the provider settings and gets the price
  a run would have. The command doesn't know them: until the session has set up every provider
  that is needed, its `price` isn't `complete`.
- **What a person typed is never replaced unasked.** Choosing another row under **Publish as** drafts
  again and takes over what was changed by hand, matched by card and port or parameter. The window keeps
  what was drafted apart from what a person did (a row added or taken out, a name typed, a description
  typed), and shows the second over the first. Another draft, or a card that goes and comes back, changes only
  the first, so nothing a person did has to be carried over row by row. While the
  window holds such changes, asking for it again brings it to the front.
- **Publishing never touches the cards that use it.** They are upgraded on request, one by one
  (`technique.upgrade`) or all at once (`technique.upgrade_all`), which is one undo step for up to
  1000 cards and says how many are `left`.
- **A choice its provider switched off is refused, never replaced (#1221).** Such a card can't run, and what
  can't run isn't published. `technique.check` says it of the exposed setting that holds the choice,
  else of its card, and `technique.draft` gives that setting a `problem`. Placed cards keep the choice as
  their value; when the next version doesn't take it, the check counts them and says what upgrading
  sets it to. `technique.upgrade_all` counts those values in `dropped_params`.
- **A number can be given out twice, but never kept twice.** Undoing, and restoring a named version of the
  project, remove a Technique's version whole, and the next one gets its number. Inside a project that
  is consistent, as nothing there refers to the other. The library outlives it, so outside one project a
  number isn't enough: `library::content` is a hash of what a version says and does, without ids, examples
  and positions (cards that look alike are told apart by what they are exposed as and wired to), and `library.list` gives it for each version. `library.add` refuses another version of a number the
  library has (publishing again gives the next number), `library.place` refuses the library's where the
  project has another one of that number, and a backup's copy counts as kept only when it is the same. The
  Techniques panel says "In library" of the same content only, and of two that share a number that they
  aren't the same. A card kept from before the undo names a version that is gone; `technique.upgrade_all` and
  the card's menu take it to the one with its number. Placed cards name their version by its canvas, starter templates
  and plugins by a digest, and a skill's `requires` only says what is missing, so those need no more.
- **The panel floats; it is neither a question nor docked.** A question would lock the canvas, but filling this
  in goes back and forth with it: **Show the card**, **Select them**, a key or a server to set up. The
  [dock](2026-12-23-run-bar-dock-and-zoom-pill.md) has the panels the bars and the menu open, one at a time, and closes the one
  before. This one is opened for cards, as Batch items and Workflow fields are, and holds a draft that opening the
  queue must not close. So it is a tool in the panel area the frame leaves, beside the dock. Where a window is so small that the
  dock fills it, the later of the two stays, as with the tag filter: publishing from the Techniques panel
  closes that, while a panel opened over the draft leaves it where it was. So does Escape, which closes no
  docked panel but Keyboard shortcuts and Comments: it never closes a draft that is out of sight below one.
