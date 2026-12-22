## 2026-12-22 · The desktop app keeps a log, and nothing private gets into it (rec-6)

A warning went to a terminal most people never see, and a crash left nothing behind to report.

- **Where.** `logs/` in the settings folder, so `NODECRAFT_CONFIG_DIR` and portable mode apply. With
  settings in memory, and in a performance run, no file is written. Every session has its own
  files: two windows never write into one, and a crash can't damage an earlier log. A file is at most
  512 KB, a session keeps its first and its last two, and the ten newest sessions stay.
- **Clean-up touches only what the log made**: plain files whose names have exactly the log's shape,
  never links, never folders, never those of a session that still runs (it holds a lock file).
- **Safe by construction.** The log and the report take only the type `Redacted`, and
  `Redactor::redact` is the only way to make one from a message. So no caller can forget it. It goes
  by the shape of the text: links, paths, quoted text, addresses, words that look like keys. A
  message that names a credential or a prompt before a value is left out whole, because cutting out a part
  could leave the rest of a secret. The cost is that some harmless words go too.
- **What it can't find** is a prompt written as plain words with nothing around it. Log calls therefore
  quote what a person wrote (`CONTRIBUTING.md`), notices shown in the window aren't logged (they may
  repeat a provider's words about a prompt), and the text is shown before it is copied.
- **An own logger**, on the `log` crate the workspace already uses, rather than a new dependency:
  redaction, one set of files per session and the list of recent warnings would have been ours to
  write anyway, and what is left is appending lines to a file.
- **A panic** is recorded by a hook, which then calls the hook that was there. It never waits for
  the log's lock, since the panic may have come from inside it. A session's last line says that it closed;
  the next session's report says when that line is missing. With several windows, the one that
  started last needn't be the one that ended last. So a start looks at every session that ended since
  the last start and tells about one that didn't close normally, if there is one. A session's lock
  file stays behind to mark that its end wasn't read yet. A panic that repeats is written each time,
  at most once a second.
- **`app.diagnostics` reads, a person copies.** Nothing is sent. Agents get the same report over MCP. The
  in-canvas agent asks first in Assist mode, since what it reads goes to a model's provider.
- **No claim without a log.** In the browser and the CLI nothing collects warnings. The report says
  so there, and `warnings` is null, instead of telling that there were none.
- **NodeCraft's own folder** stays readable in messages only for the files NodeCraft makes there and names in
  them. `NODECRAFT_CONFIG_DIR` may name a folder that holds a person's projects too.
- **Windows' version** comes from `windows-version`, Microsoft's small crate around the system call
  (MIT or Apache-2.0). Windows 10 and 11 differ only in the build number, and asking the system
  ourselves would need `unsafe`.
