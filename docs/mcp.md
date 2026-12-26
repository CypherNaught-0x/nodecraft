# MCP server

`nodecraft-cli mcp` serves NodeCraft to MCP clients (Claude Code, Claude Desktop, other agents)
over stdio: newline-delimited JSON-RPC on stdin and stdout, with diagnostics on stderr. It speaks
MCP protocol revisions 2025-11-25, 2025-06-18, 2025-03-26 and 2024-11-05.

```sh
claude mcp add nodecraft -- nodecraft-cli mcp      # Claude Code
```

For other clients, configure a stdio server that runs `nodecraft-cli` with the argument `mcp`.

The server starts with a new, empty project with one canvas. It has no allowed folders, so the
project file commands are listed but refused; use the bridge below to open and save projects.
It does not load the desktop app's usage log: `usage.export_csv`, `usage.ownership`,
`usage.summary`, `usage.unsettled` and `usage.unresolved` are listed as `ready: false` with bridge guidance, rather than reporting an
empty log as though it were billing evidence. Bridge to the running app to read its real log.

## Streamable HTTP

```sh
nodecraft-cli mcp --listen                    # http://127.0.0.1:41117/mcp, a new project
nodecraft-cli mcp --bridge --listen 127.0.0.1:9000   # the running app, over HTTP
```

`--listen [address]` serves the same server over MCP Streamable HTTP instead of stdio (#116), with
either backend. The address must be on this computer (`127.0.0.1`, another `127.x` address or
`[::1]`); any other is refused, so other machines can't reach it. Every request needs
`Authorization: Bearer <token>`. The token is `NODECRAFT_MCP_TOKEN` when that is set (32–256
characters of letters, digits and `-._~+/=`), otherwise a new random one is printed once on stderr
with a ready `claude mcp add --transport http …` line. It is never written to a file.

```sh
claude mcp add --transport http nodecraft http://127.0.0.1:41117/mcp --header "Authorization: Bearer <token>"
```

The endpoint is `/mcp`. Each `POST` carries one JSON-RPC message (`Content-Type: application/json`,
with `Content-Length`; chunked bodies are refused). A request gets one `application/json` reply;
a notification or response gets `202 Accepted`. The server never streams: `GET` answers `405`, as
the specification allows, so no Server-Sent Events are used. `initialize` returns an
`Mcp-Session-Id`; later requests must send it (`400` without, `404` once it has ended, after which
the client initializes again) and `DELETE /mcp` with it ends the session. An
`MCP-Protocol-Version` header naming a revision this server doesn't speak is refused with `400`.
Sessions are bookkeeping: all of them share the one project (or bridged app), as stdio clients of
one process would. At most 32 are remembered; a new one past that ends the least recently used.

Protections, checked before the body is read: the `Host` header must name a loopback host and the
server's port, and an `Origin`, when sent, must be a loopback one (`http://localhost:3000` passes,
`http://evil.example` and `null` don't). This stops a web page that rebinds its own name to
127.0.0.1 (DNS rebinding). No CORS headers are ever sent, so browsers can't read replies from
other origins. A wrong or missing token is `401` with `WWW-Authenticate: Bearer`. Limits: request
heads at most 16 KiB and 64 headers, messages at most 4 MiB (`413`), 10 s for a head (a new
connection must send its first request within 10 s), 30 s for a body, 60 s idle between requests
on a kept-alive connection, and 16 connections at once (`503` beyond). Only `POST` carries a body,
and `Expect: 100-continue` is answered before it is read (other expectations get `417`).

Messages are handled one at a time in arrival order. A message that hasn't started within 30 s is
answered `503` ("nothing ran") and dropped, never run late, so a client that retries after its own
60 s timeout doesn't find the first attempt still queued; one whose client disconnects while it
waits is dropped the same way. A message that has started runs to the end: if it takes longer
than 120 s the client is answered `503`, but the command may still finish, so check (for example
with `canvas_inspect` or `run.held`) before repeating something that costs money. Tools, command classification, quotes, budgets and
human-only commands are exactly those of the stdio server.

## In the desktop app

**Automation › Enable MCP server** (in the project menu) starts the same server inside
the app, on `http://127.0.0.1:41116/mcp` (`[automation] mcp_port` in `config.toml` changes the
port; below 1024 means the default). It is off until the person turns it on, and the choice is kept
in settings (`[automation] mcp_server`), so it starts with the app afterwards. It serves the window
the person sees, like `--bridge`: the same tools including `screenshot`, edits appear live and undo
there, and the `--root`/`--read-root` folders apply when the app was started with them. The panel
shows the state (off, starting, running at the address, or why it isn't running), the token masked
to its last four characters, and buttons to copy the address, the token and a `claude mcp add`
command, and to make a new token (clients must then be given it).

The token is kept in the OS keychain (account `nodecraft-mcp-server`), so client configurations keep
working across restarts. Without a keychain a token is made for the session, and the panel says it
lasts until NodeCraft closes. The token never passes through a command or a log.

Commands: `automation.mcp_server_set {enabled}` turns it on or off and is human-only (opening the
app to local agents is the person's call); `automation.mcp_server_status {}` returns
`{enabled, state, url, error}`, never the token, and agents may read it. Elsewhere (the CLI, the
browser) both are refused as unsupported.

The window's interface size (#1107) is open to agents too, through MCP bridged to the app:
`view.ui_scale.increase {}`, `view.ui_scale.decrease {}`, `view.ui_scale.reset {}` and
`view.ui_scale.set {percent: 80..=200}` each return `{percent, previous}`, change only how large
the person's panels and dialogs are drawn, and are remembered in the app's settings. They are
live-only (`mcp::LIVE_ONLY`): a standalone session lists them as not ready and refuses them.
`view.theme.set {theme: "dark"|"light"}` and `view.motion.set {motion: "full"|"less"}` work the same
way for the window's colours and how much of it moves; each returns the new value and `previous`.

### Settings

`settings.get {name?}` lists the settings of the app's Settings panel, or one: name, section, what it does,
what it takes, its value and default, and `person_only`. `settings.set {name, value}` changes one, as live-only
as the commands above, and returns `{name, value, previous}`. A number out of range is brought into it, a value of another
kind is refused with what would do, and an unknown name with the names there are.

An agent, an MCP client or the control channel may set `appearance.theme`, `appearance.motion`,
`appearance.interface_size`, `canvas.scroll` and `canvas.zoom_speed`
(`settings::schema::AGENTS_MAY_SET`), and nothing else. Whether small runs start without asking and up to what amount, whether exports hold their recipe, whether a run's
end calls for attention, updates and the paths of FFmpeg and FFprobe are the person's: setting them is `forbidden`, and `settings.get` leaves out their
values. Budgets, keys, servers and the automation settings aren't settings of this command at all.
**Start without asking** is about the person's own press in the window: a run started here needs its price accepted either way.
Opening the panel (`view.settings`) is human-only like every panel.

## Bridge to the running app

```sh
nodecraft --control                          # start the app with its control channel
claude mcp add nodecraft -- nodecraft-cli mcp --bridge
```

With `--bridge`, the MCP server works on the app the user has open instead of a project of its
own. The agent's edits appear on the canvas live and can be undone there, and a `screenshot` tool
returns the window as an MCP image. The bridge reads the app's token file:
`control/control.json` in the app's settings folder, unless another path follows `--bridge`. It
connects through the control channel (`docs/control.md`), so the same command policy applies. If
the connection drops (the app restarted, or it closed an idle connection), the failed call says
so and the next call reconnects, re-reading the token file. The CLI only resolves the settings
folder, never touching it; in portable mode, pass the token file's path if the CLI lives
elsewhere.

### Opening and saving projects

An agent opens and saves projects only inside folders the person names when starting the app:

```sh
nodecraft --control --root ~/Projects/agent --read-root ~/Projects/reference
```

`--root <folder>` allows `file.save_as`, `file.save` and `file.open` there; `--read-root <folder>`
allows only `file.open`. Each may repeat (32 folders at most), each folder must exist, and both
need `--control`. Locations must be absolute paths. They are checked after `..` and symbolic links
are resolved, and the command receives the resolved path, so a link inside a folder can't lead
outside it. A path outside is refused with `forbidden` and nothing is read or written; without
any folders the file commands are refused with `unsupported`, saying how to allow them.
`file.save` is refused when the open project lives outside the save folders. `file.open` refuses
`discard_dirty: true`: an agent can't throw away unsaved work, so it saves first. No dialog
opens, whatever window has focus. The folders apply to control clients only; the app's own
menus and shortcuts are unaffected.

Limits: the check happens when the command arrives. A program that can change the folders
themselves (swap a folder for a link between the check and the write) isn't guarded against.
`file.cancel` cancels any background save, open or recovery, including one the person started
outside the folders. In the desktop app a save or open asked for through MCP
runs in the background whatever `background` says: it replies `{saving:true}` or `{opening:true}`
at once. While any save or open is still running (the agent's or the person's), another file
command or a command that would change the project is refused as `busy`, naming `file.cancel`,
rather than held until the disk finishes. `file.status` (read-only, no path) tells when it has
finished and, if it failed, why, and as `read_only_reason` why a project can only be read, with what the
person can do; retry once it is done (see `docs/control.md`). A save is refused as
`conflict`, with nothing written, when something else changed the project's file since NodeCraft last
read or wrote it: save a copy with `file.save_as`, or pass `overwrite: true` to replace the other
version. While the window asks whether to recover unsaved work, everything but reads is refused as
`busy` until the person has answered. Opening checks that the project's folder is writable for recovery, which briefly creates
a file there, even in a `--read-root` folder. A save or open that the disk plainly can't hold is
refused with `busy` before anything is written; the message gives the sizes needed and free.

## Tools

The tools are generic, so every engine command is available without a second list to maintain.
They go through the same `Session::dispatch` as the app's menus and shortcuts.

| Tool | What it does |
|---|---|
| `command_list` | The commands you can run: id, label and parameter schema. Commands without parameters also say whether they can run right now (`ready`, with the reason when not). `query` filters by id or label. |
| `command_run` | Runs one command with `params`. Document edits are undoable (`edit.undo`). |
| `canvas_inspect` | Without `canvas`: the project and a page of canvas summaries sorted by id, with counts, `total`, `next_offset` and `revision`; `offset` and `limit` (1–500, default 100) select the page. Overview structured JSON, including metadata, is at most 512 KiB. With `canvas`: a page of its nodes, sorted by id, from `offset`, with the edges into them. A page holds at most `limit` nodes (up to 500) and is also cut short at about 512 KiB; continue from `next_offset`. Nodes over 64 KiB are summarised in pages; read one in full with `canvas` and `node`, which also pages all of that node's edges (`edge_offset`, `next_edge_offset`). A page that couldn't fit all of a node's incoming edges sets `edges_truncated` and names the node in `edges_continue`. |
| `ids_new` | Up to 100 fresh UUIDs for commands that take a caller-chosen id, such as `node.add`. |

Overview pagination ends with `next_offset: null`; offsets at or past the end return an empty
`canvases` array and the same `total`. Invalid overview offsets/limits are refused, not clamped;
`node` requires its `canvas`, and an overview cannot take `edge_offset`. Compare `revision` across
pages and restart after an edit: pages do not reserve a snapshot. Small overviews retain their
`project` and `canvases` fields.

The overview's 512 KiB bound counts encoded structured page JSON, including escaped project and
canvas titles, envelope and continuation metadata, before text is copied. It is **not** a final
wire limit: MCP also carries the page as text, whose quotes/backslashes escape again. A wire reply
can exceed 1 MiB; the JSON-RPC request id adds its own bytes. Node/edge pages retain the approximate
payload policy above. Full-node inspection retains the graph's 8 MiB node ceiling, independently
of page budgets; this change does not impose a transport-wide response cap.

`canvas_inspect` returns stored node titles. An empty title selects the automatic title derived
from the prompt or kind label in the app; it does not indicate missing node data. Use `node.title`
to rename a node (empty restores automatic naming), and `node.param_set` to edit a schema
parameter (null removes its override and restores the default).

`node.migrate` brings a card made with an older version of its kind (a plugin card after its
package was updated) to the kind's current ports and settings in one undo step. Pass
`dry_run: true` first to read its warnings, which name every input, output and setting it drops;
connections to dropped ports are removed in the same edit. It also gives a generation card the
replacement of a choice its model's provider switched off, such as an old model version; a run of
such a card is refused with a message that says so.

A generation card's typed `prompt` can mention another card on the same canvas with the token
`@[Title](node id)`, for example `Retell @[Story](0a1b…-uuid) for children`. The title is for
people (the app shows the token as `@Title`); the id is what counts, so retitling the mentioned
card never breaks the mention. At plan time each mention is replaced by that card's single text
output, and the card runs first if it is stale, as if it were wired in; until it has, the
mentioning card is stale too. A mention of a card that is gone, makes no single text, or is made
from the mentioning card blocks the run with a message saying which. A wire into `prompt` replaces
the typed prompt, so its mentions are then ignored.

PDF extractions use `command_run` with `document.extract_page` or `document.extract_text`.
Both take `{canvas, node, page, id?, at?: {x, y}}` for a PDF source already in the project;
`page` starts at 1. The text command also accepts `region: [left, top, right, bottom]`, finite
fractions from 0 to 1 with positive width and height. Each returns `{id}` and adds one independent
PDF or Text source as one undoable edit, without a dialog or changing the original. Omitted IDs
are generated at dispatch; omitted positions are near the source in document coordinates.
Extractions require edit permission. Text is capped at 960 KiB at a character boundary; a scan
has no text because extraction does not perform OCR. Availability checks metadata without
opening the PDF, so corrupt content and empty text can still be refused when dispatched.

A command that fails comes back as a tool result with `isError: true` and a message the model can
act on. Protocol mistakes (an unknown tool, malformed arguments) are JSON-RPC errors.

`canvas.create`, `canvas.rename`, `canvas.duplicate` and `canvas.remove` manage the project's canvases, each
as one undo step (#1226); rename, copy and removal take a sheet's id too. A copy keeps the results without
running anything. A removal is refused while a run, a followed job or a held result needs the canvas, and
for the project's last canvas; the error says which. While one of the three needs a canvas, `edit.undo`,
`edit.redo` and `version.restore` don't take it away either.

**Every command is classified.** Commands in `mcp::AGENT_COMMANDS` are listed and run. Commands
in `mcp::HUMAN_ONLY` are neither: `keys.set` would pass an API key through the agent's context,
and `keys.remove` deletes a key with no undo. `keys.test` is human-only too (#237): in the app it
answers `{pending: id}` with no command to read the verdict back, and each test sends the stored key
out and holds the keychain thread for up to 25 seconds. `providers.settings_set` changes where
provider requests and stored keys are sent, so it is human-only too; `providers.settings_get` can
read the saved addresses without keys or the installation salt. `file.open`, `file.save`,
`file.save_as` and `file.cancel` are agent commands, admitted only inside allowed folders (see
the bridge section above, #423). `file.new` is human-only: it closes the project the person has
open (#1226). `history.export` writes a result to a file anywhere on the
machine, so it is human-only for the same reason (#557), as are `timeline.export_interchange` and
`deck.export` (#692) with `deck.export_images`, and `file.save_copy`, which writes a copy of the whole project.
`history.copy` puts a result on the person's clipboard, where their next paste takes it from, so it is human-only too (#831).
Agents read what a result was made with through `history.settings` and put it back, or on a new card, with
`history.restore_settings` (#1232); neither runs anything, and texts come without what looks like a key,
address or file path. `history.compare_settings` says which of them differ between two results (#1245). `library.history` finds results by their prompt or model. `run.record` writes results the host ran, and
`usage.reconcile_ownership` records a person's judgement about historical charges against their
own provider records (#325), as does `usage.resolve_charge` for what a reconciled charge was billed
(#332), and `usage.resolve_unresolved` for what an ordinary unresolved charge was billed (#298);
agents can still review those charges with `usage.ownership`, `usage.unsettled` and
`usage.unresolved`, and see what was spent with `usage.summary`. `run.held_discard` lets a held paid result go for good (#369); agents can list held
results with `run.held`, retry or place them with `run.held_retry` and `run.held_place`, and place all of the open project's with
`run.held_place_all`. A held result with `reuse` was made inside a Technique that didn't finish: run the Technique again, and a step
that asks for exactly the same uses it instead of paying again. One without `reuse` waits for a person, and running its card would
buy it again. `items` says which batch items it is for, and `pending: "use"` that
a run has it just now.
Agents follow the host's jobs with `run.jobs` and stop one with `run.cancel` (#167), or everything
or one card with `run.cancel_all`. `run.jobs` gives state, queue position and progress where the
provider says, `waiting_for_another_run` (it could start but for another run's jobs at the same provider), `elapsed_ms` and `typical_ms` (how long the job has been working and how long its
model usually takes, when known), `estimate` (with `up_to` when it is the most the job can cost, not
what it will cost), `charge` (what the usage log has for it by now: settled, and whether the provider
said so, or unresolved), `may_be_billed` (it reached the
provider and wasn't proven refused, finished or not: count these when tallying spend) and
`may_have_been_charged` (it ended without a kept result, failed or cancelled, and may still be
billed). A `skipped` row is a card that never got a job because it, or a card it waits on, was
stopped. A `paid_before` row used a held result: nothing was sent or charged for it. A failed local job, such as a video render, may also give `detail`: what the tool it ran
said, in a few lines without paths. A finished job may give `note`: the files it made that were too
large or too many to fetch, and where they still are. None of these commands spends money. A job not
yet sent is cancelled as asked; one already sent is cancelled only with `accept_loss: true` (which
`run.cancel_all` always asks for, saying how many were sent), since a cancel is no refund: its
result may be billed and
lost, and getting it again means paying again. A provider that can't stop it is followed to its end.
A stopped card stays stopped for that run: its later steps and every card that waits on it are never
sent, even when the provider finishes the job it already had. `waiting` counts the cards that had no
job yet and won't get one. A run accepted moments ago has no jobs at all: `run.cancel_all` drops it
unsent, or stops the one card in it, and counts it in `not_started`.
Standalone `nodecraft-cli mcp` runs no jobs; connect to the app with `--bridge`. The
`plugins.*` changes (import, update, reload, enable, disable, rollback, uninstall, prune) read package files
and decide what extends the app, like installing software, so only a person runs them; agents can
see what is installed with `plugins.list` (#172), which names a package's reload file only by its
file name (`reload_file`), never its folders. Granting a text action package the right to run,
or revoking it (`plugins.grant`, `plugins.revoke`, #173), is the person's yes or no as well; a package that asks for capabilities is granted only the
digest, capabilities and origins `plugins.rights` showed (#174), which agents may read to explain a
grant before a person gives it; its `key_origins` says which of those origins receive a key. Worker-backed hosts return an opaque pending
ID; agents may read its retained envelope with `plugins.result` and acknowledge a terminal result
with `plugins.forget`. These two commands do not acquire files or mutate packages. In the browser
(#823) `plugins.list` also answers `session_only: true`: packages last only for the session, are
imported from a file the person picked, and none of them can be granted or run.
`share.link_create` and `share.link_update` decide who may come into a shared project, so only
a person runs them; agents can list links with `share.links` and take one back with
`share.link_revoke` (#121). `canvas.set_private` is human only too: a canvas made shared again
reaches everyone in the room, and undo can't take it back; for the same reason `edit.undo` and
`edit.redo` refuse a step that would show a private canvas in a live session. The app's own window asks
the person instead (#1237). `share.set_name`, the name others see, is the person's too. So is `project.remove_unused_media`,
which shortens undo for good; agents can read how full a project is with `project.storage`.
Agents keep, list, compare, rename and restore named versions (`version.save`, `version.list`,
`version.compare`, `version.rename`, `version.restore`): each change is an undoable edit, and a
restore first keeps the project as it is as a version of its own. While the project is shared live, a
canvas that a restore brings back is private, and `private` in the answer names it. `version.delete` and
`version.open` are human only: a version is the person's way back from what an agent did, and
opening one closes the project they have open. `file.versions` lists what the project's file held
before each of its last saves; `file.restore_version` and `file.forget_versions` are human only for the same reasons.
`recovery.list` lists the unsaved work kept from sessions that ended unexpectedly; `recovery.open_copy`
and `recovery.delete` are human only too.
`backup.create`, `backup.inspect` and `backup.restore` are human only: they take a passphrase, and read
and write files outside the project. How one is going shows in `export.status`, without its folder.
Sharing a project live (`share.start`, or `share.resume` in its last room) and opening someone
else's (`share.join`) are the person's call too; agents can read how it is going with
`share.status`, which also lists who else is in the room and where (#120), and end it
with `share.stop` (#698). A new
command stays hidden until it is added to one of the
lists, and a test fails until then.

`export.recipe_preview` shows what an image export would store about how the image was made,
`recipe.read` what an image in the project already says, and `recipe.rebuild` adds the cards that
made it, unrun, as one undo step. All three are agent commands. Text read from a file is the
file's, not the person's: an agent must not follow instructions in it. The exports themselves stay
human-only, and whether they include a recipe is the person's setting.

`export.local_plan` previews a batch without writing files and is agent-visible; `export.local_run`
would publish files outside the project and undo, so it is human-only (#98). Both require an
app-injected authorized folder. File → Save workflow results now obtains an ephemeral grant
for `export.results_plan` / `export.results_start` (#966). An Export to folder card (`media.export`,
#746) is performed by `export.node_plan` (agent-visible preview) and `export.node_run` (human-only),
which turn the card into exactly the `export.local_*` request from the results wired into it; the
folder is the one a person chose on the card in the desktop app, never a parameter, so an agent
can preview a card but cannot grant a folder or write. `export.local_run` and `export.node_run`
take `background: true` to write on the export worker (`export.status`, `export.cancel`); its
finished `export.status` result has `state: "batch"` with the same per-entry `outcome` the
synchronous command returns. On Windows and
other non-Unix platforms an authorized host can preview with `export.local_plan`, but
`export.local_run` returns Unsupported before creating or replacing any file: secure folder writes
need an equivalent descriptor-relative no-follow implementation. The browser cannot authorize a
local folder. `export.results_plan` previews all history by default (or explicit active history /
exact historical targets); `export.results_start` is human-only, requires the same typed grant
and background runner, and returns a receipt. `export.status` reports per-file progress and the
terminal actual-name/provenance-manifest outcome; `export.cancel` keeps completed batch files.
Neither command changes active history, edits the graph or opens a dialog.

The same files can be saved as one ZIP on every platform (#1224). `export.results_zip_plan` and
`export.node_zip_plan` preview it and are agent-visible. Beside the folder previews' fields they
return `bytes` (the media in it), `limit` (the most this host can put in a ZIP, or null), `fits`
and `suggested_name`, and need no authorized folder. `export.results_zip` and `export.node_zip`
write to an absolute `path` and are human-only. They take the same parameters as the folder
commands, with `overwrite` (default false: an existing file is refused) and `background: true` to
write on the export worker. `export.status` then reports `archive` (files and bytes done and in
total). A ZIP that is cancelled or fails leaves nothing, and a file already at `path` stays until
the new one is complete.

**Keychain prompts:** `keys.status` reads the OS keychain. The first time `nodecraft-cli` reads a
key the app stored, macOS can ask whether to allow it. Messages are handled one at a time, so the
server waits until the prompt is answered.

**Whole-canvas runs (#965):** `run.changed` and `run.workflow` take `{canvas}` and return the
`run.quote` result for mode `pending` (every card whose result is stale, part-made or missing,
with the upstream it needs) or `workflow` (every generation and technique card as well), plus
that `mode`. A node with work between two nodes of the run runs too; nodes after a batch the run
feeds are listed in `waiting` for the next run. They start nothing; start the quoted run with `run.start {canvas, mode, accept}`.
In the app they are **Run changed** (⌘/Ctrl+Enter) and **Run workflow**.

**Runs from a card on (#1258):** `run.from_here {canvas, nodes}` quotes the named cards and every card after them that
has to be made again, and nothing before them; start it with `run.start {canvas, nodes, mode: "from_here", accept}`.
`reads` in every quote lists `{node, from, state}` for results of cards the run leaves alone: `outdated` ones are used
as they are, `missing` ones and those that a `bypassed` card has nothing to pass on for block the run.

**Bypassed cards (#1258):** `node.bypass_set {canvas, nodes, bypassed}` leaves cards out of runs, or puts them back, in one
undo step. They aren't quoted, run or billed; each output passes on the first wired input of its type. It returns
`changed` and `reselected`, the cards that show an earlier result again since it was made from exactly
what they read now: the one they showed when they last did, or one that a run gave since. The rules are in [the decision](decisions/2026-12-24-bypassed-cards-and-run-from-here.md).

**A run of unknown price:** `run.quote` says in `usual` what the latest jobs of each model without a
price cost here, what the node's own last run cost (`last`; one that still goes on doesn't count) and what
its LiteLLM server lists the model at (`listed`, #1284). `last` is null where this program has no usage log of it, as in the standalone
CLI's `quote`. None of them is a price: the step stays unpriced and a budget blocks it. `run.start` takes `accept.stop_at: {CUR: micros}`, the most the run may cost
altogether: what such jobs turn out to cost counts, and none is sent once it is reached or likely to
be passed. It never raises a budget. A job left out fails with "the run stopped at its limit"; quote
the same cards again and accept to run only what is missing. For a card that makes several variations,
add `variations: {NodeId: count}` with how many are missing ("2 of 4 variations didn't finish"), the
same in `run.quote` and `run.start`; without it the card makes, and charges, all of them again.
The number is of the card's variations and stays right when a run that went on made none; after an
edit or an undo, compare what the card holds with what it asks for.

**Provider prices:** Standalone `nodecraft-cli mcp` supports `command_run` with
`id: "run.estimate"` and the same parameters as `run.quote`. It sends the job's inputs to the
providers (including image uploads), submits no generation and charges nothing. After adapter/keychain setup, the price wait lasts
at most 62 seconds for its own request. OS keychain prompts can wait for a person, as described above. Its command result includes `{accepted: true, request,
status: "estimated", canvas, quoted, unquoted}`, or `{accepted: true, request,
status: "not_estimated", reason}` when the request could not be estimated. Failed or timed-out
provider quotes count as unquoted and keep an unknown price. Call `run.quote` again after the
answer to read the prices and a fresh token. Quotes expire after ten minutes and belong only to
this process/session. Ready adapters are reused, so estimating a second card on the same
provider (or an empty selection) keeps earlier unexpired prices and avoids another keychain
read. Adding an adapter or changing routed cards rebuilds endpoint authority and invalidates
earlier prices; estimate affected cards again. Provider server settings are read at startup;
restart MCP after changing them. Successful `keys.set` / `keys.remove` commands make the next
estimate rebuild its adapters. If optional estimate support cannot start, MCP warns on stderr
and keeps ordinary commands available; `run.estimate` then returns Unsupported.
The standalone host still does not offer paid execution, so it spends nothing against the caps saved
in Budgets; the desktop
bridge retains its asynchronous `{accepted, request}` result. No tool or command raises a cap or
goes past one; `--ignore-budgets` is an option of `nodecraft-cli run`, `batch` and `serve` only.

The file CLI offers the same request with `nodecraft-cli quote project.ncraft --estimate`
and `nodecraft-cli run project.ncraft --estimate --yes`. The flag explicitly allows sending job
inputs for prices before run consent. Quoting changes no files; running still requires the
existing spending consent and checks the final quote. JSON output adds `estimate` with the
terminal result; text output reports quoted/unquoted counts or why asking failed. Without the
flag, neither command requests provider estimates.

**Option lists:** `options.refresh` asks the host to fetch the run-time option lists the
catalog's models name (the checkpoints the ComfyUI server in settings has, #529) and returns
`{pending: id}`; read what was installed, refused and why with `options.status`, then
`node.options` for one parameter's list. Only a host with a fetch service runs it: through the
bridge to the desktop app it works, while the standalone CLI reports it unavailable.

**LiteLLM models:** `models.catalog_refresh` asks the host to read which models the LiteLLM server in
settings and those of the named LiteLLM keys offer and returns `{pending: id}`; `models.catalog_status`
says how many they offer for text and image cards and what went wrong, in all and for each key under
`last.sources` (`key` is `null` for the main one). Answers come server by server: a refresh is done
once `last.id` has reached its id and `last.pending` is false. The models found are `litellm.<name>` models from then
on. Giving a card one that its key doesn't offer also records a key that does, as `provider.key.use` would; a run of a
card whose key doesn't offer its model is refused with a `[provider_key]` reason (#1282). As with option
lists, only the desktop app reads them on request. With `{prices: true}` the status also has the
list prices: `prices: [{model, key, text, rates: [{per, price}]}]`, one entry for each key whose server gives
one. They are what the server lists, not quotes; a model without an entry has no price there. `text` is the rate
to go by, or every rate where only what is sent has one; it is never null.

**ComfyUI workflows:** `comfy.workflow.import` places a ComfyUI workflow file (API or UI
format, passed as text) as one card: its file inputs become ports, its prompts, seeds, steps, CFG and dimensions (or the
`node.input` names in `params`, such as `3.resize_type.width`) become parameters, each seed with a mode parameter
(`fixed`, `randomize`, `increment`, `decrement`), and its save nodes become results (#9). It
reads the workflow against the ComfyUI server's node list, so call `comfy.nodes.refresh` first
(`{pending: id}`) and check `comfy.nodes.status`, whose `last.server` also gives the server's
ComfyUI version, first device with free VRAM, and queue lengths. With several servers set up
(#864), `comfy.nodes.refresh {server}` checks one by name and `comfy.nodes.status` gives each
server's last check under `servers`; only the default's node list is used for imports.
`comfy.server.use {canvas, id, server}` picks the server a ComfyUI card runs on (`null` follows
the default). `provider.key.use {canvas, id, key}` picks which of its provider's keys any other card's
model runs on, by name (`null` is the main key, #1272); the key itself never goes through it. As with option lists, only a host with a fetch
service reads the list: the bridge to the desktop app does, the standalone CLI reports it
unavailable.

**Server models (#970):** `comfy.models.list {canvas?, nodes?}` groups what the default server's
last node list reports (checkpoints, LoRAs, VAEs, text encoders, diffusion models, upscalers).
Each entry carries the catalog model whose built-in workflow runs it, with a `note` when that fit
is a guess, or says why none can. Only Generate image cards take a server checkpoint. The result also lists the document's imported workflow cards and, for the
named cards, whether each card's checkpoint is on the server. `comfy.models.preview {canvas,
nodes, group, name}` then `comfy.models.use {…, expected_revision, preview_binding}` puts a
listed checkpoint on cards in one undo step. `comfy.models.add {canvas, id, pos, group, name}`
places a new card for a checkpoint, and `comfy.models.add {canvas, id, pos, workflow: {canvas,
id}}` places a copy of an imported workflow card. A name the server doesn't list is refused,
never replaced. Nothing runs or costs anything.

**Workflow fields:** `comfy.workflow.mapping {canvas,id}` lists the available fields,
current selection and an opaque `binding`. Read this card's server nodes first. The default
catalog and the last checked named server's catalog are kept; checking another named server
may require checking this one again. No network request is made by the mapping commands.
`comfy.workflow.mapping_set {canvas,id,binding,inputs:[{node,input,name}],outputs:[{node,label}]}`
selects and orders those fields without reimporting. Input `name` is a media port identifier or
a parameter's displayed label. Optional `output_names:[{modality,name}]` renames the media list
ports; omitting it preserves current names, while `[]` restores defaults. Results of a given
media type share one list port, in the selected output-node order. Media port identifiers use
lowercase letters, digits and underscores in nonempty segments separated by periods (at most
128 bytes total).

Apply preserves the current parameter values, including values on controls being hidden.
Renamed ports keep their wires. Hiding a wired port requires `disconnect:true`; changing the
set of result media types with recorded history requires `clear_history:true`. Both changes
are undoable. Editing a queued or running card is refused. A changed workflow, mapping or
server invalidates `binding`; unrelated edits and parameter changes can continue. The desktop
card menu exposes the same commands through **Edit workflow fields…** (#947).

**Updates:** `app.check_updates` asks the desktop app to read NodeCraft's releases from GitHub
and returns `{pending: id}`; `app.update_status` then reports this build's version and whether a
newer release is on the update channel in settings (#123), and under `install` where an install
the person started stands (#540). Agents can't download or install updates: `app.install_update`
and `app.restart_to_update` are not MCP tools, so replacing the app and restarting it stays the
person's choice, and so does whether it checks at startup (`app.update_checks_on` and
`app.update_checks_off`). Opening the palette, a menu or a panel over their work
(`view.palette`, `view.shortcuts`, `view.project_menu`, `view.queue`, `view.budgets` and the other `view.*`
commands that open one) is theirs too. The standalone CLI and the browser build report the check unavailable.

**Diagnostics:** `app.diagnostics` returns what a bug report needs (rec-6): `text` for people, and the
same as fields: version, system, graphics card, FFmpeg, the latest warnings and how the session
before ended (of several, one that crashed). Keys, prompts, links and file paths are left out of the log it reads before anything
is written. The headless CLI collects no warnings, so its report says that and `warnings` is null. `app.open_log_folder`
opens the system's file manager, so it is human-only. The in-canvas agent asks before it reads the
report in Assist mode, since it goes to the model's provider.

**Limits:** messages are at most 4 MiB. The engine accepts at most 1 MiB of decoded command parameters, and clients may escape non-ASCII text.
A longer line is skipped with an error reply instead of being buffered. Messages must be UTF-8
JSON-RPC 2.0. Batches aren't accepted, since MCP removed them in 2025-06-18.

**Live-only commands** act on the running window, so they need MCP bridged to the app
(`nodecraft --control`). They are navigation (`canvas.fit_all`, `canvas.fit_selection`,
`canvas.minimap_toggle`, `canvas.prompt_overlays_toggle`, `canvas.pan_to`), search (`canvas.search_*`), the tag filter
(`canvas.tag_filter_*`), the discussions panel (`canvas.comments_toggle`, `comment.open`) and
Format selection (`canvas.auto_format`), the interface size (`view.ui_scale.*`, #1107), and the theme and
motion (`view.theme.set`, `view.motion.set`), and the settings (`settings.get`, `settings.set`). `canvas.fit_selection` also accepts an optional `nodes`
list (2..=MAX_CHANGES unique IDs on the shown canvas); it frames those cards, using collapsed
field headers for hidden cards, without changing the person's selection. Without it, the command
frames the selection. Format selection takes an optional `nodes` list, so an agent can arrange
cards without touching the person's selection; it moves cards in one undoable
step. With `card_layout` (`roomy` or `compact`) it also sets how tall the canvas's cards may be and arranges
them for that; it needs all nodes of the canvas then. `canvas.set_card_layout` sets it without moving
anything, headless too. A standalone stdio session lists these commands as not ready, says where they run, and
refuses them without opening a window or changing the document. `mcp::LIVE_ONLY` lists them, and
a test checks the app routes exactly those (#360). `comment.compose` stays human-only: it opens an
empty draft and takes the person's keyboard focus. Agents write a discussion with
`comment.create`.

Paid operations (running generations) aren't exposed yet. When they arrive, they will show their
cost first and respect the session's budget (plan §4.8, #207).

**Skills** (#168): agents can find and read playbooks with `skill.list` and `skill.read`, and write
them with `skill.create`, `skill.edit` and `skill.delete`. An edit carries the version it read and
is refused as a conflict if the skill has changed since. `skill.export` returns a skill as a portable
file. `skill.import` and `skill.enable` are human-only: what untrusted text comes in, and which
skills are offered to the agent, are the person's call. A skill is guidance: reading one runs
nothing, and it never overrides approvals, budgets or cost confirmations.

Persistent tag commands (`tag.put`, `tag.remove`, `node.tag_set`) are available to agents. The tag-filter view commands are live-only (see above).

Field commands (`field.create`, `field.update`, `field.move`, `field.remove`,
`node.field_set`) are available to agents.

### My library (#96)

`library.saved` lists the files the person saved to My library from any of their projects, with
each entry's name and `origin`: the **title of the project it was saved from**. So an agent in one
project can see the titles of other projects that saved files, and `library.place_saved` can put
those files on a canvas of this project (copied in, one undo step). Nothing else of another
project is visible. `library.save_assets`, `library.unsave_assets` and `library.repair_saved` are
human-only: what leaves a project, what is deleted and when a damaged index is rebuilt are the
person's. Listing never writes; a damaged index is reported as `index_damaged`. Import from URL is
not a command at all, so an agent can't make NodeCraft fetch an address.

### Official workflow starters (#953)

`template.list {}` returns indexed/bundled/cached metadata, available `{id,version,blake3}` identities
and a catalog stamp. `template.add {id,version?,blake3?}` pins an available selection into one undoable
project import; without a version it chooses the latest available version. On desktop/browser hosts,
`template.refresh {}` queues only the official index and `template.retrieve {id,version,blake3}` queues
one exact listed archive. Hosts without that fetch service return Unsupported and keep the bundled
set. Retrieving never adds or runs a graph. `templates.update {}` (#954) queues one bounded update:
the index, then at most 16 missing listed templates, each verified against its index digest before
it is stored; mismatches are rejected and reported, keeping the previous copy.
`templates.status {}` (read-only) returns `{supported, source, pending, last, bundled, available,
cache}`, where `last` lists what the last update downloaded, rejected (`failed`) or `skipped` and any
whole-update `error`, and `cache` its layout, location, `loading` flag and problems (`templates.update` is Busy while the desktop is still reading the cache at startup). `templates.clear_cache {}` removes
downloaded templates. All three are agent commands; none edits the project or calls a paid provider,
and hosts without the fetch service (the CLI) report `update`/`clear_cache` Unsupported. See
[workflow starters](workflow-templates.md) for cache, offline, schema, authoring and update behavior
and the authoritative external repository.
