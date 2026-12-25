## 2026-12-22 · A charge says what its amount is based on, and jobs without a price are listed

- **Three bases.** A settled `UsageEntry` may carry `basis`: `reported` (the provider said what it
  charged), `measured` (counted tokens at the catalog's rates) or `confirmed` (a person found the
  amount in the provider's records). Without one the amount is NodeCraft's estimate. Only
  `reported` and `confirmed` are shown as charged; `measured` counts as an estimate, since the
  rates are the catalog's and not the provider's invoice. Beside a basis the entry keeps `quoted`,
  the estimate that was reserved, so the two can be compared.
- **A provider's own amount needs its documentation.** An adapter fills `Usage::cost` only from a
  field the provider's public documentation describes, with a price per unit it documents too. The
  fields, prices and pages are listed in [usage accounting](../usage-accounting.md). Where a price
  depends on the person's plan (Meshy, Kling), the units are kept as evidence and the amount stays
  an estimate. What a server at a custom base URL says is never believed: it can raise a charge,
  as before (#960), and is still called an estimate.
- **Nothing about budgets changes.** When a charge is reserved, settled or left unresolved, and at
  what amount, is as it was; a basis is a note beside it. A provider that documents its credits now
  settles a job at them where the estimate was used before, which is the settlement `Usage::cost`
  always had. Tripo, Black Forest Labs and xAI amounts of nothing, or that can't be read, leave the
  estimate standing, so a reply can't make a paid job free.
- **Jobs without a price.** A job whose price isn't known has no amount to reserve or settle, and
  used to leave no trace in the log. It is now noted (`unpriced`) once it was sent: `unknown` while
  it may be at the provider, `finished` when it ended without a cost. An amount recorded for it
  later replaces the note. A job that provably wasn't sent is never noted. Notes are counted, never
  added to money, checked by no budget, and bounded (`MAX_UNPRICED`; the oldest go first and are
  counted).
- **Project names.** The log is shared by every project and knew them only by id. It now keeps the
  file name (without its folder or extension) of each charged project, so spending can be shown by
  name while another project is open. A project that was never saved has none. A name is only shown,
  so one a log shouldn't hold is cleaned or dropped when it is read; the log is never refused for it.
- **Quotes that keep being wrong.** A summary names a model when at least three of its latest ten
  reported jobs, and at least half of them, cost more than 10 % more or less than quoted. For a
  model whose quote is only a maximum, costing less is expected and isn't named.
- **Older logs and older versions.** Every field is optional and left out when unused, so older logs
  read as before and a log without them is written as before. A version from before this one refuses
  a log that has them, as for every field added earlier: it says so, sets the file aside and never
  overwrites it. The CSV gains columns at its end only: `project_name`, `basis` and `quoted`.
