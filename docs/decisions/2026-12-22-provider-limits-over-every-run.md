## 2026-12-22 · A provider's own limit on jobs at once holds over every run

Amended by [turns, changed limits and saying what a job waits for](2026-12-22-provider-limits-take-turns.md).

- **Which limits are shared.** Limits that belong to an account or a machine: an adapter's
  `Provider::max_jobs_at_once`, a ComfyUI server's `max_jobs` and a provider package's
  `concurrency`. The general limits (16 jobs, 4 on a provider) still hold within each run. This
  replaces "it is not a cap across concurrent runs" in the
  [ComfyUI servers record](2026-10-23-comfy-servers.md): two runs on a one-GPU server set to 1 used
  to send it two jobs.
- **Where.** `nodecraft_exec::lanes::SharedLanes`, held by the run host. Each run keeps its own
  scheduler, which asks it for a slot before starting a job on such a lane and gives it back when
  the attempt ends, the run ends or the scheduler is dropped.
- **Fair, not first come.** While another run waits for a lane and holds fewer of its slots, a run
  can't take one more. Otherwise a batch of hundreds would keep a single card started later
  waiting until the batch is done.
- **The numbers.** Black Forest Labs 6, Meshy 10, Tripo 5: the lowest limit each documents for a
  paid account. Higher plans could go faster, but NodeCraft can't tell the plan from the key, and a
  job over the limit is refused rather than queued by the provider. Seedance has no number because
  ModelArk keeps extra tasks in its own queue.
- **Not counted.** Jobs picked up again after a restart (they are only polled) and other programs
  using the same account. A provider's rate-limit refusal is still retried with back-off.
