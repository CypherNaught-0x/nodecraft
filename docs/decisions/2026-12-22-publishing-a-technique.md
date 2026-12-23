## 2026-12-22 · Publishing a Technique starts from a draft and keeps its keys (#93, #94)

- **The engine drafts, the window edits.** `technique.draft` reads a selection and answers with
  the fields `technique.check` and `technique.publish` take, already filled in: cards nothing is
  made from are outputs (for a source alone, what is made from it), the text and media sources behind them inputs, a prompt typed on a
  generation card a setting, named after their cards. It also lists what else could be chosen.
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
  fine.
- **Publishing never touches the cards that use it.** They are upgraded on request, one by one
  (`technique.upgrade`) or all at once (`technique.upgrade_all`), which is one undo step.
