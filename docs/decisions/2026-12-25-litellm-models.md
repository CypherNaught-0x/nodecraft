## 2026-12-25 · LiteLLM is its own provider, and its models are read from it (#1270)

LiteLLM's address could only be set in `config.toml`, and no model could use it. People set OpenAI's
base URL to their LiteLLM server instead, which took OpenAI's own endpoint and key away, and still
couldn't run other image models: the OpenAI Images adapter takes OpenAI's model names only.

- **Its own address and key.** `[providers] litellm_url` and the `litellm` account, set together in the
  API keys panel. OpenAI's entries aren't touched. A new address saved with a key clears the
  one before, on disk too, until the keychain has that key: neither key is sent to the other's server
  when a step fails or NodeCraft stops. (Another NodeCraft window learns of a new address when it is
  next focused, as with every setting.) If the key can't be saved the address before is
  set again. A run that goes on while its server's address and key change sends nothing more.
- **Models are read, not shipped.** `models.catalog_refresh` publishes them as catalog models in place
  of those read before (`engine::model_catalogs`), as plugins do, so pickers, quotes and runs need
  nothing of their own. They aren't saved: a list on disk would offer models a key may no longer use.
  Reading them at start takes one keychain read, for people who set LiteLLM up only.
- **What a model makes** comes from the server's `mode`. `/model_group/info` answers `chat` for a model
  it doesn't know, so a `chat` without any price or token limit, and a name that says image, counts as
  unknown. Unknown kinds go by name rather than being left out, since many keys may read names only,
  and say so. Kinds without a card are counted, not offered.
- **Images have an adapter of their own** (`litellm-images`) rather than the OpenAI Images one at another
  address: sizes and qualities differ by model, so it sends one only when it was chosen, and takes
  links as well as image data. The adapter fetches links itself, at once and
  without the key, since nothing after it does; a server elsewhere may not link into a private network.
- **Prices quote nothing**, as decided for custom endpoints
  ([#961](2026-11-03-custom-endpoint-cost.md)): the server's price is shown in the description, the run
  is priced by usage, and a reported `0` is no report. That record's per-endpoint price rules and the
  switch for trusting reported costs are still open; until then a LiteLLM server's nonzero report is
  taken, as it was for the chat adapter before.
- **Not here:** OpenRouter's lists (#1075), reference images, speech and video through LiteLLM, and the
  browser, whose `fetch` follows redirects with the key.
