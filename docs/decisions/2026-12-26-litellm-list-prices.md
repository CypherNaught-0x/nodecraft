## 2026-12-26 · LiteLLM's list prices are shown, and stay out of quotes (#1284)

A model of a LiteLLM server said "Usage based" and its card "Price not known", also where the server lists a
price. Only text models had theirs, in the description.

- **A list price is something to go by, not a price.** Quotes, caps and budgets stay as decided in #961: the
  step is unpriced, any cap blocks it, and a run needs the unknown-price consent. A server may charge
  something else than it lists, and per token nobody knows the amount beforehand. So the words are "listed"
  and "List price", and the button keeps "Price not known".
- **What is read.** Per image, per image token in and out, per text token in and out, and per image of a
  size (`_1K`, `_2K` and so on). `input_cost_per_image` alone on an image model is the price of an image made:
  that is how LiteLLM's own price list uses it, for some models with the same per pixel in `input_cost_per_pixel`. Prices per pixel, for batch, flex and priority service and
  for cached input aren't shown; the first says nothing without a size, the others don't hold for these runs.
- **Zero means that nobody entered a price.** LiteLLM lists 0 for a self-hosted model without one, so it is left out and never
  called free. Text, negative and absurd values (above 1,000 USD an image or 10,000 USD per million tokens)
  are ignored as well. None of them hides the model. A number written as text counted for text
  models before; it no longer does.
- **To the nearest micro-dollar.** Charges are rounded up; a list price is only shown, and rounding up made
  1.6000000000000001e-06 a token, what a division leaves behind, 1.600001 USD per million. What isn't zero is never shown as less than
  0.000001 USD.
- **One deployment's prices.** A name may stand for several deployments. The first that lists a price is
  shown whole, never a mix.
- **Prices belong to a key, not to the model.** Models are one entry for all keys
  ([decision](2026-12-26-litellm-models-of-named-keys.md)), but their servers may list different prices. So
  they are kept beside the catalog, by server, and no longer in the description. A card shows that of
  the key it runs on, the picker that of the key the card would get with the model (its own key for the model it has already, which it keeps), and nothing where the
  chosen cards' servers disagree or a key's server hasn't answered.
- **The last run is the card's own**, on the model and key it has now, all its jobs together, from the usage log. It is said as
  "at least" when some of them didn't report a cost, and not at all when none did. While a run goes on, the one before it is the last: the run host tells the
  session which runs of which steps aren't done, so that MCP and the control channel don't take a part for the whole either. A job from before a restart holds back
  its own step alone, also while it only waits for its provider. The journal has the Technique's card for a step inside one, and the
  provider's own name of the model; the usage log has the step and the catalog's id, so they are read there, and the journal keeps its format. Its charge goes to that step and to the
  model's id in the catalog too, as those before the restart did. A run that failed without a charge isn't in the log, so the one before it counts.
- **Only where the price isn't known.** A card whose price is known doesn't say them while that is worked out
  again either, or it would grow and shrink with every edit. What to expect is what came of it last time with this
  model, or else whether the model is billed by usage.
- **The CLI, MCP and the control channel** have the list prices too: `models.catalog_status {prices: true}` lists them with
  their keys, and `run.quote` gives `listed` in `usual`, and `last`. `nodecraft-cli quote` prints the list price alone: the
  last run is known only where the usage log is, in the app and so over the bridge and the control channel. The CLI
  reads totals of what other programs spent, not their logs, and a log beside them would count everything twice.
