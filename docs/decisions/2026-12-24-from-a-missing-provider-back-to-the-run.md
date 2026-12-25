## 2026-12-24 · From a run without its provider to the key and back (#1261)

A first run ended at "no provider is set up", with two panels to choose from and no way back to the run.

- **The question names what the card's model needs** and leads there: API keys with that provider chosen, or the ComfyUI servers
  panel. The run waits, and both panels say so. One that goes on after a failure is asked for again with the cards it leaves behind a batch.
- **It is told one way,** in the question, for every run a person starts in the window, whether or not another provider is set up.
  A notice said it before where one was. Several missing providers are one question: its button is for the first, a line names the
  others, and each panel that is done opens the next. The engine's words stay as they are for the CLI, MCP and agents. What no key
  and no server puts right, such as a locked keychain, is still an error notice.
- **What else is in the way** is in the same question, by the names of the cards: a missing result, an empty prompt. That the
  card has no provider to go to isn't said a second time there. Run from here asks for the providers of the cards it would
  take in, also while something else stops it.
- **The run that waits stays the run it was:** Run from here, or one that goes on with its cards between. It is worked out anew on the canvas as
  it is then, so a card that was bypassed meanwhile is out of it and its provider isn't asked for any more.
- **Saving a key starts nothing.** The run is asked for again, with a new quote and the same question as any other, also with
  [Start without asking](2026-12-24-start-without-asking.md) on. Only a key saved in this window's panel does that, not one another window or the
  command line saved. AWS access keys count for a run that waits for Bedrock's key; the second one is asked for next.
  Over a question or on another canvas a notice offers it instead.
- **Links to key pages are in one table,** `engine::provider_guide::key_page`, with the page of the provider's documentation that
  names each. They are `https` addresses of the provider and were opened when they were added. An account without one has no link:
  a guess could take somebody to the wrong site with their password. The browser is only opened on a click.
- **"Ready" is what the settings say:** the account is on the list of keys, or the server has an address. Neither a key nor a
  provider is asked for it. How many models a key opens is counted in the catalog, so it says nothing of an account's own limits;
  a model that a provider refuses to an account says that on its card once a run found out.
  A reply that its adapter doesn't take for a refusal is never told that way, and where a charge can't be ruled out the notice says
  so, as the card does.
- **The local ComfyUI is looked for on a press only.** **Use the server on this computer** fills in `http://127.0.0.1:8188` and
  asks it for its nodes. While that panel is open the answer stands in it alone; a notice has it otherwise, and goes when the panel opens. No port is searched: the answer names the address, and what to look at if nothing or something else is there.
