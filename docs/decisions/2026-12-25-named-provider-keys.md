## 2026-12-25 · A provider can have several named keys (#1272)

People have more than one account with a provider, or one with the provider and one behind a gateway,
and one key per provider made them swap keys.

- **The main key stays as it is.** Keys, settings and projects from before mean what they did. More keys
  have a name; `[[providers.keys]]` holds `provider`, `name` and an optional `url`, and the keychain
  holds the key under `<provider>:key:<name>`.
- **The card chooses**, with `provider.key.use` (the card menu's **API key**), stored in its config as
  `<provider>:<name>`. Keys aren't rotated: which account pays is a person's choice. A project names the
  key and never its address.
- **Who pays isn't what a result is.** Picking another key makes no result stale, and a published
  Technique doesn't carry the choice: its users have keys of their own.
- **A missing key refuses the card.** ComfyUI cards follow the default server when theirs is gone; here
  that would bill another account.
- **An adapter knows nothing of names.** It is built in a slot of its own (`openai-images@studio`) from
  settings that hold that key's address alone and a keychain view that holds that key alone. So a key
  goes nowhere but to its own address. LiteLLM and Azure OpenAI have no API of their own: a key without an
  address goes to the main one's there, and moves with it. It runs as its own provider instance, as ComfyUI servers do.
- **Saving** follows the order decided for LiteLLM ([#1270](2026-12-25-litellm-models.md)): the entry is
  taken out of settings while its key is on its way to the keychain, then set, or put back.
- **Not here:** Bedrock (several credentials per account), Comfy Cloud and OpenRouter, which take no
  address either. Lists that a provider gives (ElevenLabs voices, LiteLLM's models) are read with the
  main key. The browser offers the main key only.
