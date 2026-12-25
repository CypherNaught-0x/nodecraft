## 2026-12-22 · Provider limits: turns, changed limits and saying what a job waits for (#1239)

- **Taking turns.** Runs that hold no slot on a full lane go in the order they last had one. Fewer
  slots first, as decided in
  [A provider's own limit on jobs at once holds over every run](2026-12-22-provider-limits-over-every-run.md),
  wasn't enough on a lane with one slot, such as a ComfyUI server with one GPU: a batch gave its slot
  back and took it again in one go, and another run waited until the batch was done.
- **A changed limit holds from the next job on.** The limit belongs to the shared lane, not to the
  run that brought it. A run that started under the old one keeps to the new one, and runs that wait
  look again at once. Jobs that already run carry on. Lanes without a limit are counted too, so that
  one set later counts what runs already.
- **No deadlock.** A job takes its one slot when it starts, holds no other, and gives it back however
  it ends: done, refused, stopped, or its worker gone.
- **Said in the queue.** A job that could start but for another run's jobs says "Waiting for another
  run" (`waiting_for_another_run` in `run.jobs`). One that waits for its own run's jobs is "Queued"
  as before.
- **Not counted, still.** Other programs that use the same account or server.
