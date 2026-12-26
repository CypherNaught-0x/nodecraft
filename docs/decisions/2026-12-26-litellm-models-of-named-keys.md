## 2026-12-26 · LiteLLM's models are read with every LiteLLM key (#1282)

A LiteLLM server saved as a named key was never asked for its models, so the pickers stayed empty. This
replaces "read with the main key" in [the decision on named keys](2026-12-25-named-provider-keys.md) for
LiteLLM; the lists of other providers are still read with theirs.

- **Every source is read as a run on it is.** The main server and each named key, through the same settings
  and keychain views, so a key goes nowhere but to its own address. A named key missing from the keychain
  asks nobody. Up to eight are read at once, and each answer is published as it comes: a slow or failing
  server hides no other's models. All keys are taken from the keychain before the first server is asked,
  so a key that another window moves meanwhile doesn't go to its address before. In exchange, a keychain
  prompt that waits for an answer holds up all the lists. `models.catalog_status` says `pending` until
  every server has answered the last refresh. Models stay when a later read fails, and go at once when their
  source is removed or has another address.
- **One model, one entry.** The id stays `litellm.<name>`, so projects from before mean what they did. If
  servers disagree on a name, the main one counts, then the order in settings. A key whose server
  has another kind of model under the name isn't one that offers it. The limit on listed models holds for
  all of them together.
- **The key is recorded when the model is given, not picked when a card runs.** The session does it for every
  edit made here, in the same undo step: the picker, the CLI, MCP, new cards and templates alike.
  Opening a project isn't an edit: its cards are refused if they need another key. It takes the main key
  if that offers the model, else the first in settings. A named key that offers the model and one whose
  server hasn't answered stay. While the main server hasn't answered, a model chosen from a named key's
  list gets that key, which runs it whatever the main one says later.
- **A card that arrives with a key keeps it**, even one that doesn't offer its model: cut and pasted, or
  brought from another project, it can't be told from a card whose key a person chose, and another key
  means another account pays. For the same reason one that arrives without a key stays on the main one
  while that server hasn't answered. Rows of a table start as a copy of another row, so the import itself
  gives a row with another model the key that choosing the model there would.
- **Edits by others in a shared project, undo and redo aren't touched.**
- **A run never switches keys**, as that decides who pays. A card whose key doesn't offer its model is
  refused before anything is sent, with the keys that do.
- **Techniques still carry no key.** Their cards run on the main one. Where that lacks the model, the
  refusal says to make the key's server the main one, or to detach the Technique, whose cards then get the
  key. A choice of key for a whole Technique is left for when somebody needs it.
