## 2026-12-22 · A card whose kind fixes its number of jobs is priced whole behind another card (#1239)

- **What changed.** A step fed by an earlier card of the same run used to be quoted as one job and
  the whole price called incomplete, although a generation card always makes one job per item and
  variation. `NodeKind::fixed_jobs` says how many jobs each item takes when no input can change
  that (generation cards and ComfyUI workflows: one). The quote multiplies it by the variations and
  the items that will run, and counts as exact.
- **What stays unknown.** A list whose length an earlier result of the run decides, an action that
  plans its own jobs, and a price that goes by usage. Those are quoted as before
  (see [Cost quotes and budgets](2026-10-17-cost-quotes-and-budgets.md)).
- **Never lower than the charge.** What a fed step reads isn't there to be measured when it is
  quoted, so a price by text length or document is the dearest it can be, and marked `up_to`. When
  the step is planned for real, a run refuses any other number of jobs than its price was given for,
  before anything is sent: a kind that breaks its word fails instead of costing more.
- **Budgets see it all at once.** A session or project cap now refuses such a chain before its first
  job rather than halfway through.
