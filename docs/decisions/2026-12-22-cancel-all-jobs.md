## 2026-12-22 · One command stops every job, and always asks for `accept_loss`

A run of many cards could only be stopped one job at a time in the queue, while the rest went on
being sent. `run.cancel_all {accept_loss, canvas?, node?}` stops everything still to do, or one card
and [what waits on it](2026-12-22-stopped-cards-stay-stopped.md), and returns how many jobs it is
stopping, how many of those `may_be_billed` because they were already sent, and how many cards were
still `waiting` for their turn.

A run accepted since the host's last frame has no jobs to count. Cancelling everything drops it there
and then, unsent, and counts it in `not_started`; a run accepted after the cancel is a new one and
starts. Cancelling one card stops the card in it before anything is sent, and counts the run in
`not_started` too; the rest of the run goes ahead.

Unlike `run.cancel`, `accept_loss` is a required parameter, even when nothing has been sent yet: which
jobs are out changes between asking and stopping. With `false` it refuses as soon as one was sent,
and says how many were. Being required also keeps it out of the palette, where it could be run by a
slip.

The queue's **Cancel all** and the stop button on a running card pass it, as **Cancel** on a
job does, and the queue states the count under the button. The button is there for two jobs or more,
and also for a single one that something waits behind, even when that job is already stopping. The
line speaks only of the jobs the button stops, and adds those already stopping that may still be
billed; it never says that nothing is charged. A cancel is still no refund: jobs already
sent are followed to their end and what they cost is recorded.
