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
  without its project or its provider, or that its provider's key or address was changed. Before, a refused one
  said nothing about money, and none was listed. One whose provider reports that it failed says so too, as long as
  the log has its charge open.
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
  run, so a later row doesn't make up for a lost one. A job with a known price that a program still has out isn't counted;
  one without is, as nobody can tell it from one that a crash cut off. The standalone MCP server, which prices but
  starts no run, doesn't look.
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
  its idempotency key means nothing, and it would be bought twice. After the run it is asked for only if the key in
  use is the very one it was sent with. Otherwise a new one is sent under a key of its own, `run.quote` says so
  before, and the usage log has a charge for each. Under the old key the two would have been one entry. If both
  keys are of one account after all, the result of the old request is bought a second time; the warning comes
  first. That is also so after new temporary AWS credentials and after another address was set for the provider:
  another server doesn't know the request. Someone's own ComfyUI server knows its jobs whatever its token, so
  nothing changes there.
- **Which key that was is saved with each request.** Each window used to note that it had replaced a key, so one
  that another window or the command line changed, or that was simply another one at the next start, went
  unnoticed: the request went to the new account without a warning, by itself after a crash, and two possible
  charges counted as one. Now the journal has a mark of the key beside the request (`Submitted::sent_with`,
  `crates/engine/src/key_marks.rs`), and whoever resumes, asks for or warns of it compares that with the mark of
  the key in use. Saving the same key again changes nothing, and a key that is put back is the first one again.
  The mark covers all that an adapter read from the key store when it was built (AWS has up to four secrets, a
  local proxy may have none) and the address a person set.
- **No key can be read from a mark, or tried on it.** It is 64 bits of a BLAKE3 hash keyed with 32 random bytes of
  this installation. A plain hash, or one with a salt that is written beside it, would let whoever gets the journal
  try keys on it. The secret is made at the first start and kept as `key-marks.secret`, readable by this user
  alone, in the app's private `recovery` folder. It isn't in the keychain, which can ask the person or be locked
  just when a journal is read. Someone who can read that folder as this user could compare a key they already have
  with a mark; they could ask the keychain as well. The mark is written into the journal alone: never into a project, a session
  that is shared, an export, the common spending record, a log, an error or what a command or MCP answers, and it
  prints as nothing. The browser keeps no journal, so its secret is gone with the page.
- **Where nobody knows, a person is asked.** A request saved by an earlier version has no mark, nor has one whose
  key couldn't be read. A launch never sends it by itself; its card's next run buys it anew, and the question
  says that NodeCraft can't tell whether it was sent from the account in use (`account_unknown` in `run.quote`).
  If the secret is lost, no old mark fits any more, and every such request counts as another account's. A batch
  item whose key only its partial result kept is bought anew as well while a log has its charge open or decided, for
  nothing says which key it was sent with. That may be the log of another program on this computer: `nodecraft-cli`
  and a second window have logs of their own, and all of them are joined later, where one key would be one charge
  for two bills. The app reads the logs of programs that still run as well, and reads them again when it takes over that
  of one that ended. If such a program can't read those logs it buys the item anew too, and `nodecraft-cli` says why.
  The app passes over one it can't read, which stays in the folder for good: else every batch begun on another
  computer would be paid for twice from then on. **Where no log on this computer knows the
  job, it is asked for under its old key:** that is a batch finished on another computer, which must not pay twice
  for it. If such a request is turned away, the card says that its next run looks for the job first and may pay for
  it a second time. Older journals are read as before. 0.6.0 could already not read a
  journal with the requests this version keeps, and moves it aside.
- **A request without a known price is noted before it goes out.** No charge is reserved for it, so what is saved
  before the request is sent says that it may have been billed; a program without a journal writes it into the common
  record. The note is taken back, there too, when the provider provably took nothing or an amount is known, and becomes that of
  a finished job when it ends well. So a crash leaves the note, and the card's next run warns, whatever its
  provider does with keys. Before, only a request that its adapter had prepared was noted, and by the launch after
  the crash; any other was bought again unwarned. Free work is never noted.
- **A window learns of a key another one saved as soon as it is used again.** The settings say when each account's
  key was last saved or removed (`[keys] changed`; nothing about the key), because a replaced key changed nothing
  there before. Until then the window goes on with the key it has. A key changed by `nodecraft-cli` or in the keychain itself is found
  when an adapter is next built, at the latest at the next start. That costs nothing twice: the comparison is with
  the key that is really used.
- **Such a request waits for nobody.** Nothing is asked for it any more, so it isn't kept waiting for its provider
  or its project to be there again: they may never be, and until then the decision on its charge was refused, it
  counted in the caps as running and an update couldn't be finished. The launch, or the replacement itself,
  settles it as unresolved as soon as the key was compared, and tells once of one that nobody was told of. It
  stays in the journal for its card's next run and the warning before it, for as long as nobody decided on the
  charge.
- **What may have been charged is said once in a place.** A failure can say so by itself, the note on what is left
  of it and the advice for its cause can as well, and the account of charges does too. `run_jobs::names_a_charge`
  tells whether a text already does; the card, the queue, the notices and the sheet then add only what is new. An
  open charge is still never left unsaid.
- **A released charge takes the advice on its result along.** An adapter gives the cause, the doubt and the advice as
  one text, and the note on what is left adds more advice ("run this card again, unchanged, to get its result
  without paying twice"), which is wrong once nothing is kept any more. `run_jobs::without_doubt` drops every
  sentence that leaves a charge open and the advice after it, and keeps the cause, also where that stands beside the
  doubt in one sentence. A test goes through the adapters' texts with every note, and another reads the adapters'
  sources for texts that speak of a charge as open, so a new wording that isn't known fails it. It sees one text at a
  time and only words such as "may" or "remains" beside "bill", "charge", "spend" or "uncertain"; advice is a
  list of its own (`ADVICE`).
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
- **An answer of that model that is out when NodeCraft crashes isn't noted,** only one that is out when it is closed.

### Known limits

- A batch item that no log on this computer knows is asked for under its kept key without a warning. If the
  provider's account is another one here, that buys it a second time.
- An item whose charge is settled in a log and that an older copy of its project still lists as missing counts once,
  also if another account sells it again.
- While another program has a request without a known price out, a quote here counts it as one that may have been
  charged. That warns too often, never too seldom.
- A program reads the others' logs when it opens a project, not before every run. What one of them loses after that is
  unknown here until the project is opened again or, in the app, until it has taken that log over; and what one of
  them has got or had decided since is still warned of for as long.
- A log of another program that is damaged or from a newer version tells the app nothing. An item that only it knows is
  asked for as one that no log knows. A second window buys such an item anew without saying that a log couldn't be read.
- `may_pay_again` speaks of a card's last run. What an earlier one left open is in Spending only.
- Two keys of one account can't be told from two accounts. After a key is replaced, a lost request is bought again,
  with a warning.
