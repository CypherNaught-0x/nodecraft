//! The MCP server: NodeCraft's engine commands as Model Context Protocol tools.
//!
//! [`McpServer`] is sans-IO: [`McpServer::handle`] takes one JSON-RPC message and returns the
//! reply, if any. [`serve`] runs it over newline-delimited JSON (the MCP stdio transport).
//!
//! The tools are generic, so they track the command registry without a second implementation:
//! - `command_list`: the commands an agent may run, with their parameter schemas;
//! - `command_run`: runs one command through the same `Session::dispatch` as the UI;
//! - `canvas_inspect`: the project's canvases, one canvas's nodes and edges (paged, size-capped),
//!   or one node in full;
//! - `ids_new`: fresh ids for commands that take caller-supplied ids (`node.add`, `node.create`, edge commands).
//!
//! Every command is classified: [`AGENT_COMMANDS`] may be listed and run, [`HUMAN_ONLY`] never.
//! [`LIVE_ONLY`] agent commands act on the running window's view and run only through it.
//! An unclassified command stays hidden, and a test fails until it is classified.

#[cfg(not(target_arch = "wasm32"))]
pub mod http;
mod overview;

use std::collections::BTreeMap;
use std::io::{BufRead, Write};

use nodecraft_engine::Session;
use nodecraft_graph::Edge;
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId};
use serde_json::{Map, Value, json};

/// Protocol revisions this server speaks, newest first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Longest message accepted, in bytes. The engine takes at most 1 MiB of decoded command
/// parameters; clients may escape non-ASCII text (`\uXXXX`, up to 6 bytes a character), so this
/// leaves room for that while bounding the memory a parse can take.
pub const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Exact encoded JSON cap for a project overview, including its envelope. Node/edge pages
/// retain their rough payload budget. Tool results duplicate JSON as escaped text: this is
/// not a final wire-size cap, and an overview reply can exceed 1 MiB on the wire.
pub const PAGE_BUDGET_BYTES: usize = 512 * 1024;
/// Nodes larger than this are summarised in pages; fetch them one at a time with `node`.
pub const NODE_INLINE_BYTES: usize = 64 * 1024;
/// Most nodes `canvas_inspect` returns per page.
pub const MAX_PAGE: usize = 500;
/// Most ids `ids_new` hands out per call.
pub const MAX_NEW_IDS: usize = 100;

/// The [`AGENT_COMMANDS`] that act on the running window's view (#360): they run only through a
/// live host (`nodecraft --control`, or MCP bridged to it). A headless session lists them as not
/// ready and refuses them, saying where they do run.
pub const LIVE_ONLY: &[&str] = &[
    "canvas.fit_all",
    "canvas.fit_selection",
    "canvas.minimap_toggle",
    "canvas.prompt_overlays_toggle",
    "canvas.pan_to",
    "canvas.search_open",
    "canvas.search_query",
    "canvas.search_next",
    "canvas.search_previous",
    "canvas.search_close",
    "canvas.auto_format",
    "comment.open",
    "canvas.comments_toggle",
    "canvas.tag_filter_open",
    "canvas.tag_filter_close",
    "canvas.tag_filter_set",
    "canvas.tag_filter_next",
    "canvas.tag_filter_previous",
    // The window's interface size (#1107), theme and motion: session-local view state, remembered
    // per installation.
    "view.ui_scale.increase",
    "view.ui_scale.decrease",
    "view.ui_scale.reset",
    "view.ui_scale.set",
    "view.theme.set",
    "view.motion.set",
    "settings.get",
    "settings.set",
];
const NEEDS_LIVE_APP: &str = "needs the running app's canvas: run `nodecraft --control` and connect with `nodecraft-cli mcp --bridge`";
const NEEDS_USAGE_LOG: &str = "needs the running app's usage log: run `nodecraft --control` and connect with `nodecraft-cli mcp --bridge`; standalone `nodecraft-cli mcp` has no usage log";
const USAGE_READ_COMMANDS: &[&str] = &["usage.export_csv", "usage.ownership", "usage.summary", "usage.unsettled", "usage.unresolved"];
const NEEDS_LIVE_RUNS: &str =
    "needs the running app's runs: run `nodecraft --control` and connect with `nodecraft-cli mcp --bridge`; standalone `nodecraft-cli mcp` runs no jobs";
/// The run host's job commands (#167), which only a host that runs jobs can answer.
const RUN_JOB_COMMANDS: &[&str] = &["run.jobs", "run.cancel", "run.cancel_all"];

/// `error`, made actionable when it says the host has no run jobs to show or cancel.
fn no_runs(id: &str, error: Error) -> Error {
    if RUN_JOB_COMMANDS.contains(&id) && error.kind == ErrorKind::Unsupported && error.message == "this host runs no jobs" {
        return Error::new(ErrorKind::Unsupported, format!("{id} {NEEDS_LIVE_RUNS}"));
    }
    error
}

/// Commands an agent may see and run.
pub const AGENT_COMMANDS: &[&str] = &[
    // Only inside the folders the person allowed (#423): `crate::roots`.
    "file.open",
    "file.save",
    "file.save_as",
    "file.cancel",
    // Read-only: whether the project is nearly full.
    "project.storage",
    // Read-only, names no path: how a background save or open the agent asked for went (#367).
    "file.status",
    "node.add",
    "node.create",
    "node.create_connected",
    "node.remove",
    "node.move",
    "node.title",
    "node.param_set",
    "node.params_set_bulk",
    "node.model_preview",
    "node.set_model",
    "node.prompt_assist",
    "edge.connect",
    "edge.disconnect",
    "edge.rewire",
    "edge.reorder",
    "canvas.delete",
    "canvas.paste",
    "edit.undo",
    "edit.redo",
    "canvas.stale",
    "canvas.create",
    "canvas.rename",
    "canvas.duplicate",
    "canvas.remove",
    "sheet.create",
    "sheet.list",
    "sheet.rows",
    "sheet.rows_add",
    "sheet.rows_import",
    "sheet.rows_duplicate",
    "sheet.rows_remove",
    "sheet.row_move",
    "sheet.reference_wire",
    "sheet.reference_unwire",
    "sheet.expand",
    "sheet.place",
    "sheet.rename",
    "technique.draft",
    "technique.check",
    "technique.publish",
    "technique.list",
    "technique.show",
    "technique.remove",
    "technique.place",
    "technique.upgrade",
    "technique.upgrade_all",
    "technique.detach",
    "app.form",
    "app.input_set",
    "library.list",
    // The Library's browsers only read the open project.
    "library.assets",
    "library.history",
    "library.styles",
    // Places library entries as source cards: one ordinary undoable edit.
    "library.attach",
    // My library (#96): listing reads it, including the titles of the person's other projects
    // its entries came from; placing copies its files into this project as one undoable edit.
    // Saving, removing and repairing are a person's (HUMAN_ONLY).
    "library.saved",
    "library.place_saved",
    "library.place",
    // Shipped data adds canvases/assets through the ordinary undoable project mutation path.
    "template.list",
    "template.add",
    "template.refresh",
    "template.retrieve",
    // Explicit bounded template updates and their status (#954); never edit the project.
    "templates.update",
    "templates.status",
    "templates.clear_cache",
    "node.describe",
    "node.options",
    "models.catalog_refresh",
    "models.catalog_status",
    "options.refresh",
    "options.status",
    "comfy.nodes.refresh",
    "comfy.nodes.status",
    "comfy.workflow.import",
    "comfy.workflow.mapping",
    "comfy.workflow.mapping_set",
    "comfy.server.use",
    "provider.key.use",
    // The server's own models (#970): a read, a read-only preview, and two undoable edits; nothing runs.
    "comfy.models.list",
    "comfy.models.preview",
    "comfy.models.use",
    "comfy.models.add",
    "providers.settings_get",
    "app.check_updates",
    "app.update_status",
    // What a bug report needs, with keys, prompts, links and paths left out (rec-6); read-only.
    "app.diagnostics",
    // Where the desktop app's built-in server listens; never its token (#116).
    "automation.mcp_server_status",
    // The window's interface size (#1107), theme and motion: view state of this installation,
    // never the document (LIVE_ONLY: they run only where a window is).
    "view.ui_scale.increase",
    "view.ui_scale.decrease",
    "view.ui_scale.reset",
    "view.ui_scale.set",
    "view.theme.set",
    "view.motion.set",
    // The settings of the Settings panel. The command refuses what only a person sets: money, keys,
    // access, programs and updates (`nodecraft_engine::settings::schema::PERSON_ONLY`).
    "settings.get",
    "settings.set",
    "history.select",
    "history.previous",
    "history.next",
    "history.delete",
    "history.clear",
    "history.extract",
    "history.continue",
    "history.settings",
    "history.compare_settings",
    "history.restore_settings",
    "export.status",
    "canvas.fit_all",
    "canvas.fit_selection",
    "canvas.minimap_toggle",
    "canvas.prompt_overlays_toggle",
    "canvas.pan_to",
    "canvas.search_open",
    "canvas.search_query",
    "canvas.search_next",
    "canvas.search_previous",
    "canvas.search_close",
    "canvas.auto_format",
    "comment.open",
    "canvas.comments_toggle",
    "canvas.tag_filter_open",
    "canvas.tag_filter_close",
    "canvas.tag_filter_set",
    "canvas.tag_filter_next",
    "canvas.tag_filter_previous",
    "tag.put",
    "tag.remove",
    "node.tag_set",
    "field.create",
    "field.update",
    "field.move",
    "field.remove",
    "node.field_set",
    "node.migrate",
    "comment.create",
    "comment.edit",
    "comment.reply",
    "comment.reply_remove",
    "comment.move",
    "comment.resolve",
    "comment.remove",
    "keys.status",
    "run.quote",
    // Quotes of the whole canvas (#965): read-only, started through run.start.
    "run.changed",
    "run.workflow",
    "run.from_here",
    // Free, and refused by a host that can't ask (the CLI's).
    "run.estimate",
    "run.start",
    "run.held",
    "run.held_retry",
    "run.held_place",
    "run.held_place_all",
    // Seeing and stopping jobs never spends money (#167): an agent that can start a paid run can
    // stop it. A cancel is no refund, and run.jobs says when a job may still be billed.
    "run.jobs",
    "run.cancel",
    "run.cancel_all",
    "share.links",
    "share.link_revoke",
    "share.stop",
    "share.status",
    "usage.export_csv",
    "perf.start",
    "perf.stop",
    "perf.clear",
    "perf.report",
    "usage.ownership",
    "usage.summary",
    "usage.unsettled",
    "usage.unresolved",
    "run.reuse",
    "node.cache_set",
    "node.variations_set",
    // A switch on the card and nothing else; it only ever takes work out of a run, and what putting a
    // card back costs is quoted like any run.
    "node.bypass_set",
    "canvas.set_variation_cards",
    // How tall a canvas's cards may be: one undoable edit that moves nothing.
    "canvas.set_card_layout",
    // Refills a Folder card with files already in the project; one undoable edit.
    "folder.fill",
    "node.shader_set",
    "shader.write",
    "shader.apply",
    // Placing and updating from the shader library edit the document (undoable); saving and
    // removing change the shared library, so only a person does.
    "shader.place",
    "shader.update",
    "library.shaders",
    // Masks only add and wire cards; the edit card runs (and is quoted) through run.start.
    "node.mask_set",
    "mask.create",
    "mask.margins_set",
    "mask.edit",
    // The image tools list is read-only; a tool only adds and wires a card, which runs (and is
    // quoted) through run.start.
    "image.tools",
    "image.tool",
    // So do a smaller photo and a converted video; using a profile is one undoable edit.
    "image.use_profile",
    "image.reduce",
    "video.convert",
    // Keeping or fitting strokes is one undoable edit; the status is read-only.
    "mask.refit",
    "mask.status",
    // A 3D capture only adds and wires a card; the card runs through run.start.
    "mesh.capture",
    "mesh.view_set",
    // A page range is an ordinary, undoable parameter edit.
    "document.use_pages",
    // Project-owned media only; bounded extractions publish one undoable changeset, no dialog.
    "document.extract_page",
    "document.extract_text",
    // Layers only change the node's stored layers; nothing runs.
    "layers.list",
    "node.layers_set",
    "layers.add",
    "layers.update",
    "layers.remove",
    "layers.reorder",
    "layers.align",
    "layers.font_add",
    "layers.font_remove",
    // Decks only change the card's stored slides; nothing runs.
    "deck.create",
    "deck.list",
    "deck.set",
    "deck.slide_add",
    "deck.slide_update",
    "deck.slide_remove",
    "deck.slide_move",
    "deck.layer_update",
    "deck.font_add",
    "deck.font_remove",
    // Clips only change the node's stored clips; the render runs (and is quoted) through run.start.
    "timeline.list",
    "timeline.interchange",
    "node.timeline_set",
    "timeline.update",
    "timeline.move",
    "timeline.split",
    "timeline.remove",
    "timeline.track_add",
    "timeline.track_remove",
    "timeline.caption_add",
    "timeline.caption_update",
    "timeline.caption_remove",
    "timeline.font_add",
    "timeline.font_remove",
    // Elements only add and wire cards; the sheet card runs (and is quoted) through run.start.
    "element.create",
    "element.sheet",
    "element.list",
    "element.place",
    "element.update",
    "library.elements",
    // Styles only list, add and wire cards; styled generation runs (and is quoted) through run.start.
    "style.list",
    "style.use",
    "style.card",
    "plugins.list",
    // What a package asks for: read-only, so an agent can explain a grant before a person gives it.
    "plugins.rights",
    // Retained result reads/acknowledgements never read files or change installed packages.
    "plugins.result",
    "plugins.forget",
    // Skills are guidance text: reading runs nothing, and edits are versioned (a project's undoable).
    "skill.list",
    "skill.read",
    "skill.create",
    "skill.edit",
    "skill.delete",
    "skill.export",
    // Named versions (rec-14): keeping, renaming and restoring one are undoable edits, and a restore
    // keeps the project as it was first. Opening and deleting one are `HUMAN_ONLY`.
    "version.list",
    "version.save",
    "version.compare",
    "version.restore",
    "version.rename",
    // What the project's file held before each save (documents-i1). Opening or deleting it is `HUMAN_ONLY`.
    "file.versions",
    "recovery.list",
    // A local export preview resolves names from the document and writes nothing (#98). Running an
    // export is `HUMAN_ONLY`: writing files into a folder is a person's decision.
    "export.local_plan",
    "export.results_plan",
    // An Export to folder card's preview (#746): the same read-only plan, from the card.
    "export.node_plan",
    // The same previews for one ZIP (#1224), which need no folder.
    "export.results_zip_plan",
    "export.node_zip_plan",
    // What an export would store with an image, and what an image already says about itself.
    "export.recipe_preview",
    "recipe.read",
    // Adds unrun cards as one undo step, checked like any card; running them is quoted.
    "recipe.rebuild",
];
/// Commands only a person (or the host itself) may run: `keys.set` takes a secret, which must not
/// pass through an agent's context, and `keys.remove` deletes a key with no undo. (The file
/// commands are agent commands, admitted only inside the folders the person allowed: see
/// [`crate::roots`].) `run.record` writes the results of a run the host executed: an agent must not
/// fabricate them. `usage.reconcile_ownership` records a person's judgement about historical
/// charges against their own provider records (#325), and `usage.resolve_charge` what those records
/// show a reconciled charge cost (#332), and `usage.resolve_unresolved` what they show an ordinary
/// unresolved charge cost, or that it was never billed (#298). `plugins.*` changes read package files and
/// decide what extends the app (#172): a person's decision, like installing software.
pub const HUMAN_ONLY: &[&str] = &[
    // It opens a window of the system's file manager (rec-6).
    "app.open_log_folder",
    // It drops undo steps, which are the person's way back from what an agent did.
    "project.remove_unused_media",
    // A version is the person's way back from what an agent did, and opening one closes the project
    // they have open.
    "version.delete",
    "version.open",
    "file.restore_version",
    "file.forget_versions",
    "recovery.open_copy",
    "recovery.delete",
    // It closes the project the person has open, for one no file holds yet. An agent that needs a
    // project of its own runs in a session of its own (`nodecraft-cli mcp`).
    "file.new",
    // Moving OS focus belongs to the person; the narrow desktop owner channel uses dispatch.
    "file.focus_owner",
    // The library is shared by every project and outside undo, so only a person changes it.
    "library.add",
    "library.remove",
    "element.save",
    "library.remove_element",
    // What leaves a project for My library, and what is deleted from it, is the person's (#96).
    "library.save_assets",
    "library.unsave_assets",
    "library.repair_saved",
    "library.rename_element",
    "library.share_element",
    // Writing or reading a bundle file on this machine is the person's call (#765).
    "library.export_element",
    "library.import_element",
    "shader.save",
    "library.remove_shader",
    // What untrusted skill text comes in, and which skills are offered to the agent, is the
    // person's call (#168).
    "skill.import",
    "skill.enable",
    "plugins.import",
    "plugins.update",
    "plugins.reload",
    "plugins.enable",
    "plugins.disable",
    "plugins.rollback",
    "plugins.uninstall",
    // Letting a package run, or stopping it, is the person's yes or no (#173).
    "plugins.grant",
    "plugins.revoke",
    "plugins.prune",
    // Opening the app to local MCP clients, or closing it to them, is the person's call (#116).
    "automation.mcp_server_set",
    // Replacing the app and restarting it stays the person's choice (#540).
    "app.install_update",
    "app.restart_to_update",
    // Whether this installation hears of fixes at all is a setting the person keeps.
    "app.update_checks_on",
    "app.update_checks_off",
    // Opening something over the person's work is theirs to do.
    "view.palette",
    "view.shortcuts",
    "view.project_menu",
    "view.sheets",
    "view.techniques",
    "view.elements",
    "view.app",
    "view.queue",
    "view.share",
    "view.budgets",
    "view.spending",
    "view.versions",
    "view.details",
    "view.viewer",
    "view.api_keys",
    "view.comfyui",
    "view.providers",
    "view.automation",
    "view.settings",
    "view.plugins",
    "view.agent",
    "keys.set",
    "keys.remove",
    // Human-only like keys.set/remove (#237): in the app it answers {pending: id} and no command
    // reads the verdict back, and each test sends the person's key out and holds the one keychain
    // thread for up to 25 s, so an agent could stall the person's own key operations.
    "keys.test",
    // Redirecting provider requests and their credentials is the person's choice (#721).
    "providers.settings_set",
    // Writing files on this machine is the person's call, as saving the project is (#557).
    "history.export",
    "export.cancel",
    "timeline.export_interchange",
    // What lands on the person's clipboard is what they paste next: theirs to put there (#831).
    "history.copy",
    "deck.export",
    "file.save_copy",
    // A backup takes everything the person has out of the app, or puts it in, and needs a passphrase
    // no agent should be told (rec-14).
    "backup.create",
    "backup.inspect",
    "backup.restore",
    "deck.export_images",
    // Writing result files into a folder is a person's decision, for the same reason `file.save`
    // is: the destination is outside the project and outside undo (#98).
    "export.local_run",
    "export.results_start",
    // Performing an Export to folder card writes files, exactly as export.local_run does (#746).
    "export.node_run",
    // One ZIP of the same files, at a path outside the project (#1224).
    "export.results_zip",
    "export.node_zip",
    "run.record",
    "usage.reconcile_ownership",
    "usage.resolve_charge",
    // Only a person who checked their provider's records may settle or release it (#298).
    "usage.resolve_unresolved",
    // Letting a paid result go can't be undone (#369).
    "run.held_discard",
    // A share link lets someone into the project: whom is the person's call (#121).
    "share.link_create",
    "share.link_update",
    // Sharing a private canvas gives it to everyone in the room, and no undo takes it back (#121).
    "canvas.set_private",
    // Sharing the project, or opening someone else's, is the person's call (#698).
    "share.start",
    "share.resume",
    "share.join",
    // What the person is called to the others is theirs to say.
    "share.set_name",
    // Compose opens an empty draft in the person's window and takes their keyboard focus for
    // them to type into; an agent writes a discussion with `comment.create` instead (#360).
    "comment.compose",
];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Where fresh ids come from (randomness belongs to the host platform).
pub type IdSource = Box<dyn FnMut() -> [u8; 16]>;

/// One MCP connection: over its own engine session, or bridged to a running app.
pub struct McpServer {
    backend: Backend,
    new_id: IdSource,
}

enum Backend {
    /// A headless session of its own.
    Local(Box<dyn crate::commands::CommandHost>),
    /// The running app's session, through its control channel (`nodecraft --control`) or, for
    /// the app's own server, straight to its UI thread.
    #[cfg(not(target_arch = "wasm32"))]
    Bridge(crate::control::Bridge),
}

/// Whether automation may see and run the command `id`.
pub fn visible(id: &str) -> bool {
    AGENT_COMMANDS.contains(&id)
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message.into()}})
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// A tool result: the JSON as structured content, and as text for clients that only read text.
fn tool_ok(value: Value) -> Value {
    let text = value.to_string();
    let structured = if value.is_object() { value } else { json!({"result": value}) };
    json!({"content": [{"type": "text", "text": text}], "structuredContent": structured, "isError": false})
}

/// A tool that ran and failed: reported to the model (which can correct itself), not as a
/// protocol error.
fn tool_err(e: &Error) -> Value {
    let kind = serde_json::to_value(e.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| format!("{:?}", e.kind));
    json!({"content": [{"type": "text", "text": format!("{kind}: {}", e.message)}], "isError": true})
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn internal() -> Error {
    Error::new(ErrorKind::Internal, "the canvas can't be serialised")
}

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

pub(crate) fn tools() -> Value {
    json!([
        {
            "name": "command_list",
            "title": "List commands",
            "description": "Lists the NodeCraft commands you can run with command_run: id, label and parameter schema. Commands without parameters also say whether they can run right now (for example edit.undo when there is nothing to undo). Filter with `query` (matches id or label).",
            "inputSchema": object_schema(json!({"query": {"type": "string", "maxLength": 200}}), &[]),
            "annotations": {"readOnlyHint": true, "openWorldHint": false}
        },
        {
            "name": "command_run",
            "title": "Run a command",
            "description": "Runs one NodeCraft command, exactly as the app's UI would. `params` must match the command's schema from command_list. Document edits can be undone with edit.undo.",
            "inputSchema": object_schema(json!({"id": {"type": "string", "maxLength": 128}, "params": {"type": "object"}}), &["id"]),
            "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}
        },
        {
            "name": "canvas_inspect",
            "title": "Inspect the project",
            "description": "Without `canvas`: the project and a page of canvas summaries sorted by id, using `offset` and `limit`; includes `total`, `next_offset` and `revision`. Compare revisions and restart paging after edits. Overview structured JSON is at most 512 KiB; escaped text duplication adds wire bytes. With `canvas`: a page of that canvas's nodes (sorted by id, from `offset`, at most `limit`, and cut short to keep the reply small; continue from `next_offset`) with the edges into them. Nodes too large for a page are summarised; read one in full with `canvas` and `node`.",
            "inputSchema": object_schema(json!({
                "canvas": {"type": "string", "description": "Canvas id (UUID)"},
                "node": {"type": "string", "description": "Node id (UUID): return just this node, in full, with its edges paged by `edge_offset`"},
                "edge_offset": {"type": "integer", "minimum": 0},
                "offset": {"type": "integer", "minimum": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_PAGE}
            }), &[]),
            "annotations": {"readOnlyHint": true, "openWorldHint": false}
        },
        {
            "name": "ids_new",
            "title": "New ids",
            "description": "Fresh unique ids (UUIDs) for commands that take a caller-chosen id, such as node.add, node.create or edge.connect.",
            "inputSchema": object_schema(json!({"count": {"type": "integer", "minimum": 1, "maximum": MAX_NEW_IDS}}), &[]),
            "annotations": {"readOnlyHint": true, "openWorldHint": false}
        }
    ])
}

/// Bytes of `value` as JSON, counted without building the text.
fn json_len(value: &impl serde::Serialize) -> Result<usize, Error> {
    struct Count(usize);
    impl Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(buf.len());
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).map_err(|_| internal())?;
    Ok(count.0)
}

/// As many of `edges`, from `offset`, as fit in `budget` bytes (at least one), and where to
/// continue.
fn edge_page<'a>(edges: &[&'a Edge], offset: usize, budget: usize) -> Result<(Vec<&'a Edge>, Option<usize>), Error> {
    let mut page = Vec::new();
    let mut used = 0usize;
    for e in edges.iter().skip(offset) {
        let n = json_len(e)?;
        if !page.is_empty() && used.saturating_add(n) > budget {
            break;
        }
        used = used.saturating_add(n);
        page.push(*e);
    }
    let next = offset.saturating_add(page.len());
    Ok((page, (next < edges.len()).then_some(next)))
}

pub(crate) fn command_list<H: crate::commands::CommandHost + ?Sized>(host: &mut H, args: &Map<String, Value>) -> Result<Value, Error> {
    let query = args.get("query").and_then(Value::as_str).unwrap_or_default().to_lowercase();
    let specs: Vec<_> = host
        .session()
        .registry()
        .specs()
        .filter(|s| visible(s.id))
        .filter(|s| query.is_empty() || s.id.contains(&query) || s.label.to_lowercase().contains(&query))
        .copied()
        .collect();
    // Release the registry borrow before a live host refreshes its scoped capability.
    let commands: Vec<Value> = specs
        .into_iter()
        .map(|s| {
            let schema = (s.input_schema)();
            let takes_params = schema.get("required").and_then(Value::as_array).is_some_and(|r| !r.is_empty());
            let mut entry = json!({"id": s.id, "label": s.label, "params_schema": schema, "params_doc": s.params_doc});
            // Whether a command can run depends on its params; only parameterless ones are
            // checked here, so `ready` always means the same thing.
            if LIVE_ONLY.contains(&s.id) && !host.live() {
                entry["ready"] = json!(false);
                entry["not_ready_because"] = json!(NEEDS_LIVE_APP);
            } else if !takes_params {
                let enabled = crate::roots::admit(host, s.id, json!({})).and_then(|params| host.enabled(s.id, &params));
                entry["ready"] = json!(enabled.is_ok());
                if let Err(e) = enabled {
                    // These readers need a real host log. Never substitute an empty log for
                    // monetary evidence; explain how to connect to the app that owns it.
                    entry["not_ready_because"] =
                        if USAGE_READ_COMMANDS.contains(&s.id) && e.kind == ErrorKind::Unsupported && e.message == "required host capability is unavailable" {
                            json!(NEEDS_USAGE_LOG)
                        } else if RUN_JOB_COMMANDS.contains(&s.id) && e.kind == ErrorKind::Unsupported && e.message == "this host runs no jobs" {
                            json!(NEEDS_LIVE_RUNS)
                        } else {
                            json!(e.message)
                        };
                }
            }
            entry
        })
        .collect();
    Ok(json!({"commands": commands}))
}

pub(crate) fn command_run<H: crate::commands::CommandHost + ?Sized>(host: &mut H, args: Map<String, Value>) -> Result<Value, Error> {
    let (id, params) = admitted(host, args)?;
    let result = host.dispatch(&id, &params).map_err(|e| no_runs(&id, e))?;
    Ok(json!({"result": result, "revision": host.session().revision()}))
}

/// The command and params `command_run` was asked for, once automation may run that command.
pub(crate) fn admitted<H: crate::commands::CommandHost + ?Sized>(host: &H, mut args: Map<String, Value>) -> Result<(String, Value), Error> {
    let id = match args.remove("id") {
        Some(Value::String(id)) => id,
        _ => return Err(invalid("command_run needs the command `id`")),
    };
    host.session().registry().get(&id)?;
    if !visible(&id) {
        let why = if HUMAN_ONLY.contains(&id.as_str()) { "can only be run by a person in the app" } else { "isn't available to automation yet" };
        return Err(Error::new(ErrorKind::Unsupported, format!("{id} {why}")));
    }
    if LIVE_ONLY.contains(&id.as_str()) && !host.live() {
        return Err(Error::new(ErrorKind::Unsupported, format!("{id} {NEEDS_LIVE_APP}")));
    }
    let params = args.remove("params").unwrap_or(Value::Object(Map::new()));
    let params = crate::roots::admit(host, &id, params)?;
    Ok((id, params))
}

/// `count` fresh version-4 UUIDs from `new_id`.
pub(crate) fn ids_new(new_id: &mut dyn FnMut() -> [u8; 16], args: &Map<String, Value>) -> Result<Value, Error> {
    let count = match args.get("count") {
        None => 1,
        Some(v) => v.as_u64().filter(|n| (1..=MAX_NEW_IDS as u64).contains(n)).ok_or_else(|| invalid(format!("`count` must be 1–{MAX_NEW_IDS}")))?,
    };
    let ids: Vec<String> = (0..count).map(|_| NodeId::from_bytes(uuid_v4(new_id())).to_string()).collect();
    Ok(json!({"ids": ids}))
}

pub(crate) fn canvas_inspect(session: &Session, args: &Map<String, Value>) -> Result<Value, Error> {
    let project = session.document();
    let number = |key: &str, default: usize| -> Result<usize, Error> {
        match args.get(key) {
            None => Ok(default),
            Some(v) => v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| invalid(format!("`{key}` must be a non-negative integer"))),
        }
    };
    let Some(canvas) = args.get("canvas") else {
        if args.contains_key("node") {
            return Err(invalid("`node` needs its `canvas`"));
        }
        if args.contains_key("edge_offset") {
            return Err(invalid("`edge_offset` needs `canvas` and `node`"));
        }
        let offset = number("offset", 0)?;
        let limit = number("limit", 100)?;
        if !(1..=MAX_PAGE).contains(&limit) {
            return Err(invalid(format!("`limit` must be 1–{MAX_PAGE}")));
        }
        return overview::page(project, offset, limit, session.revision(), PAGE_BUDGET_BYTES);
    };
    let id: CanvasId = canvas.as_str().ok_or_else(|| invalid("`canvas` must be a canvas id string"))?.parse()?;
    let canvas = project.canvases().get(&id).ok_or_else(|| Error::new(ErrorKind::NotFound, "no canvas with that id"))?;
    let revision = session.revision();
    if let Some(node) = args.get("node") {
        let node: NodeId = node.as_str().ok_or_else(|| invalid("`node` must be a node id string"))?.parse()?;
        let node = canvas.nodes().get(&node).ok_or_else(|| Error::new(ErrorKind::NotFound, "no node with that id on this canvas"))?;
        // The node in full (the graph caps it at 8 MiB); its edges in pages, by edge id.
        let touching: Vec<&Edge> = canvas.edges().values().filter(|e| e.to.node == node.id || e.from.node == node.id).collect();
        let (edges, next) = edge_page(&touching, number("edge_offset", 0)?, PAGE_BUDGET_BYTES)?;
        return Ok(json!({"node": node, "edges": edges, "edges_total": touching.len(), "next_edge_offset": next, "revision": revision}));
    }
    let offset = number("offset", 0)?;
    let limit = number("limit", 100)?.clamp(1, MAX_PAGE);
    // Each edge is listed with the node it enters, so paging lists every edge once.
    let mut incoming: BTreeMap<NodeId, Vec<&Edge>> = BTreeMap::new();
    for e in canvas.edges().values() {
        incoming.entry(e.to.node).or_default().push(e);
    }
    let mut nodes = Vec::new();
    let mut edges: Vec<&Edge> = Vec::new();
    let mut used = 0usize;
    let mut edges_truncated = false;
    let mut taken = 0usize;
    let mut truncated_at: Option<NodeId> = None;
    for node in canvas.nodes().values().skip(offset).take(limit) {
        let entry = if json_len(node)? > NODE_INLINE_BYTES {
            json!({"id": node.id, "kind": node.kind, "title": node.title, "pos": node.pos, "params": node.params.keys().collect::<Vec<_>>(), "history": node.history.len(), "summarised": "too large for a page; read it with `node`"})
        } else {
            serde_json::to_value(node).map_err(|_| internal())?
        };
        let into = incoming.get(&node.id).map(Vec::as_slice).unwrap_or_default();
        let cost = json_len(&entry)?.saturating_add(json_len(&into)?);
        if taken > 0 && used.saturating_add(cost) > PAGE_BUDGET_BYTES {
            break;
        }
        used = used.saturating_add(json_len(&entry)?);
        nodes.push(entry);
        // A first node with more incoming edges than a page holds gets as many as fit; the
        // rest are read with `node`.
        for e in into {
            let n = json_len(e)?;
            if used.saturating_add(n) > PAGE_BUDGET_BYTES {
                edges_truncated = true;
                truncated_at = Some(node.id);
                break;
            }
            used = used.saturating_add(n);
            edges.push(e);
        }
        taken = taken.saturating_add(1);
    }
    let next = offset.saturating_add(taken);
    let more = next < canvas.nodes().len();
    Ok(json!({
        "canvas": {"id": canvas.id(), "title": canvas.title(), "nodes_total": canvas.nodes().len(), "edges_total": canvas.edges().len()},
        "nodes": nodes,
        "edges": serde_json::to_value(&edges).map_err(|_| internal())?,
        "edges_truncated": edges_truncated,
        "edges_continue": truncated_at.map(|n| json!({"node": n, "hint": "read all of this node's edges with canvas_inspect `node` (paged by `edge_offset`)"})),
        "next_offset": more.then_some(next),
        "revision": revision,
    }))
}

impl McpServer {
    pub fn new(session: Session, new_id: IdSource) -> Self {
        Self::with_host(session, new_id)
    }

    /// A local frontend that supplies scoped capabilities while retaining engine dispatch.
    pub fn with_host(host: impl crate::commands::CommandHost + 'static, new_id: IdSource) -> Self {
        Self { backend: Backend::Local(Box::new(host)), new_id }
    }

    /// A server that works on the running app (`nodecraft --control`) through `client`: the
    /// agent edits the canvas the user sees, and can take screenshots of it.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn bridge(client: crate::control::Client, new_id: IdSource) -> Self {
        Self { backend: Backend::Bridge(crate::control::Bridge::Remote(client)), new_id }
    }

    /// The app's own server (Settings › Automation, #116): the same tools as [`Self::bridge`],
    /// answered on the app's UI thread through `client` instead of a control connection.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn in_app(client: crate::control::LocalClient, new_id: IdSource) -> Self {
        Self { backend: Backend::Bridge(crate::control::Bridge::Local(client)), new_id }
    }

    /// The local session (`None` when bridged to the app).
    pub fn session(&self) -> Option<&Session> {
        match &self.backend {
            Backend::Local(host) => Some(host.session()),
            #[cfg(not(target_arch = "wasm32"))]
            Backend::Bridge(_) => None,
        }
    }

    fn bridged(&self) -> bool {
        !matches!(self.backend, Backend::Local(_))
    }

    /// Handles one message (a JSON-RPC request or notification) and returns the reply to send,
    /// or `None` for notifications and replies.
    pub fn handle(&mut self, message: &str) -> Option<String> {
        if message.len() > MAX_MESSAGE_BYTES {
            return Some(rpc_error(Value::Null, INVALID_REQUEST, format!("message is larger than {MAX_MESSAGE_BYTES} bytes")).to_string());
        }
        let parsed: Value = match serde_json::from_str(message) {
            Ok(v) => v,
            Err(_) => return Some(rpc_error(Value::Null, PARSE_ERROR, "not valid JSON").to_string()),
        };
        self.handle_message(parsed).map(|v| v.to_string())
    }

    /// [`Self::handle`] for a message already parsed (the HTTP transport parses it to route it).
    pub fn handle_message(&mut self, message: Value) -> Option<Value> {
        let Value::Object(mut obj) = message else {
            // JSON-RPC batches were removed from MCP in 2025-06-18.
            return Some(rpc_error(Value::Null, INVALID_REQUEST, "expected a single JSON-RPC message object"));
        };
        let id = obj.remove("id");
        let is_reply = obj.contains_key("result") || obj.contains_key("error");
        let method = match obj.remove("method") {
            Some(Value::String(m)) => m,
            // A response to a request we never sent: nothing to do.
            _ if is_reply => return None,
            _ => return id.map(|id| rpc_error(id, INVALID_REQUEST, "missing method")),
        };
        // Notifications (`notifications/initialized`, `notifications/cancelled`, …) get no reply.
        let id = id?;
        if !(id.is_string() || id.is_i64() || id.is_u64()) {
            return Some(rpc_error(Value::Null, INVALID_REQUEST, "the request id must be a string or an integer"));
        }
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(rpc_error(id, INVALID_REQUEST, "expected \"jsonrpc\": \"2.0\""));
        }
        let params = obj.remove("params").unwrap_or(Value::Object(Map::new()));
        let reply = match method.as_str() {
            "initialize" => Ok(self.initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": self.tools()})),
            "tools/call" => self.call(params),
            other => Err((METHOD_NOT_FOUND, format!("unknown method {}", other.chars().take(64).collect::<String>()))),
        };
        Some(match reply {
            Ok(result) => rpc_result(id, result),
            Err((code, message)) => rpc_error(id, code, message),
        })
    }

    fn initialize(&mut self, params: &Value) -> Value {
        let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
        let version = PROTOCOL_VERSIONS.iter().find(|v| **v == asked).or(PROTOCOL_VERSIONS.first()).copied().unwrap_or_default();
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "nodecraft", "title": nodecraft_engine::build_info::APP_NAME, "version": env!("CARGO_PKG_VERSION")},
            "instructions": "NodeCraft is a node canvas for generative media. Call command_list to see what you can do, canvas_inspect to read the project, ids_new for new node ids, and command_run to change things (edits can be undone with edit.undo)."
        })
    }

    fn call(&mut self, params: Value) -> Result<Value, (i64, String)> {
        let Value::Object(mut params) = params else { return Err((INVALID_PARAMS, "tools/call params must be an object".into())) };
        let name = match params.remove("name") {
            Some(Value::String(n)) => n,
            _ => return Err((INVALID_PARAMS, "tools/call needs a tool name".into())),
        };
        let args = match params.remove("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(args)) => args,
            Some(_) => return Err((INVALID_PARAMS, "tool arguments must be an object".into())),
        };
        let unknown = || Err((INVALID_PARAMS, format!("unknown tool {}", name.chars().take(64).collect::<String>())));
        let result = match (&mut self.backend, name.as_str()) {
            (_, "ids_new") => ids_new(&mut self.new_id, &args),
            (Backend::Local(session), "command_list") => command_list(&mut **session, &args),
            (Backend::Local(session), "command_run") => command_run(&mut **session, args),
            (Backend::Local(host), "canvas_inspect") => canvas_inspect(host.session(), &args),
            #[cfg(not(target_arch = "wasm32"))]
            (Backend::Bridge(client), tool @ ("command_list" | "command_run" | "canvas_inspect")) => {
                let method = match tool {
                    "command_list" => "commands.list",
                    "command_run" => "command.run",
                    _ => "canvas.inspect",
                };
                client.call(method, args)
            }
            #[cfg(not(target_arch = "wasm32"))]
            (Backend::Bridge(client), "screenshot") => {
                let image = client.call("screenshot", Map::new()).and_then(|mut shot| {
                    let shot = shot.as_object_mut().ok_or_else(internal)?;
                    // Moved, not cloned: a screenshot can be tens of megabytes.
                    match (shot.remove("data"), shot.remove("mime")) {
                        (Some(Value::String(data)), Some(Value::String(mime))) => Ok((data, mime)),
                        _ => Err(Error::new(ErrorKind::Internal, "the app sent a screenshot without image data")),
                    }
                });
                return Ok(match image {
                    Ok((data, mime)) => json!({"content": [{"type": "image", "data": data, "mimeType": mime}], "isError": false}),
                    Err(e) => tool_err(&e),
                });
            }
            _ => return unknown(),
        };
        Ok(match result {
            Ok(v) => tool_ok(v),
            Err(e) => tool_err(&e),
        })
    }

    fn tools(&self) -> Value {
        let mut list = tools();
        if self.bridged()
            && let Some(items) = list.as_array_mut()
        {
            items.push(json!({
                "name": "screenshot",
                "title": "Screenshot the app",
                "description": "A PNG of the NodeCraft window as the user sees it right now.",
                "inputSchema": object_schema(json!({}), &[]),
                "annotations": {"readOnlyHint": true, "openWorldHint": false}
            }));
        }
        list
    }
}

/// Fresh ids from the operating system's random source, for native hosts. Should that source
/// fail, ids come from the standard library's per-process random hasher keys and a counter.
#[cfg(not(target_arch = "wasm32"))]
pub fn os_ids() -> IdSource {
    use std::hash::{BuildHasher, RandomState};
    let state = RandomState::new();
    let mut counter = 0u64;
    Box::new(move || {
        let mut bytes = [0u8; 16];
        if getrandom::fill(&mut bytes).is_err() {
            counter = counter.wrapping_add(1);
            let (a, b) = (state.hash_one((counter, 0u8)), state.hash_one((counter, 1u8)));
            let (lo, hi) = bytes.split_at_mut(8);
            lo.copy_from_slice(&a.to_le_bytes());
            hi.copy_from_slice(&b.to_le_bytes());
        }
        bytes
    })
}

/// Marks random bytes as a version-4 UUID.
fn uuid_v4(mut b: [u8; 16]) -> [u8; 16] {
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    b
}

/// Why [`serve`] stopped.
#[derive(Debug)]
pub enum ServeEnd {
    /// The client closed the input.
    Closed,
    Io(std::io::Error),
}

/// Serves MCP over newline-delimited JSON until the input ends: the stdio transport. Messages are
/// handled one at a time, in order. A line longer than [`MAX_MESSAGE_BYTES`] is skipped with an
/// error reply instead of being buffered.
pub fn serve(server: &mut McpServer, input: &mut dyn BufRead, output: &mut dyn Write) -> ServeEnd {
    let mut line = Vec::new();
    loop {
        line.clear();
        let reply = match read_line(input, &mut line) {
            Ok(Line::Eof) => return ServeEnd::Closed,
            Ok(Line::TooLong) => Some(rpc_error(Value::Null, INVALID_REQUEST, format!("message is larger than {MAX_MESSAGE_BYTES} bytes")).to_string()),
            Ok(Line::Read) => match std::str::from_utf8(&line) {
                Ok(text) if text.trim().is_empty() => None,
                Ok(text) => server.handle(text.trim()),
                Err(_) => Some(rpc_error(Value::Null, PARSE_ERROR, "the message isn't valid UTF-8").to_string()),
            },
            Err(e) => return ServeEnd::Io(e),
        };
        if let Some(reply) = reply
            && let Err(e) = writeln!(output, "{reply}").and_then(|()| output.flush())
        {
            return ServeEnd::Io(e);
        }
    }
}

pub(crate) enum Line {
    Read,
    TooLong,
    Eof,
}

/// Reads one line into `buf`, keeping at most [`MAX_MESSAGE_BYTES`]; the rest of a longer line
/// is read and dropped.
pub(crate) fn read_line(input: &mut dyn BufRead, buf: &mut Vec<u8>) -> std::io::Result<Line> {
    read_line_capped(input, buf, MAX_MESSAGE_BYTES)
}

/// [`read_line`] with a different cap (the bridge reads screenshot replies).
pub(crate) fn read_line_capped(input: &mut dyn BufRead, buf: &mut Vec<u8>, cap: usize) -> std::io::Result<Line> {
    let mut too_long = false;
    let mut any = false;
    loop {
        let chunk = match input.fill_buf() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(if !any {
                Line::Eof
            } else if too_long {
                Line::TooLong
            } else {
                Line::Read
            });
        }
        any = true;
        let (take, done) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (i, true),
            None => (chunk.len(), false),
        };
        if !too_long {
            let room = cap.saturating_sub(buf.len());
            match chunk.get(..take) {
                Some(part) if part.len() <= room => buf.extend_from_slice(part),
                _ => {
                    too_long = true;
                    buf.clear();
                }
            }
        }
        input.consume(if done { take.saturating_add(1) } else { take });
        if done {
            return Ok(if too_long { Line::TooLong } else { Line::Read });
        }
    }
}
