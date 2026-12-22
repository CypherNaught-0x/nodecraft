## 2026-12-22 · "Up to" prices for models billed by measured usage

- **A bound beats "usage based".** An unknown price asks for blind consent and can't run under a
  budget cap. Where the provider publishes a unit price, the most a run can cost follows from the
  card's settings, so the quote shows it as "up to" and the budget reserves it.
- **One flag, `up_to`, on the ordinary pricing rules.** A range type would need a lower bound that
  no provider promises. The amount stays one number everywhere it is added, capped and accepted, and
  the flag goes with it wherever it is shown: the confirmation, the queue, `run.jobs`, the command
  line's quotes and the HTTP server's `cost`.
- **Open points are read the dearer way.** fal doesn't define its megapixel (1,000,000 pixels gives
  the larger count, so 1024 x 1024 is two) or say whether part of a video second counts whole (it
  does here), and Kokoro's "characters" are counted as UTF-8 bytes.
- **The reserved amount is what gets recorded** when the provider reports no cost of its own. The
  usage log may then say more than the provider's bill, never less.
- **No guessed prices.** ESRGAN bills compute seconds with no published time per image, and Kling
  2.1 Master and Kling 1.6 are no longer on Kling's price pages (read 2026-12-22), so they stay
  `by_usage`. Kling 2.5 Turbo and Kling Image 2.1 use the pay-as-you-go rate; prepaid packs are
  cheaper.
- **OpenAI Realtime speech** is bounded by its token limit: see
  `2026-12-22-openai-realtime-speech.md`.
