## 2026-12-22 · A render is stopped when it is stuck, not when it is slow

Video operations had one deadline each, counted from when they were asked for: 10 seconds to take a
file in, 600 seconds for a render. Two ordinary things broke that. A video waiting behind other
videos used its time up in the queue and failed without having started. A long or large render on a
slow machine was killed at the deadline while it was working fine, and everything it had made was
lost.

- **The clock starts when a worker picks the operation up.** Waiting is not failing. The queue is
  bounded (32 jobs) and cancelling still ends a waiting job at once, so nothing waits unseen.
  A render waiting for the one render slot waits as long as it takes, too: its card says so, and
  the render ahead of it is stopped if it gets stuck.
- **An encoder is stopped after 5 minutes without progress.** FFmpeg writes how many frames it has
  made (`-progress pipe:1`); that count is what counts as progress, and it also drives the
  percentage on the card. Time is counted in steps of at most a second, so a laptop that slept
  isn't taken for a stuck encoder.
- **A total budget stays as a backstop,** in proportion to the pixels asked for and at most a day.
  It only ends a render that keeps crawling. Nothing should be tuned to reach it.

Taking in a file and reading a frame keep their short fixed limits: they are bounded by size, and a
card shouldn't wait on them for minutes.

What FFmpeg wrote when it failed is now kept, as up to three lines with paths and addresses removed.
It goes to the failed job's `detail`, which is gone with the queue entry, and never into the error
itself: our messages stay plain and stable, and tool output is neither.
