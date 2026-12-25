## 2026-12-22 · The desktop's live rounds may do twenty times the browser's work

A live round's quota was 100,000,000 units everywhere. The default blur of a 4-megapixel photo
costs a little more than that, so an ordinary edit ended with "Live action work budget reached" on
the card, though the desktop finishes it in well under a second.

- **2,000,000,000 units on the desktop, the CLI and the server; 100,000,000 in the browser.** The
  first run rounds on a worker thread, where a longer one holds nobody up and an edit that
  supersedes it cancels it within a few rows. The browser takes a round's jobs in turn with
  drawing, so it keeps the small quota. Any one image operation is limited to 1,000,000,000 on
  its own, so on the desktop none is refused live that an explicit run would do.
- **Still work, not time.** The count is the CPU reference's, whichever of the CPU and GPU did it:
  whether an edit refreshes on its own must not depend on the machine or how busy it is.
- **Still a limit.** A pathological document or a long chain on huge images ends with the same
  message and waits for an explicit run.

Amends the quota in [2026-10-27 · Cancel superseded live actions and meter each
round](2026-10-27-live-action-work.md); everything else there holds, as does the accounting in
[2026-11-06 · Built-in image actions run on the GPU](2026-11-06-image-actions-on-gpu.md).
