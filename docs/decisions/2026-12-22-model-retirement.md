## 2026-12-22 · Models their provider switches off

- **The date is data.** A catalog model may carry `retires = { on, replacement }`. A label that
  mentions a date can't stop a run, and a model that quietly disappears from the catalog leaves
  saved projects with an id nobody can explain.
- **It ends on the announced day, in UTC.** Providers announce a day, not an hour. Stopping at its
  start may cost a few hours of use; stopping later would let a run fail at the provider.
- **The entry stays.** Pickers, model selection and model changes stop offering the model, and
  `run.quote`, `run.estimate` and `run.start` refuse it before anything is sent. The id still
  resolves, so an old project opens, shows its settings and results, and says what to switch to.
- **Nobody's card changes by itself.** The card's notice opens the ordinary model change
  (`node.model_preview`, then `node.set_model`) with its report of what is kept, dropped and reset.
  Price, voices and output format differ between models, so the person decides.
- **Today comes from the session.** `Calendar` is a session resource (the system clock when none is
  installed), so tests and hosts can set the day. A test that uses a model with an announced end
  installs `Calendar::fixed`; otherwise it starts failing on that day.
- **The bundled starters need a new version before 2027-01-14.** Eight of them (batch-cross,
  batch-zip, csv-batch, document-prompt, folder, generate-text, prompt-helper, prompt-list) use
  `openai.gpt-4.1-mini`. Their source here now uses `openai.gpt-6-luna`, but published archives are
  immutable: the templates repository has to publish version 2 of each and this repository has to
  move its pin. Until then an added starter shows the card's notice and its model change. A test
  lists the eight, and fails if another starter joins them or once they are replaced.
- **Dates known today:** `openai-audio.mini-tts` 2027-01-06, `openai.gpt-4.1-mini` 2027-01-14,
  `google-gemini-images.2.5-flash` 2027-03-15.
