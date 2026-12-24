## 2026-12-22 · Showing and reusing a result's settings (#1232)

A result's settings, seed, inputs, time and cost can be read and put back on its card or on a new
one. Everything comes from the record a run keeps with its result
([settings record](2026-10-20-generation-settings.md)). Nothing is worked out afterwards.

**One reading, shared with recipes.** `result_settings` uses the same functions as
[recipes](2026-12-22-recipes-in-images.md) for which catalog model a call names, how a recorded
value fits a model's contract, how inputs are wired again and what is taken out of texts. A change
to one of those rules changes both. Details show more than a recipe holds (a setting with a name
the catalog doesn't know, the card an input came from, the cost), because they stay in the project.
They still never show a key, an address, a file path, or which account or server made the result.

**Shown texts are cleaned, restored ones aren't.** Putting settings back writes the recorded prompt
as it was, since it stays in the same project where it already stands. The answer of the command
names settings and never repeats their values.

**A vanished model or setting is named, never replaced.** A model that is gone or switched off
refuses the whole restore: settings without their model would be a guess. The seed alone still goes
back. A setting the model no longer has, or whose value it no longer takes, is left out and named,
and the card keeps what it has there. A changed catalog version is only a remark: it also changes
when NodeCraft describes a model in more detail.

**A setting that wasn't sent** goes back to its default only when every mode of the model would
have sent it and the recorded settings didn't switch it off. Otherwise nobody knows what the card had, so
it stays.

**The result says which seeds were drawn.** `JobSettings.drawn` lists the settings whose seed the
run chose. An empty list means the person had set them; no list at all is a result from before
this, where nobody knows. "Use these settings" clears a fixed seed when the result's was drawn,
because that is what the card had: no fixed seed. A drawn number becomes a fixed seed only through
**Reuse this seed** (`what: "seed"`) or `what: "both"`. When who chose it isn't known, the card's
seed is left alone and the answer says so.

**Wires stay.** Restoring changes parameters only. A prompt that comes through a wire isn't
replaced, and neither is an input: the answer says so. A model whose inputs don't fit the wires is
refused, with a new card as the way to have it. A new card is wired to what the recorded inputs
came from while that still holds the same thing, and to a new source card otherwise.

**A running card** can be changed, as by hand: a run works on the settings it was admitted with.
Restoring is refused wherever the same edit by hand is.

**A result keeps the keys of its model calls.** `Generation.job_keys` lists the idempotency keys of
every call behind a result, so its charges are found exactly in this computer's usage log, which stays
outside the project. The list takes in what the settings can't show: the calls of the cards inside a
Technique, whose charges are logged under ids that are on no canvas, and those of earlier runs, when a
result completes a partial one or a lost job was sent again under its old key. A call that was stopped
before anything was sent for it isn't in the list; when that isn't certain yet, it is. A Technique that
called no model has an empty list. A copy of another card's result has none, because that charge isn't its
own: a reused result, the results of a [copied canvas](2026-12-22-new-project-and-canvases.md) and the
examples in a published Technique, which don't keep the units and the time a provider reported either. The
keys say nothing about an account or a provider, and files without them load and are written as before.

**Cost is for the whole result, and unknown isn't free.** With its keys a result is certain: one without a
charge says "No charge recorded on this computer". An older result is matched by the run that made its
id, which misses what a run before it was charged; it then says that the cost isn't known, or that the
other calls may have been charged earlier. A failed job that may have been charged counts for the result
it was sent for. An estimate, an open charge and a call whose price isn't known are each said.

**A Technique's result has no settings.** A run records what the Technique gives back, not what the cards
inside it were sent, so Details says that, and what they cost together. Keeping the inner settings would
store a whole version's worth of prompts and inputs with every result.

**One panel, many ways in.** Result details is a panel in the dock, not a window per place. It
shows one result; comparing two is a separate task. `result_settings::differences` already lists
which recorded settings differ between two results, by the same reading, for that.
The panel asks `Session::result_settings`, which gives what the command answers before it is JSON:
reading that JSON back took room in the browser module. The whole feature adds about 122 kB to it, about
twice what was aimed for. That is accepted: the module stays well inside its budget of 24,000,000 bytes, and
the growth is spread over so many functions that no one saving is worth what it would take away.

**The history search reads prompts.** `library.history` matches the cleaned text, so a search can't
confirm what was taken out. It no longer fills in the card's model now for a result that recorded
none: `recorded` is false and `model` is null. `model` stays the provider's id; `model_name` is what the
catalog calls the model, as Details says it, and the search finds a result by either.
