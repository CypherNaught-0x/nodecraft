## 2026-12-22 · A deck's slides are exported as images by one command

Exporting a deck as PNGs into a folder ran `deck.export` once for each slide. On the export worker
that meant each slide was read from the document when its turn came: a slide edited or removed
meanwhile was exported changed, or not at all, beside slides from before the edit.

- **`deck.export_images` captures every slide when it runs** and one job draws them, as
  `deck.export` does for a PDF. The folder holds the deck as it was when it was chosen, and the
  editor stays free for edits. We chose this over stopping when the deck changes, which would end a
  long export because someone kept working.
- **One slide is held at a time.** Each is drawn, written and let go before the next, so the limit
  on a PDF's pixels doesn't apply.
- **Files are numbered past those already there and never replace one**, as before. A slide that
  can't be drawn is listed in `failed` and the others are still written. A file that can't be
  written ends the export, because the next one would fail too.
- **A cancel keeps the files already written** and `export.status` says how many there are. Each is
  counted as soon as it is written, even when the cancel came while it was. A slide still being
  drawn or encoded when the cancel comes isn't written.
- **Only a person may run it**, like `deck.export`: it writes outside the project.

History exports into a folder still run one command for each file. Each names a fixed result, which
later edits don't change.
