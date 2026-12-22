## 2026-12-22 · A running job shows its time against the usual one

Several providers report no progress, so a job that takes minutes looked the same as one that hangs.

- A job that has worked for 5 seconds without a reported percentage shows its own clock and what is
  usual: "Generating 1:40, usually about 2 min". Past twice that it says it is taking longer. Waiting in a queue
  doesn't count, and neither does a video render's wait here for another render: its clock stops and
  then goes on.
- **Usual** is the median of the person's last nine finished runs of that model, once there are
  three; until then, the catalog's `latency_s` hint. It is never a countdown or a percentage: the
  provider gave none, and an invented one would be wrong when it matters.
- Times are kept in `run-times.json` beside the run journal, not in it. The journal refuses fields
  it doesn't know, so a new one would stop an older version reading what it needs to resume paid
  jobs. The file is best effort: a damaged or unwritable one is ignored. It holds provider and
  model names and durations, nothing from a project.
- `run.jobs` reports `elapsed_ms` and `typical_ms`, so an agent can tell slow from stuck too.
