## 2026-12-24 · Rows of a sheet can come from a CSV or TSV file or from copied cells (#1251)

- **One reader.** `nodecraft_engine::table` reads tables of text for the sheet and for
  `nodecraft-cli batch`. It is pure, so it runs on a worker and in the browser. The CLI keeps its
  strict rules (`table::strict`: commas, UTF-8, a stray quote is an error). `table::read` reads what
  spreadsheet programs write: commas, semicolons or tabs, or one prompt per line; quotes around
  line breaks; `sep=;`; UTF-8 and UTF-16 with or without a byte order mark, and otherwise
  Windows-1252, which the dialog says because it is a guess. In a file split at tabs a quote that
  isn't closed as one is only text. In pasted text every quote is, unless there is a line break or a
  tab between the two: only such cells are quoted when they are copied.
- **Pasted lines are prompts until they look like a table.** Prompts are often phrases with commas
  between them, and `style` or `text` may be one of those. So pasted text without tabs is split at
  commas or semicolons only if its first line says "Prompt" or names two things the sheet knows, has
  nothing long in it, and is as wide as most lines below. A wrong split would cut prompts and drop the
  first; a missed one leaves whole lines in sight, and the separator is one choice away. Words such as
  `photo` or `image` count as headings only over cells split at tabs that name files, because they are
  as often a style.
- **What a person placed or left out stays so.** Editing the template, switching it, or a model that
  brings settings only fills columns nobody touched. Settings can change what a run costs, so one that
  was left out never comes back by itself. Reading the table with another separator starts afresh,
  because its columns are others. A column that was put on a variable of the template is the prompt
  again once the template is switched off.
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
