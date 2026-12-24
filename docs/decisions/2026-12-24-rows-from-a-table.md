## 2026-12-24 · Rows of a sheet can come from a CSV or TSV file or from copied cells (#1251)

- **One reader.** `nodecraft_engine::table` reads tables of text for the sheet and for
  `nodecraft-cli batch`. It is pure, so it runs on a worker and in the browser. The CLI keeps its
  strict rules (`table::strict`: commas, UTF-8, a stray quote is an error). `table::read` reads what
  spreadsheet programs write: commas, semicolons or tabs, or one prompt per line; quotes around
  line breaks; `sep=;`; UTF-8 and UTF-16 with or without a byte order mark, and otherwise
  Windows-1252, which the dialog says because it is a guess. In tab-separated text a quote that
  isn't closed as one is only text, because that is how cells are copied.
- **Limits.** 8 MiB of text (16 MiB of file), 1000 rows below the headings, 256 columns, 1 MiB per
  cell. One command holds 1 MiB of text and about 15,000 cells, like every command.
- **A sibling command.** `sheet.rows_import` is new and `sheet.rows_add` stays as it is: a list of
  prompts and a table with a target per column have little in common but where the rows go, which
  they share. It adds up to 1000 rows in one changeset, because undoing one import in ten steps
  would be worse than one large step.
- **Cells are read by what they are for**, never by what they look like: `7,5` is a number for a
  number setting and text for a prompt. What could be two values (`1,500`), what the spreadsheet
  has already shortened (`1.2E+15` for a seed) and what a setting doesn't take are problems with
  their row and column. Nothing is rounded, clamped or guessed, and `=` and `@` are only text.
- **A blank cell keeps what the copied row has**, as in `sheet.rows_add`. A blank prompt is a
  problem: it is nearly always a slip, and running the copied row's prompt again would cost money.
- **All or nothing by default.** One unusable row refuses the import, so a script never adds half a
  table unnoticed. The dialog shows the problems first and then passes `skip_unusable`.
- **A model per row** goes by id or by name. Changing it keeps the settings both models have, as
  `node.set_model` does. A model that was switched off, makes something else, or can't take a
  reference every row has is a problem of its rows.
- **Files named in cells are not loaded.** A table can name any path on the computer, and it often
  comes from somebody else. The dialog leaves such columns out and says how to add pictures.
- **Not done:** `.xlsx`, `.ods` and `.numbers` files. They are refused with the way out (save as
  CSV); reading them would need a large dependency in the browser app.
