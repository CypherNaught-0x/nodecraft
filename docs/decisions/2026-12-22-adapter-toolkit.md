## 2026-12-22 · One adapter toolkit, and one suite every adapter must pass

- **What adapters do the same way is written once.** `crates/providers/src/common.rs` reads
  `Retry-After`, checks a parameter against its choices or as a count, writes data URIs and fetches
  finished files; `reason.rs` cleans a provider's words and names a lost connection. Error tables
  that two adapters share have a module of their own (`modelark.rs`, `openai_error.rs`,
  `gemini_error.rs`). Request bodies stay in each adapter: they are the provider's format, and what
  went over the wire did not change.
- **`conformance_tests.rs` holds every adapter to the same promises:** a documented refusal releases
  its charge and says why, a rate limit keeps the wait it asked for, a missing file is fetched again,
  cancelling a finished job keeps its result, and the key is never shown. Each adapter gives one row
  of fixtures. A new adapter adds its row; what is particular to it stays in its own tests.
- **A finished file that can't be fetched is always worth another try**, after the wait its host
  asked for. The job is paid for, and the next poll reads a fresh link. Seven adapters used to drop
  that wait. Magnific gave up on a 403, 404 or 410 and Gemini Video on a 404 or 410; both now poll
  again, and a Gemini file that is really gone is reported by that poll.
- **OpenAI Images and Gemini Images now prove refusals** like the other adapters of the same two
  companies, from the same error tables. Before, every failed request kept its charge as possibly
  billed and a rate limit ended the run. This narrows "every sent request is uncertain" in the
  [OpenAI Images record](2026-10-18-openai-images-adapter.md); a 5xx, a lost reply, a safety refusal
  and an error the table doesn't list stay possibly billed and are never sent again on their own.
- **Deepgram's and OpenAI's own words are shown for a documented refusal**, through the shared
  filter. This replaces "provider error text is never published" in the
  [Deepgram record](2026-10-24-deepgram-file-transcription.md). Any other reply of theirs is still
  never quoted, since it could hold transcript text.
- **Left as they are:** Magnific's `Retry-After` reader, which refuses a repeated header; Runway's
  count, which takes digits only; chat clients and plugin providers, which have their own transport
  rules.

Magnific documents no body for a 429, so one keeps its charge. None of this was run against a paid
service.
