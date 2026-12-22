## 2026-12-22 · A stopped card stays stopped for its run

Stopping a card asked only its live jobs to stop. A technique's next step, the items that had
already got through a step, or the card after one with several variations had no job yet, so they
were sent, and billed, once the stopped job ended or its provider refused the cancel.

Now the run remembers the stop. From then on:

- **No new job is sent for the card in that run**: not its later steps, remaining items or
  variations, whatever becomes of the job that is out.
- **Cards that wait on it aren't sent either**, however far down. Cards that don't wait on it carry
  on. A job of theirs that waits in the queue, or to try again, is stopped, even one whose request an
  earlier run or attempt may have sent. One that is running, or is only asked about because the
  provider has it, goes on, but it sends no further request. The job's runner checks that right
  before it sends one, so it holds while the project is being saved too, when the host takes in
  nothing its jobs report. Results already made are kept (a finished first step of a technique is
  held, as any paid result its card can't take).
- **They read as stopped, not failed**: `RunNotice::Stopped`, a `run.jobs` row with `skipped: true`
  and "Stopped" under the card. No budget is held for them, since a job reserves its cost only when it
  starts.
- **Running the card again is a new run** and works as usual. The queue's **Retry and continue**
  takes the cards behind it along. It never pays for the same thing twice on the side: it isn't
  offered while a result of those cards is held or once the card's own was kept, nor when it would
  bring along another card that may have been charged. That one has its own **Retry**.

Cancelling a single job (`run.cancel`, **Cancel** on a queue row) counts as stopping its card when its
step has no other item or variation: the run would have ended there had the provider obeyed, so a refusal
must not start the next paid job. One of several variations or items is still stopped alone.

The stop outlives the run host's frame and the process. A run accepted but not started stops the card
before anything is sent. A job that was sent is saved as stopped in the run journal: after a restart
its provider is asked to stop it again, and it is followed to its end if that is refused. A request
that was staged but not known to have been sent is not sent again; as it may have arrived, its cost
stays unresolved, and running the card again asks for it under its old key. That goes for a request an
earlier run left too, when the card was run again and stopped before it was sent again. A run stopped
before it started may never start, so that is noted when it is stopped, for one card or for
everything. A stop is about the runs there are: what a later run of the card leaves behind isn't
stopped by it.

*Rejected:* letting cards after a stopped one run from what it had already made. It would spend money
right after the person said stop, on a partial result.
