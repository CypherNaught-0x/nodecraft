## 2026-12-22 · One spending record for every program (#1239)

- **Saved caps hold everywhere.** `nodecraft-cli run`, `batch` and `serve` are held to the caps saved in
  the app's Budgets, read again for every job. `--ignore-budgets` is the one way past them: a flag for
  whoever starts the program, not a command, a parameter, an HTTP field or an MCP tool. What is spent
  with it is recorded all the same. `--max-cost` and `--max-total` tighten only.
- **A folder, not the app's journal.** Only the app writes its run journal, which holds its usage log.
  The other programs (`nodecraft-cli`, further windows) each keep their own log in `spending/` in the
  settings folder, and everyone writes there what their log comes to. The app takes the log of a
  program that ended into its own, by idempotency key, so a charge met twice counts once.
- **Check and reservation are one step.** A priced job is checked against everything spent and written
  down while an operating-system lock on the folder is held, then sent. Two programs can't both take
  the last of a budget. A killed program's lock is freed by the system; its reservations keep counting
  and arrive in the app as charges to look into, since they may have been billed.
- **Every window follows the saved caps.** A window of the app reads them again for every job too, and
  every two seconds for the prices it shows. What changed in the file since it last looked counts, and
  what was changed here and isn't saved yet; where both changed one cap, the lower does. Budgets saves
  at once instead of with the next save. A settings file that can no longer be read refuses paid jobs
  until the caps are saved again there, which writes the file anew.
- **Free work goes on.** A job that costs nothing, or one already written down, runs whether or not the
  caps and the record can be read.
- **Unknown is never zero.** A settings file that can't be read, is damaged, empty or from a newer
  version refuses paid runs and says which file. Under a total or project cap so does a shared record
  that can't be read, written or locked within 15 seconds. Without such a cap the run goes on with a
  warning. A lost app journal goes on counting with what the app last said it had spent.
- **The app too.** It used to start without caps after moving a damaged settings file aside. It now sets
  the total cap to 0, which blocks paid runs, and says so until the caps are saved again. That is
  saved at once. Where it couldn't be (the disk was full, the app was stopped), the damaged copy
  without a settings file beside it says the same to the next launch and to every other program.
- **A session is a launch.** The session cap holds for each launch of `nodecraft-cli`.
- **What isn't covered.** Other computers, other settings folders, other programs on the same provider
  account, and the browser, which counts only its own page. No cap is per day or month, so a changed
  clock changes nothing.
- **None of it in the browser build.** A browser has no folder for a run journal, held results or this
  record, so the host reads all three through `run_journal::on_disk`, which is empty there. That keeps
  the code behind them, about 38 kB, out of the module.
