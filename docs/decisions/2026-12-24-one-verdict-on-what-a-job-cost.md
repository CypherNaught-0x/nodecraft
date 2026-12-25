## 2026-12-24 · One verdict on what a job cost (#1264)

The card, the queue, "needs you", the sheet's bulk retry, `run.jobs` and the cancel commands each
worked out by themselves whether a job may have been charged, and disagreed: the queue said "Not
charged" of a charge a person had released while the card still said "It may still be billed".

- **`JobView::billed` decides, and everything else asks it** (`crates/engine/src/run_jobs/billed.rs`):
  `No`, `Maybe` or `Yes`. The usage log comes first: a charge that a person released, that was let go
  or that a newer job has is `No`, an open one is `Maybe`, a settled one is `Yes`. Only where the log says
  nothing does the way the job ended decide, and there anything short of a refusal stays `Maybe`.
- **Free work, and a result paid for before, is always `No`.** A ComfyUI workflow with paid partner
  nodes has a price nobody knows, so it isn't free.
- **What a person decided reaches everything at once.** The host remembers the cards whose jobs may have
  been charged by the keys they were charged under, so a decision counts after "Clear finished" too. The
  failure on a card, in the queue and in `run.jobs` then loses its "it may have been charged", and the
  advice that came with it.
- **A confirmed charge is said as one** ("It was billed."), and not as an open question.
- **Bulk retry asks something narrower:** whether running a row again may pay a second time for a result
  that was made (`JobView::may_have_been_charged`). A charge confirmed as billed still keeps its row out,
  so nothing is bought twice in bulk. A request that was refused outright doesn't, although its charge
  stays open in the log until the refusal is proven.
- **Another job of the card that finished settles nothing.** Before, a batch's last finished item made
  the host forget the item before it that may have been billed.
- **A job of an earlier session ends like any other.** One that can't be followed any more is listed as a
  failed job, keeps its card out of a bulk retry and says that it may have been charged, whichever way it
  was given up: that it can't be used any more, that its plugin may not ask, that thirty launches went by
  without its project or its provider, or that its provider's key was replaced. Before, a refused one said nothing about money, and none was listed. One whose provider
  reports that it failed says so too, as long as the log has its charge open.
- **A result that arrived is owed, whatever became of it here.** If it no longer fits its card, or came as the
  job was cancelled, it is held and its job counts as billed, also where its price was never known. It
  isn't an open question that a person would have to settle.
- **Of free work nothing is said about money** when it is lost, nor that running it again avoids paying twice.
- **A held result knows itself whether it was paid for** (`HeldView::paid`: one of its jobs cost something, or
  may have). The card, the queue and the price question ask it, not the jobs of the same card that happen to
  be listed. A ComfyUI workflow with partner nodes, and a model without a price, count as paid. The queue
  says that nothing more runs at all only when that many free results wait.
- **A call that never went out isn't one.** The runner knows whether a job's provider was called at all
  (`ProviderRunner::was_called`). A job stopped between its turn and its first request is no longer said to
  have been sent, isn't counted among the model calls behind a result, and leaves no doubt about a charge.
  Anything that may have left this computer still counts.
- **What several results lack is said with how often** ("1 file was left in … (3 times)"): a server names
  the files of every job alike, so the same words can stand for as many files as there are jobs.
- **A batch none of whose items came back keeps its keys too.** There is no result to keep them in, so the
  run host does: a request whose reply was lost is now saved in the journal for its key alone, where its
  provider answers a key it knows with the job it has. A launch sends nothing for it. The card's next run
  asks under the old key, as it already did within one session.
- **A provider that ignores keys can't be asked, so the next run buys again, and says so first.**
  Sending the old key there would run and bill the job once more while the log shows one charge. The card
  says that the request may have been charged and that running it again buys a new one, and `run.quote`
  lists such cards in `may_pay_again` with how many requests of their last run are meant. The price question
  gets it from there. It covers every request that may have been charged, brought
  no result and isn't asked for again, whatever the reason, also after a restart (it is read off the usage
  log), and ends when a person settles the charge or the card has run again.
- **The in-canvas agent never decides that by itself.** What a run may pay for a second time is part of what
  the command would do (`RunImpact::pays_again`). It is a line of what a person approves, and in auto mode
  such a run waits for a yes like one without a known price, however little it costs. A model that only reads
  `may_pay_again` might not mention it.
- **`nodecraft-cli` learns it from the other programs.** Each command is a program of its own with an empty
  log, so by itself it would never know. `quote`, `run` and `batch` read what every program last sent for a card
  from the common spending record: the logs of those that ended or still run, and the app's journal. That
  changes nothing there. `run` and `batch` say it on stderr before anything is sent, also when they then stop
  for want of `--yes`. What can't be read is said too, never taken for nothing. The rows of a batch are the parts of one
  run, so a later row doesn't make up for a lost one. A job that a program still has out isn't counted, and the
  standalone MCP server, which prices but starts no run, doesn't look.
- **A run keeps its own files, so opening another project doesn't break it.** The media of the open project
  go when another takes its place, or the same one is opened again, and the next step of a Technique then
  failed before anything was sent, although it was paid up to there. A run now has the project's media as
  they were when it began and adds what its steps make (`run_host/run_files.rs`). They are shared, not copied.
  Ending the run instead would have thrown away an order the person had confirmed, for nothing.
- **Its results are its own project's.** While another project is open they are held, and nothing of them, not
  even a file, goes into that one, also where both have a canvas with the same id. If its own project is open
  again by the time the last step is done, the result goes on its card, with what earlier steps or batch
  items made before. Anything sent after the switch belongs to the run's project as well: its charge, what is
  followed after a restart, and what the next run takes up.
- **While a project is being read, results wait.** The session takes nothing in then, and a result that came in
  that moment was held as if it had been refused.
- **Switching projects isn't asked about because a run is going.** Nothing is lost by it, and nothing is bought
  that wasn't confirmed. It is said: in the question about unsaved changes, with the advice to save a project
  that has no file yet, and after the other project has opened. Starting a new project said it already.
- **A replaced key holds at once, also for runs that are going.** New runs read it already; a run in progress
  went on with the adapters it began with, so its later jobs went out with the old key. An adapter's key can
  now change under a run (`crates/engine/src/provider_keys.rs`): what wasn't sent yet waits until the new key is
  read, and a removed or unreadable one ends it before anything is sent, saying what to do. Only runs with a
  key of that account are touched. The browser says whose key changed as the desktop does, also when a command
  saved it, so another provider's key changes nothing there either. A question that is open while a key is saved or
  removed can't be accepted any more, since what it says goes for the old key: it asks for the price again.
- **A job that was sent is followed with whichever key works.** First with the one it was sent with. If the
  provider refuses that, the others of this session are asked, the newest first. Only one that has the job
  settles anything: another account answers that it knows no such job, and then the job still may have been
  charged.
- **A request whose reply was lost goes only to the account it was sent to,** within its run: under another one
  its idempotency key means nothing, and it would be bought twice. A later run has the new key alone, and nobody
  here knows whether both are of one account. So it doesn't ask for such a request: it sends a new one under a
  key of its own, `run.quote` says so before, and the usage log has a charge for each. Under the old key the two
  would have been one entry. What was sent before the replacement is marked in the journal
  (`Submitted::key_replaced`), so a restart knows it too, sends nothing by itself and says why. What is sent with
  the new key is asked for as ever. If both keys are of one account after all, the result of the old request is
  bought a second time; the warning comes first. A ComfyUI server knows its jobs whatever the key, so nothing changes there.
- **Such a request waits for nobody.** Nothing is asked for it any more, so it isn't kept waiting for its provider
  or its project to be there again: they may never be, and until then the decision on its charge was refused, it
  counted in the caps as running and an update couldn't be finished. The launch, or the replacement itself,
  settles it as unresolved and tells once of one that nobody was told of. It stays in the journal for its card's
  next run and the warning before it, for as long as nobody decided on the charge.
- **What may have been charged is said once in a place.** A failure can say so by itself, the note on what is left
  of it and the advice for its cause can as well, and the account of charges does too. `run_jobs::names_a_charge`
  tells whether a text already does; the card, the queue, the notices and the sheet then add only what is new. An
  open charge is still never left unsaid.
- **One verdict, also for starting without a question.** Why a small run asks although it could
  [start](2026-12-24-start-without-asking.md) is read off `JobView::billed` as well. `run.quote` lists in
  `asked_again` the cards whose last run left requests that may have been charged and are asked for again under the
  key they had: nothing is bought twice there, so it is no warning, but it is a reason to ask, after a restart too.
- **A job that is cancelled as its key is refused ends as cancelled** if another key stops it. It may have been
  charged until then, and stays open.
- **The agent's own chat model is in Spending, as a kind of its own.** It is asked outside of any run, so
  nothing wrote down what it cost. Each answer is now charged as the provider reports it, else by its tokens at
  the catalog's rates, under `agent-chat/<model>`: the log keeps its format, older versions read it, and the
  usual price of a card isn't mixed up with that of a conversation. Without a price the sidebar and Spending
  say that it isn't counted. An answer that nobody waits for any more is charged like any other, and a request
  without one is noted as possibly billed. Servers on this computer cost nothing.
- **The caps count it.** It is money from the same account, and a cap on what a session, a project or everything
  may cost would otherwise be wrong by what the person never sees. Once one is used up nothing more is asked.
  What an answer costs is known only afterwards and nothing is reserved for it, so the one that uses a cap up
  is still paid, and can go past it by what it cost. A model without a known price goes on: a cap can't
  hold what nobody can count, and stopping it would leave the agent without most models; it is said instead. The
  most one job may cost isn't meant for a conversation, and what auto mode may accept stays about runs only.
- **What is out when NodeCraft crashes isn't noted,** only what is out when it is closed.
