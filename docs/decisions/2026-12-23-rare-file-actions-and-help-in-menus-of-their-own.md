## 2026-12-23 · Rare file actions and Help in menus of their own, and one source for a price and an open charge

The project menu took in five more entries: Versions, Spending, Back up, Restore a backup and Recovery copies.
With all of them it was 760 points high and no longer fitted a window of 720.

- **What is needed rarely has a menu of its own.** "Copies and backups" holds Save a copy, Save workflow
  results, Back up, Restore a backup and Recovery copies; "Help" holds Keyboard shortcuts, Copy diagnostics
  and Open log folder. Names stay whole. Versions, Budgets and Spending stay in the menu itself: they are
  looked at while working. A test keeps the menu within 720 with every entry there can be; the next entry
  goes into one of these menus or takes the place of another.
- **Versions and Spending open in the dock.** What asks a question and ends with an answer (Back up, Restore a
  backup, Recovery copies) stays a question over the window.
- **One cache holds every price made ahead** (`app/price_cache.rs`): the ones on the cards and the one on Run
  changed. It works out one a frame, the selected cards first, then the bar's, then the other cards'. All come
  from the local quote (`run_cmds::quote_ahead`), which therefore also takes the mode `pending`.
- **One function says whether a charge is open** (`shell::open_charges::is_open`). The count in the run bar,
  the queue's groups, its filter, its rows and its total ask it, so they can't disagree. It goes by what the spending log says of
  the job, and by how the job ended only where the log says nothing.
- **A row of the queue says a thing once.** The price is an amount and what kind it is; that nobody knows
  whether it was billed stands in the status, and nowhere else in the row.
