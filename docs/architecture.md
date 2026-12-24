# Architecture

> The design is in [`plan.md`](plan.md) §3–4; this page is the map of what exists in the tree and
> the rules the tree enforces. Keep it in step with `xtask/src/layers.rs`.

## Principles

The engine comes first and the GUI is one client of it. Every user-visible action is a command
with a stable id that the UI, CLI, control channel, MCP server and in-canvas agent all dispatch.
Commands change the document only through invertible, serialisable changesets, so undo, autosave,
automation and later collaboration share one mutation path. Node kinds describe their ports and
parameters as data, and the UI is generated from that description.

## Crates and layers

A crate may depend only on crates in strictly lower layers. `cargo xtask layers` checks this on
every CI run, and fails on an unregistered crate.

| Layer | Crate | Owns | Workspace deps today |
|---|---|---|---|
| L0 | `types` | ids, `Modality`, `PortType`, `Value`, hashes, money, the error base (pure data, serde) | — |
| L0 standalone | `media` | sniffing, decode/encode, thumbnails, metadata; image first, video/audio probes behind features | none allowed |
| L0 standalone | `plugin` | the plugin package and wire contract: IDs, canonical JSON, manifest, inventory digest, signatures, frames and messages, locks, preservation ([spec](plugin-wire.md)) | none allowed |
| L1 | `comfy` | ComfyUI client: servers, `/object_info`, workflow import, uploads, prompt queue, WebSocket progress | none |
| L1 | `plugin-store` | verifying `.ncraft-plugin` data packages and the local package store: install disabled, enable all-or-nothing, update, rollback, uninstall ([decision](decisions/2026-10-19-plugin-data-package-store.md)) | plugin, types |
| L1 | `graph` | the document: Project, Canvas, Node, Edge, Field, Comment, Tag, Element, Generation, TechniqueDef; `Changeset` apply/invert/validate | types, media |
| L2 | `nodes` | `NodeKind` trait, registry, built-in descriptors and parameter schemas | graph, comfy |
| L2 | `catalog` | provider and model descriptors, capability matching, pricing, auto-select rules | types |
| L2 | `actions` | deterministic image and text actions (CPU reference, rayon), text expressions, layer compositing, masks, decks; video actions run in `engine` over the FFmpeg sidecar | media |
| L2 | `sync` | live sharing: the yrs mirror of a project, sync frames, relay rooms ([decision](decisions/2026-10-22-crdt-sync.md)) | graph, types |
| L3 | `exec` | planner (routers, batches, techniques → job DAG), run executor, scheduler, queue, cancellation, staleness, quotes, budgets | nodes, catalog |
| L3 | `providers` | `Provider` trait and adapters, one Cargo feature each | comfy, media, types; catalog in tests only |
| L3 | `gpu` | wgpu image actions (the desktop app uses them, with the CPU as fallback), custom WGSL shader actions, 3D preview renderer and capture | actions |
| L3 | `format` | `.ncraft` files, content-addressed asset store, atomic saves, migrations | graph |
| L4 | `engine` | `Session`, command registry, undo stack, event bus, settings, library, skills; `build_info` | exec, providers, gpu, format |
| L5 | `agent` | in-canvas agent: sans-IO LLM tool loop over engine commands, assist and auto modes | engine, providers, types |
| L5 | `automation` | control channel (JSON, native), MCP server, the command tools both expose | engine |
| L5 | `ui-egui` | egui shell: canvas widget, node cards, panels, editors, theme tokens | engine |
| dev only | `testkit` | graph fixtures, mock compatibility reexport, snapshot helpers | engine |
| dev only | `provider-testkit` | provider-only mock/type reexports for lower-layer tests | providers, types |
| exempt | `apps/nodecraft`, `apps/nodecraft-cli`, `xtask` | binaries and tooling | anything |

```mermaid
flowchart BT
  types --> graph
  media --> graph
  types --> comfy
  graph --> nodes & catalog & actions & sync
  media --> actions
  comfy --> nodes & providers
  nodes --> exec
  catalog --> exec & providers
  actions --> exec & gpu
  graph --> format
  exec & providers & gpu & format & sync --> engine
  engine --> agent & automation & ui[ui-egui]
  agent & automation & ui --> app[apps/nodecraft]
  engine & automation & sync --> cli[apps/nodecraft-cli]
```

Further rules checked by `cargo xtask layers`:

- **UI toolkits only in the shell.** egui, eframe, winit, egui_kittest, egui_extras, rfd,
  `craft-ui` and `craft-quit` may be used by `ui-egui` and the apps only, not by `agent` or
  `automation` even though they share its layer.
- **`media` is standalone:** no workspace dependencies, so it can be published and reused.
- **The LLM client crate stays in `providers`.** Only `nodecraft-providers` may depend on
  `rig-core` (or any `rig-*` crate), and no other crate's source may name it (`rig_core`,
  `rig::`), so none of its types reaches `engine`, `agent` or the shell. Inside `providers`,
  `rig_http` implements its HTTP trait over our own `Http`, and `llm::openai` (Chat
  Completions) and `llm::anthropic` (Messages) speak through it ([the decision](decisions/2026-11-06-llm-layer-rig.md), #1122).
- **Layered consumers use `testkit` and `provider-testkit` as dev-dependencies only.** Apps and
  tooling keep their existing exemption; standalone media permits neither. The provider facade's
  workspace dependencies are restricted to providers and types in every dependency kind,
  including rejection of facade self-edges before generic same-package exemptions. It exposes the opt-in `providers::mock` implementation and the
  same external provider types; lower crates use the facade only in tests. Provider unit tests
  use their local `crate::mock` and local Provider trait to avoid duplicate-crate trait identity.
  The higher testkit preserves `testkit::mock` by reexporting providers directly, without a
  forbidden normal dependency on another testkit crate. Neither testkit class is in the normal
  wasm sweep; `cargo xtask wasm` separately checks the facade and opt-in providers/testkit mock,
  and refuses the wasm gate if either the normal sweep or that extra invocation fails.

## Core data types

`nodecraft-types` exposes distinct UUID-backed IDs for document entities. IDs are supplied by
callers as bytes (platform code owns randomness) and serialize as UUID strings, including map
keys. `Modality` and `PortType` describe ports; `Value` is a tagged scalar, text, media or nested-list
value. Keep decoder recursion limits and file-size limits enabled when reading projects.

`AssetRef` carries a 32-byte BLAKE3 digest (hex on the wire), a validated concrete MIME value and
optional media metadata. Metadata is descriptive, never permission to allocate an unbounded
image or buffer. An absent field means unknown, never a default (8-bit, opaque, sRGB). Import
fills an image's size, `has_alpha`, `bits_per_channel` and `color_space` from its header
(`nodecraft_format::image_header_meta`), and `format` refuses a reference whose claims its bytes
contradict, on save and on open
([decision](decisions/2026-10-21-image-header-metadata.md)). `color_profile` is different: it says
the image's colors are converted from the RGB profile its file embeds whenever it is decoded, so it
is part of what the reference stands for and of the hash of what is made from it
([decision](decisions/2026-12-24-embedded-color-profiles.md)). `Money` stores non-negative millionths of a named currency, with
checked arithmetic and explicit errors for overflow, underflow and mixed currencies. Micros
serialize as decimal strings so browser JSON clients preserve every bit. Currency validation
checks the three-uppercase-letter syntax, not membership in a currency registry.

`Error` carries a stable `ErrorKind` and a public-safe message. Higher-layer errors can retain
internal causes, but must scrub secrets before constructing this shared payload.

## Node kinds and parameter schemas

`nodes::Registry::builtins()` registers Text, Image, Video and Audio sources under stable IDs
`source.text`, `source.image`, `source.video` and `source.audio`. A `NodeDescriptor` declares its
category, named typed ports, parameter schema and quick-add shortcut. `instantiate` builds
detached graph data with defaults; commands insert it through changesets. Registry registration
checks descriptor validity, unique IDs and shortcut collisions. `compatible(inputs)` uses each
kind's `mode` predicate for the Turn-into picker; sources accept only an empty input set.

`NodeKind::plan` returns pure `JobSpec` data. A source job emits its existing text or asset on
`out`, without decoding, I/O, model selection or payment. Planning validates stored kind/ports
and schema values. An unconfigured media source can exist on the canvas but returns an error
when planned. The source graph fixture verifies each output and graph serialization/undo.
Actual graph-card rendering and generated controls are wired by the canvas issues.

When an input is deferred, `NodeKind::check_known_inputs` can refuse an already-proven problem
from borrowed `InputFacts`, without constructing a partial job. Generation considers every mode
whose counts still fit those facts and shares its media-bound validators with complete planning.
Unknown list cardinality remains unknown; every fanout cell is checked. The default hook does
nothing, and complete planning still validates all inputs once they arrive. See the
[known-media admission decision](decisions/2026-10-23-known-media-before-upstream-runs.md).

The shared `ParamSchema` lives in `types` and is re-exported by `nodes`, allowing the model
catalog to reuse it without a same-layer dependency. Its controls describe text, choice, toggle,
slider, integer, colour, model, seed and asset fields. `resolve(values, ready)` validates supplied
values, fills defaults and returns visible parameter names; missing required visible fields are
errors when `ready` is true. Conditions reference earlier fields and respect hidden controllers.
All supplied values, including hidden fields, must remain type-valid and within aggregate limits.
Boolean, finite floating-point and exact signed/unsigned integer `Value` variants store scalar
parameters without string coercion; only full-width integer wire encodings use decimal strings.

The descriptor contract ([`descriptor-contract.md`](descriptor-contract.md), #162) wraps a schema
with units, default policies (unset/literal/auto/random seed), visibility and enabling conditions,
hidden-value policy, identity/cost/shape effects, meaning tags and cross-field checks
(`types::Contract`), and adds port roles, wire bounds and input-selected modes
(`nodes::NodeContract`). `NodeKind::contract` defaults to one derived from the descriptor;
registration validates it, and `node.describe` returns it to the CLI and MCP.
`NodeContract.params` remains node-owned; optional `owned_groups` carry disjoint model-owned
contracts. `parameter_groups()` and combined `resolve()` preserve their namespaces and original
parameter IDs. Aggregate schema/count/byte limits apply before ownership copies. Legacy empty
groups preserve existing contracts. The engine's `GenerationCatalog` pairs the real registered
`generation.image` definitions with the same runtime RunCatalog nonce. Targeted binding checks
and Session catalog accessors detect resource replacement without a document edit; semantic
contracts never serialize that runtime nonce. Custom `with_registries` callers retain their own
composition. The default Session adds generation definitions but no paid run host.

### Instance schemas, configuration and migration

`descriptor()` is static palette metadata. UI, MCP and planners resolve a stored node with
`NodeKind::resolve_instance(node)` and validate its ports/parameters with `validate_instance`.
The default `instance` hook borrows the static descriptor; workflow/Technique kinds can return
owned descriptors derived from config. The checked wrapper validates graph payload limits before
invoking the hook and validates the resulting descriptor before callers clone controls/ports.
`instantiate_instance` follows the same path for creation. `instance_mode(node, inputs)` lets
dynamic kinds inspect configuration; `mode(inputs)` remains palette compatibility for static kinds.
Dynamic implementations must bound parsing of their own config (including JSON decoder limits)
and preserve the kind ID. Registry injection means these APIs work with custom kinds in tests.

`Node.config` is a defaulted map of typed Values, separate from editable model parameters. Use
stable owner namespaces and explicit version keys, for example `comfy.workflow.version` plus
`comfy.workflow.v1.mapping`. Kinds own the typed interpretation; graph only enforces map, key,
value/depth and aggregate byte limits. Structured provider data can be a bounded encoded Text
payload with decoder limits, or typed scalar/list entries. Preserve unrecognized config entries
when rewriting a node. Configuration edits use the existing `SetNode` changeset, so serialization,
undo and restore retain them without a second mutation path.

Stale parameters are rejected with a bounded key name and migration guidance; values are never
included in errors. A kind can implement `migrate` for its versioned config/schema. Callers use
`prepare_migration` to validate the original and proposed node, show its warnings and explicitly
apply the proposed node through `SetNode`. A failed migration leaves the saved document intact.
Never silently discard unknown overrides/config or apply migrations during pure planning.
The canvas may preview warning-free additive input migrations without editing the graph; its
card, noodle and drop geometry share that list. Connecting or rewiring onto a new input records
the migration with the wire as one undoable changeset (see [legacy input previews](decisions/2026-10-23-legacy-input-previews.md)).

Schema descriptions are optional tooltips for generated UI and MCP. Choice controls allow up to
16,384 options with 4,096-byte values/labels, within a 1 MiB aggregate schema text budget that
also includes names, labels, descriptions, defaults and conditions. Resolve validates each control
once per schema pass; it does not rescan control definitions for every supplied/default value.
Float and signed/unsigned integer controls support absent bounds. Integer steps are exact,
positive increments anchored at the explicit minimum, or zero when unbounded. Signed differences
use i128 so full-width ranges cannot overflow. Seeds accept an optional unsigned maximum.
Unbounded numeric fields need an editable numeric UI rather than an invented finite slider range;
UI code must preserve integer values without an f64 conversion. Float slider steps remain hints.

`ResolvedParams.values` retains all valid overrides for editing and persistence; adapters and
planners must use `visible_values()` or `into_visible_values()` so hidden fields are not sent.
Visibility currently supports equality against an earlier field. Choice values deliberately use
Text identifiers; numeric enums require explicit conversion by the owning adapter. Exact integer
MCP/CLI schemas must describe the tagged Value with a canonical decimal string, not JSON numbers.
Canvas issue #57 shipped graph-backed source cards; golden graph tests cover pure planning
independently of rendering.

## Document edits

`nodecraft-graph` stores projects, canvases, nodes, typed ports and ordered edges. Stored maps
are read-only to callers. Detached nodes and annotation stubs are data; use `Change` or
`Changeset` to add or modify them. Indexed `AddGeneration`, `RemoveGeneration` and
`SetActiveGeneration` edits record only the affected history entry or selection, without
putting the entire node history in undo/autosave. Clear or switch an active entry before
removing it; insertion indices preserve exact history order through undo.

Changesets are ordered transactions. Payloads, referenced entity existence and count caps are
checked while staging; final relationships (DAG, input order, field/tag references) are checked
once after the entire batch. This permits swapping occupied input orders or replacing an
in-use field in one transaction. New edges require their endpoint nodes to exist first.
Snapshots carried by forward/inverse operations must themselves pass payload validation.
Any error leaves the live document untouched. Apply returns a serializable inverse, and
applying that inverse returns redo. Node removal captures incident edges in one restore
operation, preserving IDs and input order without expanding past the operation limit.

A canvas has one optional field for how tall its cards may be, `card_layout` (`Canvas::card_layout`). A file
without it, or with a value this version doesn't know, is `compact`, and it is written only when it is set, so
an older project saves byte for byte as it was. Only `Change::SetCanvasCardLayout` changes it.

Validation checks references, map keys, entity identity, port modalities/cardinality, input
ordering and DAG structure. Cycle detection and value validation are iterative. Recursive
values are checked before cloning, with depth/item/text limits; positions must be finite and
within ±10 million world units. Project deserialization validates structural invariants too.
File/control readers still must bound input bytes and retain decoder recursion limits before
allocating document data. Optional collections/title/position default when absent; IDs and
node kinds remain required. The format layer must check its file/journal version before
parsing graph data: unknown future fields/variants cannot safely be edited and saved by an
older reader. Invalid snapshots return an error; recovery needs a separate raw-data path.

Current limits in `graph/src/validate.rs` are part of that format contract: 8 MiB serialized
JSON per node (including parameters/history), 64 MiB per changeset payload and its inverse,
and 256 MiB per project, in addition to entity/depth/item caps. Byte counting streams to a
bounded sink, without allocating an encoded copy. An edit whose undo exceeds its limit is
rejected before commit. Node additions reserve the larger restore operation's JSON size so
undo/redo cannot cross the cap merely by changing operation spelling. Format/container readers
may impose stricter input limits.

Transactions stage one document clone and validate the full result once; structural batches
no longer validate every growing prefix. The clone still scales with existing document data,
including history; eliminating that copy needs a separately reviewed undo-journal or overlay
implementation. Validation-count regression coverage protects against quadratic rescanning.

## wasm

Every layered crate, `ui-egui` included, must build for `wasm32-unknown-unknown`
(`cargo xtask wasm`). Filesystem access, threads and processes go through platform services that the
apps provide; network I/O uses `reqwest`, which works on both targets.

Requests whose address a person or a package supplies, rather than a fixed provider host, go
through `ReqwestHttp::public_only()` (native only): it resolves names itself, refuses any name
with a non-public address, connects to the addresses it checked, and uses no proxy and no
redirects. Plugin brokers (#174) and the Library's Import from URL… (#96) use it; the latter's
policy (https, every redirect re-checked, byte cap, media type and bytes) is
`engine::url_import`, run by the desktop host on its own thread. The browser build has no such
transport, so it doesn't offer either. My library (`engine::asset_library`), the files a person
saves to use in any project, follows the Elements library's file-plus-media-folder shape in the
settings folder, in memory in the browser.

`apps/nodecraft` wraps `NodeCraftApp` in a `Shell` that adds the agent sidebar (`agent_panel`,
over `agent` with `automation`'s tools) and, with `--control`, the control channel; both run
against the window's live session.

`apps/nodecraft-web` is the browser app: the same `NodeCraftApp` on eframe's `WebRunner`, built
by Trunk (`packaging/web/package.sh`). The browser host opens and saves project files through
pickers or downloads, offers recovery from origin storage, and runs supported providers directly
with keys stored for that origin. Live sharing uses the browser WebSocket. The browser build
ships as a preview and follows browser storage, CORS and secure-context limits.

## The engine/UI seam

The shell (`ui-egui`) holds only view state: pan and zoom (`canvas::CanvasView`), open panels,
hover, selection highlights and uncommitted editor drafts. Cards read the engine graph and
node-kind descriptors directly. All accepted title, parameter and position edits dispatch commands;
rendering never writes automatic titles into the document. Each card has a transformed egui layer
so its schema widgets use world coordinates while pointer hit tests follow canvas pan/zoom.
How large a card is and where its ports are follow from the document in one place each, and everything that
asks (drawing, hit tests, wires, the map, arranging) goes through them: `card/layout.rs` for the height,
`noodle::anchor` for a port, `card::place` and `card::position` between a node's saved position and its
rectangle. The engine has no heights; commands that stack cards use the distances in
`engine::card_layout_cmds`. See the decisions on [ports](decisions/2026-12-22-ports-sit-in-rows.md) and
[heights](decisions/2026-12-22-cards-as-tall-as-what-they-show.md).

Native dropped-file acquisition is a private shell service with one process-wide worker and one
occupied request. It opens, checks metadata on, reads and closes the same file off the UI thread.
The pending view polls a bounded result and offers Cancel; only a current Session identity,
project/canvas and revision can accept it through the existing synchronous `import_files` route.
A blocked filesystem call cannot be interrupted portably: abandonment ends the pending view, but
keeps the process slot busy until that call returns or the process restarts. No replacement worker
is spawned. Browser drops use owned, abortable FileReaders with the same 16 MiB/file and
48 MiB aggregate body limits, a ten-second deadline and Escape cancellation. Browser PNG paste
starts Clipboard.read only after a user paste is admitted to the canvas; native copied file
references reuse the native drop worker. Late results cannot mutate a replaced or edited document. See the
[native drop decision](decisions/2026-10-18-bounded-native-drop-acquisition.md) for resource bounds
and the distinction between acquisition and synchronous engine import.

`engine::Session` now owns a validated `Project`, its command and node-kind registries, undo/redo stacks and
revision notifications. Frontends call `enabled(id, &params)` for a disabled reason and
`dispatch(id, &params)` for a JSON result. `registry().specs()` exposes stable IDs, labels,
shortcuts, alternate bindings, machine-readable JSON Schema and typed parameter documentation. Initial commands live in `graph_cmds::specs()`:
`node.add`, `node.remove`, `node.move`, `edge.connect`, `edge.disconnect`, `edit.undo` and
`edit.redo`. `node_cmds::specs()` adds `node.title` and `node.param_set`; the latter validates the
proposed node against its registered schema, including hidden parameters. An explicit null removes
an override and restores a schema default; an omitted value is rejected. `edge_cmds::specs()` adds
the atomic `edge.rewire` and `canvas.delete`, and `create_cmds::specs()` adds `node.create`, which
instantiates a registered kind with its defaults (quick-add keys and the palette use it; `node.add`
still inserts exact detached graph data). IDs in parameters are caller-supplied. Handlers inspect an immutable
context and return effects; they cannot directly mutate the live document. Hosts may inject typed
immutable resources for selection/settings snapshots or explicit capabilities; missing resources
return Unsupported. Handlers may return `Effect::Service` with a capability id and bounded JSON request. The session
invokes an injected host callback under its guard, bounds the response and leaves document/history/
events alone. Missing services return Unsupported; the host owns external atomicity/idempotency,
and no retry is automatic. A callback error, invalid response or panic can occur after an external
side effect commits; hosts must reconcile it. The session guarantees only document/history/event
preservation, not rollback of external effects. This seam does not itself implement settings persistence or job enqueue.
`Effect::None` returns a bounded result without document, history, revision or event changes.
`Effect::Export` writes one result's bytes to one path a person chose (`history.export`, #557).
`Effect::LocalExport` is the batch (#98): the handler resolves each requested result against the
immutable document and returns a bounded plan of names and references, and the session publishes
each one into a folder the app authorized — through a pinned root descriptor and the same
hash-verifying asset copy as `Effect::Export`, but not its path-based publisher. Existing files are
replaced through a staged rename; new names use exclusive creation and may be visible during copy
or left partial after a crash/failed cleanup (see the [batch decision](decisions/2026-10-21-batch-folder-export.md)).
Like a save, neither changes a document,
history, revision or event, so neither is an undo step. Writing there is authority the app grants by
injecting `local_export::ExportHost` after a person chooses a folder — a destination named in a
parameter is never authority — and without it `export.local_plan` and `export.local_run` return
Unsupported. File → Save workflow results (#966) now scopes an ephemeral grant for
`export.results_plan` / `export.results_start`. The `media.export` node (#746) never runs: the
planner resolves it away like a router, and `export.node_plan` / `export.node_run` build the
`export.local_*` request from the card and the host's grant, so no run, recompute, undo, autosave
or replay writes a file (see the [media.export decision](decisions/2026-10-28-media-export-node.md)).
`Effect::LocalExport { background: true }` runs the plan on the shared export worker. The new command
snapshots all/active history or exact historical targets, uses the shared background export
worker and quit watch, and atomically publishes complete new media plus a provenance manifest
without replacement. See the [workflow save decision](decisions/2026-10-27-workflow-result-saves.md)
for bounds, cancellation and current Unix-only secure folder writes.
`Effect::ZipExport` puts the same files into one ZIP (#1224): `export.results_zip` the workflow
results with their manifest, `export.node_zip` what a card would write. They build on the folder
exports' own selection, names, manifest and recipes, and need no folder grant, so they work on Windows
too. The export worker streams each result from the asset store into a staged file that replaces
the destination only when it is complete. Without a `path` the browser host adds one file for each
`Session::step_export` to a ZIP in memory, up to `zip_export::BROWSER_LIMIT`. The ZIP writer is
`nodecraft_format::media_zip`, which the timeline archive uses too. See the
[ZIP decision](decisions/2026-12-22-results-as-one-zip.md).
One entry failing reports that entry and lets the others run. Unlike `Effect::Export`,
the batch does not bypass a pending file operation: it settles a pending save first and refuses to
run while a project open is in flight. Both write stored bytes unchanged: conversion and
vectorisation return Unsupported rather than approximating, and a text result is refused.
With `recipe: true` they, `export.results_*` and `export.node_*` also store how an image was made:
one text chunk more in a PNG, or a `.recipe.json` file beside another image. `recipe` in the engine
builds it from the recorded settings through a list of allowed fields, reads it back from dropped
files, and rebuilds the cards (`recipe.rebuild`); see the
[recipe decision](decisions/2026-12-22-recipes-in-images.md).
Consecutive effective moves coalesce across redundant pointer samples and non-document effects.
Selection deletion belongs to the canvas selection command; single-node removal has no Delete
binding. Frontends can map redo's Ctrl+Y alternate in addition to its primary shortcut.

Dispatch bounds JSON nesting, item count and text bytes before recursive deserialization.
Dispatch invokes every custom enabled hook. Builtin graph enabled checks preview the graph only
in `Phase::Preview`; dispatch defers that graph work to one `Changeset::stage` transaction.
The staged draft and inverse publish together. Borrowed canonical replay accounting reserves the
AddNode restore spelling and the complete changeset envelope, avoiding a second undo/redo staging
pass. Parameter decoding borrows JSON and reports allowlisted field paths and error categories,
never raw input values or arbitrary map keys. Native panic unwinding returns an
internal error while preserving document/history/events; abort-only targets still depend on
validation. History limits and explicit drag tokens are specified in the
[engine-session decision](decisions/2026-10-16-engine-command-sessions.md), with the later
[history-step limit update](decisions/2026-10-17-200-node-performance.md). Each
subscriber calls `events_since(cursor)` and advances its own cursor to the last notification;
an expired cursor requires reading the current document and revision again. These notifications
are an invalidation log, not a persistence or collaboration journal. Applied changeset events
remain dependent on a separately bounded journal/subscriber API: attaching full payloads to 256
notifications would otherwise multiply the 64 MiB graph transaction cap. Granular generation edits
use the same command effect path: undo retains only the affected entry or active selection,
and both the inverse and the canonical redo must fit the engine history budget before dispatch
publishes any document, history or event change.

## Shared Craft libraries

From [storytold/craft-libs](https://github.com/storytold/craft-libs), pinned to one immutable
`rev` in `[workspace.dependencies]` (bump in its own PR):

| Crate | Used for | Where |
|---|---|---|
| `craft-ui` | widget palette and theme helpers, icon catalogs, tabs, docking | `ui-egui` |
| `craft-quit` | platform-correct quit and close (macOS app menu, close requests) | `ui-egui`, `apps/nodecraft` |
| `craft-settings` | settings file, platform folders, portable mode, recovery | `engine::settings` |
| `craft-atomic` | crash-safe saves | `format` (M1) |
| `craft-pdf` | PDF rendering and text extraction | `media`/`nodes` (M8) |

## Build provenance

`nodecraft_engine::build_info` reports the workspace version plus the commit and build date baked
in from `NODECRAFT_BUILD_SHA` and `NODECRAFT_BUILD_DATE` (set by the packaging scripts and CI).
`nodecraft --version` and `nodecraft-cli --version` print it.

## Plugin planning

The [plugin RFC](plugins-rfc.md) proposes data-only packages first and a gated executable
feasibility phase. Text-action packages (#173) were the first runnable kind: their actions are
bounded text expressions (#165) the engine evaluates itself, run only under a grant for the
package's exact digest. Provider-template packages, whose requests the host's broker sends
itself, are M5 work tracked in #174. Module (`rust_wasm`) packages are refused at install.
Its phase A, the package and wire contract, is the standalone `plugin` crate
([specification and limits](plugin-wire.md)): pure decoding and checking, no I/O, no runtime.
Phase B's verifier and local store are `plugin-store`; packages install disabled and nothing
in them executes during lint, install or project open. The engine's `plugins.*` commands reach the store through the host's
`plugins.store` service; the desktop app keeps it in `<settings>/plugins/store` with the trust file
`<settings>/plugins/trust.json`, and refuses any package ID the app itself registers. The
browser keeps the store in memory for the session and never runs packages (#823).
The native app initializes and accesses the store on a dedicated bounded worker, not its egui
thread. Every lifecycle request returns `{pending: string}`; `plugins.result` reads a retained
queued/running/completed/failed envelope, and `plugins.forget` explicitly releases a terminal
slot. There are 16 total outstanding slots, including completed results, so clients must
acknowledge results before admitting unlimited further work. Synchronous hosts keep their direct
result contract. Native store operations hold a nonblocking, cooperative `.lock` file guard
through verification, index comparison/publication and cleanup. See the
[worker, locking and placement decision](decisions/2026-10-19-plugin-store-worker.md).
Future integration must preserve the existing layers, engine mutation path and wasm support.

## Live action work

`engine::live_actions` owns one cancel signal and cumulative work quota per live round.
`action_exec::control` meters action/input costs, media reads, CPU reference work and PDF
checkpoints using checked atomics, including WebAssembly. Action/media libraries accept
synchronous callbacks and return errors on interruption; default callers retain their existing
operation limits. The shell cancels obsolete session/revision/canvas/draft owners before waiting
for a worker, and derived-result publication also refuses late cancellation. Quota failures
carry input hashes so the same expensive input waits for an edit or an explicit run.
See [the live-work policy](decisions/2026-10-27-live-action-work.md).

An action that finds the project's storage Busy waits for it, for at most 30 seconds in all, and
then fails saying so (`action_exec::storage`); a Stop ends the wait. So every action that reads a
file has a thread of its own (`ActionExecutor::long_running`), and actions given media have a
scheduler lane apart from other local work (`exec::run::local_lane`). Once its files are read, a
picture, PDF or 3D conversion step takes one of the app's two turns to work on them
(`storage::Turn`), which bounds the memory of all runs together. An action never goes on
without a file or a font because the storage was busy.
See [steps wait for storage](decisions/2026-12-24-steps-wait-for-storage.md).

## CPU text actions

`actions::text` provides bounded split, replace, concat and named-template algorithms with typed
serde requests and stable action IDs. They do not mutate graph state; the action node kinds
(#410) and live recompute (#88) call them from `engine::action_exec`.
See [text action contracts and limits](text-actions.md).

### Canvas instance consumption

The graph-backed shell caches checked `NodeKind::resolve_instance` descriptors and validated
visibility by session revision. It borrows node/default values on idle frames and creates full
text drafts only for focused editors. Widget drafts and drag previews are view state; accepted
edits still dispatch the shared commands. `node.param_set` validates the resolved instance's
ports and proposed parameters before returning a SetParam changeset. Configuration remains
untouched. Builtin command schemas include all current scalar Value variants and Node.config;
null is the reset sentinel for a parameter, not a stored Value variant.

`canvas.stale` uses the same authoritative Session/Context node-kind registry as node edits and
rendering. Builtin sessions require no separate Registry resource; custom sessions inject kinds
once through `Session::with_registries`. The query remains read-only and its enabled check only
checks the canvas, leaving staleness computation to dispatch.

The response preserves `nodes` as the known stale set and adds `unknown_total` plus `unknown`
(null or `{node, cause, kind, reason}`). Only active results with recorded input hashes are
checked. Local invalid hashes do not themselves seed staleness; unknown is not proof of freshness.
The first diagnostic follows canvas NodeId order and identifies the actual rejected target,
source or router. It reuses the query's cached, bounded public-safe reason without another hook
call. More unknown results are counted rather than collected into an unbounded message list.
The existing 576-byte diagnostic reservation shares the hash query's sticky admission budget;
global refusal returns an error without a partial report. Enabled/Preview remain cheap. The
legacy `stale()` set API and quote callers keep their behavior; completed paid runs still retain
results with unknown hashes when hashing fails. Control/MCP expose the command's same JSON.

## Project persistence (#54)

`format::Snapshot` combines a validated graph, a content-addressed `AssetStore`, and a checkpoint
epoch. Native indexed descriptors are unverified until an immutable verified lease is acquired;
resident small values retain their verified byte contract. `encode`/`decode` remain the bounded
classic v1/v2/v3 stored-ZIP codecs; native typed plans support streaming v4. Neither extracts archive paths. The version gate precedes graph deserialization. ZIP directory/local-header
validation runs before the ZIP library allocates its directory. Only `project.json` and canonical
`assets/<lowercase-blake3>` regular entries are accepted, with matching lengths, CRCs and hashes.
Unknown JSON fields are tolerated; optional graph collections default empty. IDs, kinds and format
version remain required. Unsupported versions produce an update error.

The frozen small v1 limits remain 64 MiB per archive, 4 MiB manifest, 1,024 assets, 16 MiB per
asset and 48 MiB aggregate media. V1 excludes ZIP64, compression, encryption, directories, comments
and extra fields. Native v4 supports stored ZIP64 with 8 GiB assets, 64 GiB aggregate assets and a
65 GiB archive, retaining the 4 MiB manifest and 1,024 asset limits. The v4 container
carries the current v3 graph vocabulary; historical v1/v2 retain their raw role gates. Saving includes referenced params/history assets;
undo/redo-only assets remain privately retained. See [storage.md](storage.md) for exact capabilities,
quotas, lifecycle, trust boundaries and the qualified macOS physical ZIP64 results.

Hosts construct `Session::with_storage(snapshot, storage)`. A `ProjectStorage` instance belongs to
one session. Native hosts provide `NativeStorage` with a private, session-unique recovery path;
an OS lock on a persistent recovery-side file prevents concurrent recovery writers and releases
on process exit. Project destination locks use a private per-user app-data directory (see below).
Native paths retain `PathBuf`; command parameters use UTF8 filesystem paths (native) or opaque
keys (web). Browser hosts implement `ProjectStorage`; `MemoryStorage` supports deterministic tests.
The desktop/CLI adapters will supply these services when they connect their document sessions.

`file.open`, `file.save` and `file.save_as` use the same registry/dispatcher as graph commands and
never open dialogs. Native Open admits metadata, graph structure and reference presence, privately
copies/rechecks the archive, and creates its self-contained recovery checkpoint before publishing
a replacement document. Individual asset content checks remain deferred until use; it resets undo/redo and preserves monotonic event
cursors. Discarding a dirty document requires explicit `discard_dirty: true`. A successful save
updates location and savepoint after atomic publication and breaks drag coalescing. Native storage
remembers what the project's file held when it was last read or written there (`FileBaseline`: size,
times and digest) and compares it before a save: a file whose metadata moved is hashed, and one
whose content changed, or another file that a link in the project's location leads to now, refuses
the save as `Conflict` (`is_changed_on_disk`) with nothing written, unless the command says
`overwrite: true`. `Session::file_baseline` gives it to the host to keep
beside the recovery journal, and `Session::recover_from` takes it back, so recovered work is held to
the same comparison (`docs/decisions/2026-12-22-safe-saving.md`). Undo entries
carry content state IDs, so undo/redo to the saved state clears dirty even though revision increases.
`file_status()` plus `status_revision()` notify hosts of save/dirty/recovery changes independently
of `DocChanged`; saving does not manufacture document edits.
`file.new {discard_dirty?}` puts a new, untitled project with one empty canvas (`engine::starter`, also what a window starts
with) in place of the open one, under the same refusals as Open and with a project id of its own
([decision](decisions/2026-12-22-new-project-and-canvases.md)).
A host that installs a `SaveRunner` (the native app) can pass `background: true` to `file.save`/
`file.save_as`: the snapshot is taken on the calling thread, the file work runs as a `SaveJob` on
the host's thread, and the result is `{saved:false,saving:true}` until `Session::poll_file`
reports the outcome. Every later change waits for the pending save first; reads do not
(`docs/decisions/2026-10-19-background-saves.md`). `file.open` takes `background` too and returns
`{opened:false,opening:true}`; until it settles, pure reads run and every edit, run, import or
other file command is refused as `Busy`, since the document is about to be replaced.
`file.cancel` (a read, so it never waits) asks the pending operation to stop: a save stops until
its destination is published, an open until its replacement checkpoint is, and the outcome says
which happened. `FileStatus::operation` gives the kind, phase (`preparing`, `reading`, `writing`,
`checkpointing`) and whether a cancel was asked for
(`docs/decisions/2026-10-19-background-open-and-cancel.md`). `Session::recover_in_background`
restores work from a kept journal the same way (kind `recover`): the media are copied into this
session's workspace and the checkpoint written on the runner, changes are refused meanwhile, and a
cancel or failure before the checkpoint publishes keeps the current project and its journal.
`Session::dispatch_without_waiting` is dispatch for callers that must not block (the desktop's
control channel, MCP and agent): where dispatch would wait for a background save, it refuses as
`Busy` naming `file.cancel` (`docs/decisions/2026-11-04-background-recover-and-close-out.md`).
`Session::attach_storage` gives a session started without storage its storage later,
checkpointing the current document there. The desktop uses it after a crash: it starts its window
without storage while a thread holding the journal's lock keeps the earlier journal aside, then
attaches the storage once that has settled
(`docs/decisions/2026-11-05-startup-keep-aside-off-the-ui-thread.md`).
`Session::hold_for_recovery` refuses everything but reads as `Busy`, from every surface, while the
host asks what to do with recovered work; the host lifts it to carry out the answer.
`Session::untouched` says whether the document is as it was started, opened, joined or recovered: edits that
arrived from others sharing it count, though they leave no undo step.

`ProjectStorage::prepare_open_snapshot` returns a typed `PreparedSnapshot`, retaining the previous
active destination while staging a candidate. Decode/checkpoint failures call `cancel_open`; only
successful publication calls infallible `commit_open`. Native Session uses `ArchivePlan`,
`CheckpointPlan` and `FramePlan` overrides end to end. Legacy `prepare_open`/byte methods retain
their frozen small v1 behavior; defaults refuse native large/lazy plans before materialization or
legacy writes. Locking/read-only adapters must forward the complete typed protocol. `file.open` returns `{opened:true,read_only:bool}`, and
`read_only_reason` when it is ([below](#why-a-project-is-read-only)).
`FileStatus.read_only` means the source cannot be overwritten: file.save is disabled/refused,
while local edits/recovery and Save As to a different writable destination remain supported.
Native canonical aliases cannot bypass that source restriction. A published Save As adopts its
new destination even if subsequent recovery checkpointing fails, retaining existing save semantics.
`save_plan` reports the capability of a successfully published destination. The legacy
`save_with_access` remains the small v1 fallback; locking wrappers must forward the typed methods.
Native admission uses a short per-canonical-directory OS gate (at most two seconds of waiting,
then Busy), shared by prepare-open and save. Existing destinations acquire their canonical project
guard before any write. New destinations canonicalize the actual published file and acquire that
guard before releasing admission. Postpublication identity/guard failure reports successful
publication with ReadOnly capability, never an unpublished-save error. Save results include
`{saved:true,recovery_ready:bool,read_only:bool}`; FileStatus and the saved location agree.
Directory gates are released after adoption, so unrelated files can remain open concurrently.
Existing symlinks and chains are supported only when the complete destination canonicalizes.
An unresolved/dangling leaf symlink is rejected before admission and reserved-path checks;
callers must choose the actual writable target. Only an ordinary absent leaf may fall back to
canonical parent plus filename. Missing parents, cycles and metadata/permission errors refuse
publication rather than guessing which directory an atomic writer would follow.

#### Why a project is read-only

`ProjectAccess::ReadOnly` carries a `ReadOnlyReason` (`nodecraft-format`, `read_only.rs`): a lock file
that can't be used, a folder that takes no new file, a file or folder marked read-only, a saved file
another window holds, or one that can't be found again. A refusal has the system's error number and a
`Cause`, which holds only what the answer tells apart: Windows says "access denied" of a permission
and of a file being deleted alike, and so does NodeCraft. `FileStatus.read_only_reason` keeps it for
the window; `file.open`, `file.save` and `file.status` return it as `{code, message, cause?, os_error?,
every_project?}`, and the log gets it without the path. `every_project` says that the refusal would
meet **Save as** too, which needs a lock as well; **Save a copy** needs none. A project open in another
window isn't opened read-only but refused as `Busy`. A lock that can't be taken never becomes one
that isn't needed ([decision](decisions/2026-12-24-why-a-project-is-read-only.md)).

This assumes cooperating processes and stable filesystem names; external deletion/renaming,
noncooperating writers, hard-link aliases and different OS users are outside the lock protocol.
All format-native calls to the upstream PID-named writability probe share a process mutex;
the helper stays upstream. Independent users of that helper outside this crate are not serialized.

Recovery files contain a complete checkpoint plus append-only, BLAKE3-checked changeset frames.
Every edit, undo, redo and intermediate coalesced move is appended to the OS before publication.
Native recovery keeps its append handle open and a worker group-syncs pending bytes every 250 ms,
plus scheduler/filesystem latency. This bounds the ordinary power-loss window without syncing
every pointer sample. Save and explicit clean close flush synchronously. Worker failures latch
and surface on append/flush; an edit whose append fails does not publish.
Sync captures a cloned handle, file generation and appended sequence under the state mutex, then
releases it before syncing. A separate sync gate serializes worker/explicit syncs without blocking
appends. Success advances durable only through the captured sequence; concurrent appends remain
dirty. Each generation owns an atomic failure token checked before/after append, so a known failure
latches immediately without waiting for the state mutex. Checkpoint publication advances generation
and replaces that token; stale handle completion cannot clear new dirty data or poison a new file.
Explicit flush covers its invocation boundary, or a durable replacement checkpoint, and clean close
waits for that boundary before discard. Overflow is rejected before checkpoint/append publication.
Newly referenced asset bytes accompany the first frame that needs them. Frames are sequence- and
checkpoint-bound. Frozen NCRJ0001 keeps 64 MiB frames and a 128 MiB journal. Native NCRJ0002
allows 65 GiB frames, a 65 GiB tail and a 132 GiB journal, with bounded 16 MiB record JSON and an
independent 1,024-identity/64-GiB recorded-assets ledger. Save resets that ledger; logical GC does
not. Replay validates graph/reference semantics after every frame. V1 checkpoints perform the
full body walk; native v2 checkpoints retain unverified indexed bodies. Subsequent frames recheck
surviving nodes whose asset-bearing data changed
(AddCanvas, add/set/restore node, SetParam and AddGeneration). Unchanged references remain valid
because stored asset bytes are immutable. Config, nested Values and all generation outputs are
included. Removing a bad reference in a later frame cannot hide it. Moves need no asset walk.
Frames are applied to one draft (`graph::Replay`), which is validated after each but copied only
every 64 frames, so that a refused frame can be taken back. Before accepting an edit, the
session preflights canonical forward/inverse replay with max sequence digits, the Record envelope
and every retained asset as potentially additional after a checkpoint. Full binary headers count
toward the applicable wire frame limit, so accepted undo/redo cannot become oversized after
saving an empty or smaller document. Any physical outer framing/length/checksum damage yields the complete
validated prefix, even when later frames survive. `Recovered.damage` reports the first damaged
frame's absolute byte `offset` and typed `reason`; `truncated_tail` remains true for existing hosts.
The decoder stops there and never applies any later frame. A frame whose checksum is right but whose
change can't be read or applied (a newer version's change, a missing or invalid asset, a stale or
reordered record, a malformed inner envelope) stops it the same way, with the reason
`UnreadableChange` and nothing of that frame applied. Only an invalid checkpoint is a hard error.
In a long session without a save the host has the frames replaced by a checkpoint of the document
(`Session::compact_recovery`) while the person pauses; whatever needs the storage stops it first.
An ambiguous append failure preserves live state and disables edits until a successful save
replaces the journal. `NativeStorage::recover` preserves the original bytes and latches a damaged
journal against append until a fresh checkpoint is published. Pure `journal::recover` cannot
mutate storage; other hosts must honor the same checkpoint-before-append contract and report
the reason/offset while retaining the evidence. Constructing a new
session from it writes a fresh checkpoint and presents it as untitled/dirty, requiring an explicit
save destination. Recovery selection/presentation belongs to the host; it never silently overwrites
a newer saved project. The desktop keeps records beside each journal and kept copy: `.location` (its
project file, for folders without the next), `.origin` (the checkpoint of the journal it is about,
`Session::recovery_checkpoint`, the project file, its baseline, and the kept copies the work was
itself recovered from; believed only for a journal with that checkpoint) and `.unreadable` (this
version can't replay the copy, or not to its end and the readable part is saved, so launches skip it). Work goes back to its file only while the file is
still what it was made from; otherwise it is recovered untitled.

`craft-atomic` writes same-directory staging files, syncs before publication and replaces the
destination. A storage save error means unpublished. Its directory sync after rename is best effort,
so success means published, not a guarantee against hardware failure. A recovery-checkpoint failure
after a published save returns `{saved: true, recovery_ready: false}`, records the saved location
and state, and disables edits until another save repairs recovery. Hosts must surface that status.


### Persistence integration boundaries and tracked storage work

Save prepares one immutable digest-bound `ArchivePlan`; its exact bytes feed the destination and
self-contained `CheckpointPlan`. Native Open copies/reindexes before install and reuses current-family
private bytes for checkpointing; historical graph inputs migrate before new append. Indexing, checkpoint transfer and deferred per-asset verification
are separately measured operations; lazy Open is bounded in resident bytes, not zero-total-I/O. After a save, asset GC preserves references
from both the live document and bounded undo/redo payloads; discarded redo assets can then be
reclaimed. Hosts must call `Session::close_recovery` on a clean close (or explicit dirty discard)
to flush and remove recovery; dropping a dirty session intentionally leaves recovery available.
Native project destinations use lock files in the per-user NodeCraft app-data
`project-locks-v1` directory, named by a BLAKE3 hash of the canonical native path bytes. The directory
is private (0700 on Unix); symlink/unsafe lock entries are refused, and project destinations cannot
overwrite these private files. A profile with its own `NODECRAFT_CONFIG_DIR` keeps them in that
folder, beside its recovery journal, as does any storage not given a lock folder (tests, tools): it
doesn't see the windows of other profiles, and the changed-file check on save stands in for the lock.
The app sweeps lock files unused for a day from a background thread. Whoever locks a file checks
afterwards that it is still the one at its name, and the sweep moves a file only while holding its
lock, first to `project-locks-v1-retired`, where older versions that don't check are still found; see
the [decision](decisions/2026-12-22-sweeping-project-locks.md). The same thread removes temporary
files that writes cut off by a crash left in the settings folder over a day ago; a recovery journal's
own are removed when the journal is next opened. A storage session holds only its active and
pending candidate guards, releasing the old guard after a successful Open/Save As and the candidate
on failure. Historical destinations do not impose a64-location limit. Actual contention is Busy.
A refusal that may pass (Windows, while a file is being deleted or another program holds it) is tried
again for up to a second, once for all lock files of an open or a save; the lock of a file that a save
has just made is taken after that, with a second of its own. A readable source in a
read-only directory or with unavailable private lock infrastructure opens explicitly read-only, with
the reason; writable saves always require a real destination guard and write capability.
The protocol coordinates cooperating processes for the same OS user and canonical path spelling.
Hard-link identity and writers under other OS users/other lock protocols are not coordinated; it
does not imply universal filesystem exclusion. Recovery-path protection remains separately enforced.
Format checks ZIP parser entry-count agreement. `types::Blake3` is canonical for project/journal
references; format's `canonical_hash`/`media_hash` bridge the standalone media cache key without
illegal orphan From implementations. Known MIME signatures and dimensions from available bounded image probes are
verified against bytes. Duration/sample-rate/channel/page metadata remains advisory until the
[media milestones](plan.md#7-roadmap) provide the corresponding bounded probes.

Native streaming storage and opaque verified consumption leases are implemented for #147.
The frozen byte codec remains the explicit small-host compatibility path. Browser/memory hosts
refuse unsupported streaming capability before reading input; no implicit whole-body fallback is
allowed. The native macOS physical harness passed with a 4,294,967,297-byte asset and a later
entry's actual ZIP64 offset above u32::MAX. An atomic failure after 4,294,967,296 successfully
forwarded file-write bytes preserved the old destination/recovery. These are qualified physical
results, not cross-platform, total-RSS or durable-device-write proof; final coherent CI remains
required. Full results, APIs/limits and reproducible commands are in [storage.md](storage.md).

Comments owns format v2 with frozen exact-v1 migration fixtures and an explicit NCRJ0001→NCRJ0002
checkpoint transition. Unknown versions reject before typed graph decoding. The persisted Tag/Field vocabulary is introduced by the v3 compatibility bridge (#193), with
NCRJ0003 recovery. Frozen v1/v2 paths still reject those reserved roles rather than dropping them. Native storage
accepts all three classic families and migrates into NCRJ0004 before new appends.
Both older journal versions retain their original embedded archive hash while replaying, then
require an atomic v3 checkpoint before appending. The bridge adds no Tags/Fields commands or UI.
See [local comments, replay certification and format ownership](comments.md).

### Frozen-v1 bridge on the current graph

The v1 archive and `NCRJ0001` journal keep the exact08586e representation contract. A contextual
raw-JSON gate runs after container/version/checksum admission and before typed graph/changeset
decoding; writers apply the same gate to bounded manifests/records before publication. Node
configuration (including explicit empty/null keys in incoming v1), scalar Bool/Number/Integer/
Unsigned values in actual params/history, Note/discussion fields, generation input hashes and
reserved newer Tag/Field members require newer format support. Harmless extension objects
outside those roles retain the old serde behavior. Diagnostics are value-free `Unsupported`
errors. No fixture headers or version numbers are rewritten.

Current nodes with empty config and legacy Text/Media/List data remain saveable. Memory-only
sessions support the full current graph, including config/scalars and undo/redo. Storage-backed
sessions graph-stage prospective documents and preflight forward/inverse replay before append
or history publication. A validated v1 checkpoint plus complete frozen contextual forward-role
guards preserves compatibility inductively; unchanged representation needs no additional full
project traversal. Archive/Save/Open retain full validation and the 4-MiB manifest cap, without
imposing that smaller cap on incremental editing. Record preflight retains max-sequence,
canonical replay and binary/asset overhead reservations, then allocates an additional bounded
record buffer (at most16 MiB) and temporary parsed JSON tree for compatibility. This is an extra
allocation/pass, not zero-copy; the guard retains no accumulating metadata. Config media walkers
already cover live and retained-history references for the later v2 writer, although v1 refuses
nonempty config. Full config/scalar persistence arrives with the coordinated Comments-v2
migration; it is not silently added under v1 or the large-asset container v2. The later graph
format must coordinate its version allocation with this container contract.

A local macOS debug-profile sample used a 262,445-byte canonical-shaped record containing a
256-KiB text parameter: 100 full replay preflights took 1.296 s. This includes canonical budget
traversal, the extra bounded serialized buffer and raw JSON parse/guard; it measures neither
fsync nor durability. The buffer length is measured, not a claim about total heap usage (the
parsed JSON tree is additional). The ignored `compatibility_preflight_cost` test reproduces the
sample without timing assertions.

Persistent preparation returns a private, non-Clone bundle pairing the graph-staged document
with an opaque admitted forward replay. It captures only referenced immutable asset bytes and
their canonical replay budgets. Append consumes this proof, derives additional assets from
forward references minus already-journaled hashes, and accepts no substitute document/store.
Surviving changed nodes receive incremental MIME/dimension/reference checks against the complete
source store; unchanged references retain the validated-root proof. Ordered valid-final batches
and every inverse/future canonical redo remain admitted through the same path. Arbitrary public
`journal::frame` callers still receive full replay admission.

The bundle carries a private session source identity and revision. Commit rejects a proof from
another session, earlier revision, asset import or save/asset-GC epoch before append. Only a
successful publication/import replaces identity; failed preparation/import/append preserves it.
Availability graph-stages document effects once through Session, including generic/custom commands;
handler preview callbacks only check editability/parameters. Read-only Preview early returns stay
cheap. Opt-in `validation-metrics` exists for deterministic downstream tests, with no product-build
counter cost. Graph cloning/application, structural validation and byte-budget serialization still
traverse the project per admitted edit; this is not a constant-time or linear-total edit claim.

### Runtime result recording and frozen-v1 storage (historical; current writers use Comments v2)

The current `exec::run::Run` returns caller-owned completed results; it does not mutate a
Session or automatically wire desktop execution. A host can turn a result into one changeset
with `record_changes` and dispatch it through the ordinary command admission boundary.
Memory-only sessions accept stamped results and retain undo/redo. Frozen-v1 storage refuses
`Generation.input_hash` with an actionable Unsupported error before journal append or document,
history and identity publication. The caller retains the completed result for explicit later
handling; the engine must neither discard its stamp nor silently widen v1 to save it.

### Local comments and notes

[Comments](comments.md) adds bounded flat threads and canvas/node anchors through graph changes,
engine document commands and a scoped UI view service. Node deletion detaches discussions; compact
restore metadata plus certified exact F/I/R staging preserves undo/redo budgets. `structure.note`
is a generated plain-text no-port node whose plan intentionally contains no jobs. In a shared
project, messages are signed with the share name and a link's role limits who may change them
([share links](decisions/2026-10-22-share-links.md)); no provider call or comment search is implied. Draft capacities/Session identity,
explicit Save/Cancel, versioned migration and current format ownership are specified in that contract.


### Comments-v2 on the current persistence host

Comments advances current archive writers to version2 and recovery writers to NCRJ0002. Frozen
v1 reads retain the landed contextual guard, including Generation.input_hash and default/null
reserved-role refusal; original archive bytes still determine legacy frame identity. Opening or
recovering legacy data must establish a new atomic v2 checkpoint before appending v2 edits.
Current v2 admits config, scalar Values, stamped generations and local threads; future Tag/Field
roles still reject. The earlier frozen-v1 runtime/storage restrictions above describe the previous
writer and are superseded for current writes, not weakened for v1 reads.

Private prepared admission, immutable referenced bytes, source identity/revision, complete-source
changed-asset validation, ordered valid-final batches, actual canonical redo reservations, physical
prefix damage recovery, staged Open rollback, source access/locks and sync generations remain the
same persistence path. No second Comments save/append service exists. Save availability validates
the current bounded manifest; incremental edits keep their existing replay/graph limits rather than
imposing the archive's smaller manifest ceiling on every edit.

## Optional native video sidecar

`media/video` provides the standalone bounded native FFmpeg service described in
[media-video.md](media-video.md). Native app builds enable the library feature and discover
installed tools. The UI uses the service for card previews and playback, and the engine uses
it for Timeline and video-action renders. The library depends on external Rust crates and
invokes FFmpeg and ffprobe as processes. WebAssembly exposes an Unsupported host setup path.

## Selected-node formatting

Selected-node formatting lives in graph's pure `layout` module and engine's `layout_cmds`.
The UI supplies a revision-stamped scoped geometry capability, including history-strip body
height at fixed reference zoom. Advisory Preview validates structure without solving or staging;
dispatch returns one MoveNode changeset through the private persistent admission boundary.
Grid and whole-DAG dependency modes move selected nodes only, with one undo step; see
[the decision](decisions/2026-10-18-selected-node-auto-format-70.md) and [UI design](ui-design.md).

### Colour tag mutations and filtering

The graph’s compact `SetNodeTags` operation stores only per-node tag IDs and their inverse. Its aggregate inner-assignment limit is independent of the outer changeset operation count, and generated inverses use the same validator. Engine `tag.put`, `node.tag_set` and `tag.remove` own document mutation through Session transactions. Scoped `canvas.tag_filter_*` commands delegate view state to the live host; headless persistent edits remain available. See [color-tags.md](color-tags.md) for strict command schemas, version3 persisted color metadata, filter/jump semantics and resource bounds.

## Canvases (#1226)

`canvas.create`, `canvas.rename`, `canvas.duplicate` and `canvas.remove` (engine `canvas_cmds`) are one
undo step each and work on sheets too. A copy gets ids of its own for everything on it, derived
from the copy's id; `canvas_cmds::duplicate` rewrites what names something on the canvas. A removal asks the
run host (`Services::run_host_canvas`) whether a run, a followed job or a held result still needs the canvas.
Whatever adds a canvas goes through `canvas_cmds::with_room`, which keeps the project within
`graph::MAX_CANVASES` and lets the stubs of removed Technique versions go when room is needed. See
[the decision](decisions/2026-12-22-new-project-and-canvases.md).

## Batch Generate sheets (#163)

A sheet is a canvas whose `kind` is `sheet` (`graph::CanvasKind`). Format v1 can't represent
that field, so it refuses to read or write a sheet. Engine `sheet_cmds` treats the sheet's
Generate cards as its rows, listed top to bottom by position. The commands are:

- `sheet.create`, `sheet.list` and `sheet.rows` create sheets and read them.
- `sheet.rows_add`, `sheet.rows_duplicate`, `sheet.rows_remove` and `sheet.row_move` edit the
  rows. Each is one changeset, and it moves the rows back into one column.
- `sheet.reference_wire` and `sheet.reference_unwire` wire a source node into rows. A node wired
  into every row is a shared reference.
- `sheet.expand` turns a prompt template with `{{name}}` variables into one row per combination
  of the variables' values (their Cartesian product), each repeated `copies` times; image
  variables wire one image source per row. `dry_run` returns the count and first prompts without
  editing; a real expansion is one changeset, adds at most 100 rows, and records each row's
  values under node config `nodecraft.sheet_expansion`, which the recipe hash leaves out. See
  [the template decision](decisions/2026-10-28-sheet-templates.md).
- `sheet.rows_import` turns the rows of a table into sheet rows: each column goes to the prompt,
  the model, a setting, or a `{{variable}}` of one template. Up to 1000 rows are one changeset. A
  cell that can't be used is reported with its row and column. `dry_run` returns the counts, the
  problems and the first rows. The table is read by `nodecraft_engine::table`, the one reader of
  CSV, TSV and pasted cells, which `nodecraft-cli batch` uses too. See
  [the decision](decisions/2026-12-24-rows-from-a-table.md).
- `sheet.place` puts rows' active results on a plain canvas as source cards (as
  `history.extract` makes them), four across in row order, each recording its sheet, row, result,
  output, item and asset under node config `nodecraft.sheet_result`; one changeset. A row's
  results are its card's history (#81): a re-run adds one and makes it active, and `sheet.rows`
  reports the active `generation`, the row's `results` count and the active one's `position`.
  Rows' results export through `export.local_plan`/`export.local_run` by the `output` it reports.
  See [the results decision](decisions/2026-11-02-sheet-results.md).
- `sheet.rename` names a batch (one undo step); `sheet_cmds::batch::retry_failed` picks the rows
  "Retry failed" runs: those whose latest run failed or left a partial result, never a success,
  and never a row `RetryHolds` names (running, a held paid result, or a job that may already have
  been charged, which the run host remembers until the row runs again).
  A started run is the snapshot it was quoted from: an edit after the quote refuses the start, and
  an edit while a row runs leaves its result out of date. See
  [the batches decision](decisions/2026-11-03-sheet-batches.md), which also sets the sheet's
  limits and how a sheet differs from the Batch node (#92) and `nodecraft-cli batch` (#97).

Commands that add nodes or wires take one `seed` and derive every new id from it with blake3, so
replays are deterministic. Cells are card parameters, so bulk edits use
`node.params_set_bulk`, and a run of rows uses `run.quote` and `run.start`. The row commands
refuse to grow a sheet past 1000 rows (`MAX_ROWS`) and, except for `sheet.rows_import`, add at most
100 at a time. See
[the decision](decisions/2026-10-20-batch-sheets.md).

In the desktop shell, the Canvases panel (`ui-egui` `app/canvases.rs`, #1226) lists the project's
canvases and sheets and makes, opens, renames, copies and removes them. When the open canvas is a
sheet, the shell (`app/sheet_view.rs`) draws it as a table in place of the node graph. Each row has an editable prompt, which is committed with
`node.param_set` when the field loses focus, plus its model, references, result, live run status,
and buttons to move and run it. One row of tools above it does the rest, with what has no room in a menu
(`sheet_view/header.rs`; [how it gives way](ui-design.md#a-sheet)): it adds, duplicates, removes and runs rows. Running
rows, whether selected, one or all, quotes them together in one price confirmation, the same one
Generate uses (`request_runs`). A prompt still being typed is committed before the save and
open keys act, and when a dialog takes the input; a project opens on its first plain canvas
(`home_canvas`). When the open canvas or sheet goes, by an undo, an agent or someone sharing the
project, the view goes to the plain canvas open before it, or else home, and back if an undo brings it back. The table lays
out only the rows in view, so a full 1000-row sheet draws in about the time a screenful does. "From template" opens a panel to write a template, its
variables (one value per line) and copies, with a live dry-run count and the first prompts;
Expand stays disabled until the expansion fits. Pasted cells and a dropped or chosen CSV or TSV file open "Rows from a table"
(`sheet_view/import.rs`), which reads them off the UI thread, guesses where the columns go (`import/columns.rs`), keeps a dry run of
`sheet.rows_import` beside the choices (`import/dialog.rs`) and then dispatches it. A prompt filter (ignoring case) and a status
filter (not run, running, done, out of date, partial, failed) narrow the rows shown, keep each
row's own number, and "Select shown" selects exactly the rows a filter shows. A template
variable is Text (with an optional empty value) or Images (image sources on the sheet). The
Table/Grid switch shows the shown rows that have a result as a grid of thumbnails with status
badges; clicking a tile selects its row, and ‹/› step through a row's older results. "Send N to
canvas" dispatches `sheet.place` to the plain canvas open before the sheet (a picker chooses
another when there are several), and "Export N"/"Export all" (at most 256 rows)
asks for a folder and opens the shared workflow-result save (#966) on those rows' active results,
written off the UI thread; macOS and Linux only, like that save. The tools also open the model picker for the selected rows or every row (a row's model cell opens it for
that row), open Row settings (the bulk parameter panel, #473, for one or more selected rows, with
Mixed values), wire and unwire the sheet's sources as references (files dropped onto a sheet
become sources; the menu disables a source the row's model can't take), retry the failed rows
it can without paying twice and cancel the running ones. Rows show Held for a paid result
waiting in the queue, and "No mode fits" when their references leave the model no mode. The Aspect column is the
row contract's aspect parameter, or "Not offered". The box over the first
column selects every row or none, and **Rename** names the sheet. The files under `sheet_view/` are `header` (the tools), `table`, `grid`, `template`, `import`, and `tools`
(what the tools work out: references, what to retry, row contracts).

## Official workflow templates (#953)

The authoritative catalog is external `CypherNaught-0x/nodecraft-templates`. A dependency-free data
package at an immutable Git revision embeds the offline native/wasm snapshot; no network runs during
builds. `engine::templates` shares one bounded schema/digest/archive/kind validator with external
repository CI. A Session resource retains remote metadata and a bounded archive cache; the UI host
queues at most one index or selected-content request. Catalog stamps and Session identities invalidate
UI metadata, and late results cannot import into another Session. An opaque PreparedTemplate carries
the admitted entry and graph into the existing PreparedImports/changeset boundary without resolving
mutable latest metadata again. See [workflow starters](workflow-templates.md) and the
[decision](decisions/2026-10-27-external-workflow-templates.md).

`templates::update` (#954) adds one explicit bounded update: `templates.update` hands the host a
request carrying the identities already listed and held; the host's worker reads the configured
`fetch::Source` (official HTTPS repository, or a loopback fixture in tests and debug builds), checks
the optional index signature, refuses a rewritten published version, downloads at most 16 missing
archives and verifies each against its index digest before `fetch::settle` installs them on the
session. `templates::disk` persists the last good index and verified archives through a
`TemplateCacheStore` (a `FileCache` under the settings folder's `templates/v1/` on native, a
`MemoryCache` in the browser and tests), re-verifies everything it reads back at startup and reports
damaged files instead of trusting them; `templates.status` and `templates.clear_cache` expose it. On
the desktop the UI host's template worker owns the `FileCache`: it runs `disk::load` at startup and
applies the session's queued `disk::Write`s, so no template disk I/O, hashing or decoding runs on the
UI thread. See
the [decision](decisions/2026-11-03-template-updates-verified-cache.md).

## Techniques (#93)

A published Technique version is a canvas whose `kind` is `technique`; its metadata
(`graph::Technique`: id, version, name, ports, exposed parameters) lives on the canvas and is
validated with it. The graph refuses every content change to a technique canvas, and the run
commands refuse to run one, so a published version never changes. Engine `technique_cmds`:

- `technique.draft` fills in a first version of what the other two take, from a selection or from
  the last published version, and lists what else could be an input, an output or a setting.
- `technique.check` traces the subgraph feeding the chosen outputs and reports problems
  (unknown or mistyped ports, wired inputs, planner blockers, more than 500 nodes or 1000
  jobs), each with the field it belongs to, and what one use costs by the local catalog. Against
  an earlier version it says what changes and which placed cards that takes something from. It
  edits nothing, asks no provider and doesn't need one to be set up.
- `technique.publish` copies that subgraph into a new technique canvas as version N+1, with
  ids derived from the canvas and a seed, in one undoable change. A port or parameter keeps its
  `key` under a new name, so upgraded cards keep their wires and values.
- `technique.list` and `technique.show` read versions; `technique.remove` retires one, leaving a
  stub that keeps its version number taken.
- `technique.upgrade_all` moves every card that runs an older version to this one in one undo step,
  as `technique.upgrade` does for one card: 1000 at a time, with the number that is left.

See the decisions on [Techniques](decisions/2026-10-20-techniques.md) and on
[publishing them](decisions/2026-12-22-publishing-a-technique.md).

## Live sharing (#119)

`crates/sync` mirrors a project into a yrs document, one map entry per part, so concurrent edits
to different parts all survive. `engine::collab::Collab` connects a `Session` to it: local edits
are diffed into the mirror (`publish`), and what others did is materialised, repaired by
`graph::assemble`, diffed into changesets by `graph::diff`, and applied with
`Session::apply_remote` once the assets it names have arrived. Remote edits join no undo step.
The desktop app does all but the last step on a thread of its own, from a copy of the document,
and applies the resulting `Plan` only if the session hasn't changed meanwhile; a joiner takes its
first copy of the project whole (`Session::adopt_shared`). See the
[decision](decisions/2026-10-22-share-worker.md). The browser has no threads: there the
connection is the page's `WebSocket`, and the same work runs in the frame, a batch at a time
([decision](decisions/2026-10-23-browser-live-sharing.md)).
Each peer also says where it is (`Presence`: canvas, pointer, selection); the relay names it and
passes that on, and the app draws the others over the canvas. Presence never enters the document
([decision](decisions/2026-10-23-presence.md)). The Share panel manages links, people and private
canvases with the same commands everything else uses (`share.link_*`, `share.set_name`,
`canvas.set_private`); a link's key exists only in memory in the window that made it
([decision](decisions/2026-12-24-share-links-in-the-panel.md)).
`nodecraft-cli relay [--listen <addr>] [--store <folder>]` hosts the rooms; with a store it keeps
each room, its links and its media on disk, bounded and expired, so they survive a restart
([decision](decisions/2026-11-06-relay-room-store.md)), saving what changed rather than the whole
room ([decision](decisions/2026-12-22-relay-store-log.md)). What waits for each peer is bounded and
paced, quiet peers are pinged, and an operator can limit addresses or ask for a token to open a
room ([decision](decisions/2026-12-22-relay-limits.md)). Nothing in the library crates touches a
socket; the host passes frames. See the [decision](decisions/2026-10-22-crdt-sync.md) for the
entry schema, the protocol and the limits.
A window that shared a project can go back into its room, also after a restart
(`share.resume`, [decision](decisions/2026-12-22-resume-sharing.md)); one that joined can keep a copy
(`file.save_copy`, [decision](decisions/2026-12-22-keep-a-copy.md)). What a newer version wrote is
kept by older ones ([decision](decisions/2026-12-22-shared-document-versions.md)).
Desktop transfers for assets over 16 MiB are paced by the receiver and spooled to temporary
files. Browser peers keep assets within their memory cap. See
[large shared assets](decisions/2026-10-23-large-shared-assets.md).

## Custom endpoints (#960)

A catalog provider can be served from a base URL the person sets (`[providers.base_urls]`).
`providers::base_url::BaseUrl` is the only URL check: HTTPS, or plain HTTP for a local or private
IP literal or `localhost`, with no credentials, query or fragment. Adapters take the checked URL
through `with_base_url` and report it through `Provider::custom_base_url`. `engine::provider_setup`
builds them from settings, and refuses a set but unusable URL instead of falling back to the
default host. `engine::custom_endpoints` holds the list of providers that accept a base URL;
the settings command schema and the browser panel are generated from it. It also holds the
quote pass that keeps a custom endpoint from ever being free, and the quote binding of each
routed adapter's URL. The routing binding captures a digest of the URL when the adapter is built,
and `jobs` settles a job on such a binding at no less than its estimate. A keychain account
whose key is set up for a custom base URL never reaches a provider's own API: other adapters
sharing it are refused (`custom_endpoints::shared_key_conflict`), and `keys.test` sends nothing
for it (`KeyTestHost::providers`). See [the decision](decisions/2026-11-03-custom-base-urls.md).
