## 2026-12-22 · After a cancel, the job's own state decides

`Provider::cancel` answered `Ok` for two different things: "it is stopped" and "the request was
taken". fal, Replicate, Comfy Cloud and plugin providers also say yes when the job has already
finished, or finishes before the cancel gets to it. The runner took any `Ok` for a stopped job,
dropped its handle, and the result that was paid for was never fetched.

Now one place decides, for every provider (`task::stop`):

- **`Ok` from `cancel` means only that the request was taken.** The runner then asks how the job is
  doing. Finished: the result is returned like any other, charged and put on its card. Failed, or
  not known to the provider: it is stopped. Still queued or running: it is asked again, for up to
  15 seconds.
- **A job that hasn't ended by then, or whose state can't be read, is followed to its end**, exactly
  as when the provider refuses the cancel. If it does stop later, it counts as cancelled. It isn't
  shown as refused, though: ComfyUI stops only between two steps, which may take a minute. The queue
  says "Asked to stop; still running", and "Cancel refused; still running" (with `cancel_refused` in
  `run.jobs`) only when the provider said no or didn't answer. Either adds "(may be billed)" for a
  job that costs something, not for a free one.
- The same goes for the cancel NodeCraft sends when a job passes its time limit: one that finishes
  just then keeps its result.
- **What is left to an adapter is not to destroy the result.** One whose API stops a job by deleting
  it reads the job first and refuses once it has finished.

What a card is stopped for doesn't change: a job that finishes anyway is recorded, and nothing that
waits on the card is sent.

What each adapter's `cancel` does for a job that has finished, or finishes meanwhile:

| Adapter | Answer | Result |
|---|---|---|
| `fal` | `Ok` for all four documented answers, `ALREADY_COMPLETED` included | was lost, kept now |
| `replicate`, `comfy_cloud` | `Ok`, whatever state the reply names | was lost, kept now |
| plugin providers (`broker`) | `Ok` for any 2xx | was lost, kept now; a `DELETE` reads the job first. The job is over once its status is one the template lists as failed, or `cancelled`, `canceled` or `aborted` |
| `higgsfield` | an error once the job has started; `Ok` while queued | kept; one that starts all the same is kept now too |
| `runway`, `seedance` | read the job first, an error once it has finished | kept |
| `comfyui` | `Ok`: a job that has finished has nothing to stop, and only a queued or running one is touched. The same for a prompt whose partner nodes cost credits | was lost, kept now |
| `bfl`, `deepgram`, `elevenlabs`, `gemini_images`, `gemini_llm`, `gemini_video`, `google_cloud` (images, speech, Veo), `huggingface`, `kling`, `magnific`, `meshy`, `openai_audio`, `openai_images`, `seedream`, `stability`, `tripo` | always an error: no way to stop a job | kept |
| `llm` | `Ok`, but there is no job: it answers the request itself | nothing to lose |

Runway stops a job by deleting it, so one that finishes between the read and the delete can still
lose its result there. Its API offers nothing better.

*Rejected:* having every adapter work out whether the job finished first and answer with an error,
as Runway and Seedance do. Each would need its own check, a new one could forget it, and a job that
finishes just after the check would still be lost.
