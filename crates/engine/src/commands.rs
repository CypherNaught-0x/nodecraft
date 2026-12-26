//! Shared command contract. Handlers inspect immutable state and return changesets; only
//! `Session` commits them, records undo and publishes events. Handlers must not perform I/O.

use std::{
    any::{Any, TypeId},
    collections::{BTreeMap, HashMap},
};

use nodecraft_graph::{Changeset, Project};
use nodecraft_types::{CanvasId, Error, ErrorKind, ProjectId};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Host-owned immutable snapshots/capabilities. No settings persistence or job queue is implied.
/// Inject resources when constructing a session; handlers return effects rather than mutating them.
#[derive(Default)]
pub struct Resources {
    values: HashMap<TypeId, Box<dyn Any>>,
}
impl Resources {
    pub fn insert<T: Any>(&mut self, value: T) {
        self.values.insert(TypeId::of::<T>(), Box::new(value));
    }
    pub fn swap<T: Any>(&mut self, value: Option<T>) -> Option<T> {
        let old = match value {
            Some(value) => self.values.insert(TypeId::of::<T>(), Box::new(value)),
            None => self.values.remove(&TypeId::of::<T>()),
        };
        old.and_then(|value| value.downcast::<T>().ok()).map(|value| *value)
    }
    pub fn get<T: Any>(&self) -> Option<&T> {
        self.values.get(&TypeId::of::<T>()).and_then(|value| value.downcast_ref())
    }
    pub fn require<T: Any>(&self) -> Result<&T, Error> {
        self.get().ok_or_else(|| Error::new(ErrorKind::Unsupported, "required host capability is unavailable"))
    }
}

type RunHandler = Box<dyn FnMut(crate::run_cmds::PreparedRun) -> Result<Value, Error>>;

/// What still needs a canvas of a project, if anything.
type CanvasCheck = Box<dyn Fn(ProjectId, CanvasId) -> Option<CanvasUse>>;

/// What the run host still has to put on a canvas, so that taking the canvas away would lose it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasUse {
    /// A run is going there, or was accepted and starts with the host's next frame.
    Running,
    /// A job from an earlier session is still followed there, or waits for its provider.
    Followed,
    /// Results that couldn't go on their cards wait there for a decision (`run.held`).
    Held,
}

type ServiceHandler = Box<dyn FnMut(&Value) -> Result<Value, Error>>;
/// Puts what `history.copy` read on the OS clipboard.
type ClipboardHandler = Box<dyn FnMut(crate::copy_cmds::Clip) -> Result<(), Error>>;

/// Host services run only after a handler returns a Service effect. The session guards and
/// bounds requests/results and invokes at most once without automatic retries. External effects
/// may already be committed on an error, invalid response or panic: hosts own atomicity,
/// idempotency and reconciliation. Only document/history preservation is the session's guarantee.
#[derive(Default)]
pub struct Services {
    run_host: Option<RunHandler>,
    /// Whether the run host has no accepted run waiting to start; a host without it never holds one.
    run_host_idle: Option<Box<dyn Fn() -> bool>>,
    /// How many media files the accepted runs may still bring.
    run_host_media: Option<Box<dyn Fn() -> u64>>,
    /// Whether a run is waiting or going, or a restored job is followed.
    run_host_busy: Option<Box<dyn Fn() -> bool>>,
    /// What a run or a held result still has to do with a project's canvas.
    run_host_canvas: Option<CanvasCheck>,
    handlers: BTreeMap<&'static str, ServiceHandler>,
    /// The OS clipboard (`history.copy`, #831); a host without one refuses the command.
    clipboard: Option<ClipboardHandler>,
}
impl Services {
    pub fn register(&mut self, id: &'static str, handler: impl FnMut(&Value) -> Result<Value, Error> + 'static) -> Result<(), Error> {
        if id == crate::run_cmds::RUN_SERVICE {
            return Err(invalid("use the typed run host registration"));
        }
        validate_id(id)?;
        if self.handlers.contains_key(id) {
            return Err(Error::new(ErrorKind::Conflict, "host service is already registered"));
        }
        self.handlers.insert(id, Box::new(handler));
        Ok(())
    }
    pub fn register_run_host(&mut self, handler: impl FnMut(crate::run_cmds::PreparedRun) -> Result<Value, Error> + 'static) -> Result<(), Error> {
        if self.run_host.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "run host already registered"));
        }
        self.run_host = Some(Box::new(handler));
        Ok(())
    }
    /// Tells the session whether the run host has accepted runs still waiting to start: a run
    /// that applies reused results first (#91) waits for them, since they are bound to the
    /// document as it was.
    pub fn register_run_host_idle(&mut self, idle: impl Fn() -> bool + 'static) -> Result<(), Error> {
        if self.run_host_idle.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "run host idle check already registered"));
        }
        self.run_host_idle = Some(Box::new(idle));
        Ok(())
    }
    /// Says how many media files runs already accepted may still bring, so that a later run is
    /// checked against the room they leave.
    pub fn register_run_host_media(&mut self, media: impl Fn() -> u64 + 'static) -> Result<(), Error> {
        if self.run_host_media.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "run host media count already registered"));
        }
        self.run_host_media = Some(Box::new(media));
        Ok(())
    }
    /// Says whether any run is waiting or going: its media may be in the project before a card
    /// shows them, so housekeeping that drops what no card shows waits for it.
    pub fn register_run_host_busy(&mut self, busy: impl Fn() -> bool + 'static) -> Result<(), Error> {
        if self.run_host_busy.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "run host busy check already registered"));
        }
        self.run_host_busy = Some(Box::new(busy));
        Ok(())
    }
    /// Says what of a project's canvas the run host still needs, which `canvas.remove` waits for.
    pub fn register_run_host_canvas(&mut self, check: impl Fn(ProjectId, CanvasId) -> Option<CanvasUse> + 'static) -> Result<(), Error> {
        if self.run_host_canvas.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "run host canvas check already registered"));
        }
        self.run_host_canvas = Some(Box::new(check));
        Ok(())
    }
    pub(crate) fn run_host_canvas(&self, project: ProjectId, canvas: CanvasId) -> Option<CanvasUse> {
        self.run_host_canvas.as_ref().and_then(|check| check(project, canvas))
    }
    pub(crate) fn run_host_busy(&self) -> bool {
        self.run_host_busy.as_ref().is_some_and(|busy| busy())
    }
    pub(crate) fn run_host_media(&self) -> u64 {
        self.run_host_media.as_ref().map_or(0, |media| media())
    }
    pub(crate) fn run_host_idle(&self) -> bool {
        self.run_host_idle.as_ref().is_none_or(|idle| idle())
    }
    pub fn register_clipboard(&mut self, handler: impl FnMut(crate::copy_cmds::Clip) -> Result<(), Error> + 'static) -> Result<(), Error> {
        if self.clipboard.is_some() {
            return Err(Error::new(ErrorKind::Conflict, "clipboard host already registered"));
        }
        self.clipboard = Some(Box::new(handler));
        Ok(())
    }
    pub fn contains_clipboard(&self) -> bool {
        self.clipboard.is_some()
    }
    pub(crate) fn invoke_clipboard(&mut self, clip: crate::copy_cmds::Clip) -> Result<(), Error> {
        self.clipboard.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "there is no clipboard here"))?(clip)
    }
    pub fn contains_run_host(&self) -> bool {
        self.run_host.is_some()
    }
    pub(crate) fn invoke_run_host(&mut self, prepared: crate::run_cmds::PreparedRun) -> Result<Value, Error> {
        self.run_host.as_mut().ok_or_else(|| Error::new(ErrorKind::Unsupported, "run host is unavailable"))?(prepared)
    }
    pub fn contains(&self, id: &str) -> bool {
        self.handlers.contains_key(id)
    }
    pub(crate) fn invoke(&mut self, id: &str, request: &Value) -> Result<Value, Error> {
        let handler = self.handlers.get_mut(id).ok_or_else(|| Error::new(ErrorKind::Unsupported, "required host service is unavailable"))?;
        handler(request)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Describe prospective effects for availability without I/O. Read-only queries may
    /// skip computing their result after validating parameters and required capabilities.
    Preview,
    Dispatch,
}

pub struct Context<'a> {
    pub(crate) assets: &'a nodecraft_format::AssetStore,
    pub(crate) exports: &'a crate::export_job::Exports,
    pub(crate) routing: &'a crate::provider_routing::RoutingAuthority,
    pub(crate) execution: &'a crate::execution_identity::ExecutionSource,
    pub document: &'a Project,
    /// The document's revision: bumped by every edit, undo and redo.
    pub revision: u64,
    pub kinds: &'a nodecraft_nodes::Registry,
    /// The session's commands, so a command can say which others exist (`skill.list`).
    pub commands: &'a Registry,
    pub can_undo: bool,
    pub can_redo: bool,
    pub resources: &'a Resources,
    pub services: &'a Services,
    pub phase: Phase,
    pub file: crate::file_cmds::FileStatus,
    /// How the last save, open or recovery that ran in this session ended (#367), for a client
    /// whose background operation replied at once (`file.status`).
    pub file_last: Option<crate::file_cmds::FileOutcome>,
    /// What the recovery copy holds, for `project.storage` and for whether a run's results fit.
    pub(crate) recovery: Option<crate::project_storage::RecoveryUse>,
    /// The session's performance recorder, for `perf.report`.
    pub perf: &'a crate::perf::Recorder,
    /// What the session may change (#121).
    pub access: &'a crate::access::Access,
}
impl Context<'_> {
    /// Validates against the session's immutable destination bytes, never a project UUID.
    pub fn validate_asset(&self, asset: &nodecraft_types::AssetRef) -> Result<(), Error> {
        self.assets.validate_reference(asset)
    }
    /// Session::enabled/dispatch graph-stage every returned document effect once,
    /// including custom handlers. Handler callbacks only check editability/parameters.
    pub fn editable(&self) -> Result<(), Error> {
        self.access.changes()?;
        self.writable()
    }
    /// Whether the document can take a change at all, whoever makes it: a change from the
    /// shared document (#121) is checked here, not against this session's role.
    pub(crate) fn writable(&self) -> Result<(), Error> {
        if self.file.recovery_required { Err(Error::new(ErrorKind::Conflict, "recovery journal needs a checkpoint; save before editing")) } else { Ok(()) }
    }
    pub fn preview_changes(&self, _changes: &Changeset) -> Result<(), Error> {
        self.editable()
    }
}

pub enum Effect {
    /// Add a verified shipped starter graph and its assets as one ordinary undoable edit.
    TemplateAdd {
        template: Box<crate::templates::PreparedTemplate>,
    },
    /// Read project PDF media only at dispatch, then stage one ordinary document edit.
    DocumentExtract {
        request: Box<crate::document_cmds::ExtractionRequest>,
    },
    /// Keep, compare, restore or open a named version of the project (`version.*`).
    Version {
        request: crate::version_cmds::Request,
    },
    /// Reads or opens what the host kept of the project's file, `file.versions`.
    EarlierSave {
        request: crate::earlier_save_cmds::Request,
    },
    /// Reads, opens or deletes unsaved work the host kept from an earlier session, `recovery.*`.
    KeptCopy {
        request: crate::recovery_cmds::Request,
    },
    /// Reads a backup file (`backup.inspect`, `backup.restore`); writing one is an `Export`.
    Backup {
        request: crate::backup::Request,
    },
    /// Put a new project ([`crate::starter`]) in this one's place (`file.new`).
    New {
        discard_dirty: bool,
    },
    Open {
        location: nodecraft_format::StorageLocation,
        discard_dirty: bool,
        /// Read on the host's save runner, when it has one, instead of inline.
        background: bool,
    },
    /// Ask the background save or open to stop (`file.cancel`); never waits for it.
    CancelFile,
    CancelExport {
        id: u64,
    },
    Save {
        location: Option<nodecraft_format::StorageLocation>,
        /// Write on the host's save runner, when it has one, instead of inline.
        background: bool,
        /// Replace the project's file though something else changed it since it was read.
        overwrite: bool,
    },
    PreparedRun {
        prepared: Box<crate::run_cmds::PreparedRun>,
    },
    /// Write a batch of results into an app-authorized folder (`export.local_run`, #98). The
    /// session performs the writes because handlers must not do I/O; the document is not involved
    /// either way. Distinct from `Export` below, which is `history.export` (#557) writing one file.
    ///
    /// Unlike `Export`, this one is not in the pending-open bypass lists: a batch writes many
    /// files, so it settles a pending save first and refuses to run while a project open is in
    /// flight rather than reading a store that is being replaced.
    ResultsExport {
        plan: Box<crate::results_export::Plan>,
    },
    LocalExport {
        plan: nodecraft_format::export::ExportPlan,
        /// Hand the plan to the shared background export worker and return `{pending:id}`.
        background: bool,
    },
    /// Write results as one ZIP (`export.results_zip`, `export.node_zip`, #1224). Like the batch
    /// above, it waits for a pending save and is refused while a project opens.
    ZipExport {
        archive: Box<crate::zip_export::Archive>,
        /// The file to write; `None` builds it in memory, on a host that can't write files.
        path: Option<std::path::PathBuf>,
        overwrite: bool,
        background: bool,
    },
    Service {
        capability: &'static str,
        request: Value,
    },
    None {
        result: Value,
    },
    Edit {
        changes: Changeset,
        result: Value,
        gesture: Option<String>,
    },
    Undo,
    Redo,
    /// Write one asset's bytes (`history.export`) or an interchange archive to a file; never
    /// over one unless `overwrite`.
    Export {
        what: crate::export::Exported,
        path: std::path::PathBuf,
        overwrite: bool,
        background: bool,
    },
    /// Put a text or image result on the OS clipboard (`history.copy`).
    Copy {
        what: crate::copy_cmds::Copied,
    },
    /// Start, stop or clear the session's performance recorder (`perf_cmds`).
    Perf {
        action: crate::perf_cmds::PerfAction,
    },
    /// Let go of media only undo still holds (`project.remove_unused_media`).
    RemoveUnusedMedia,
    /// Read or change the Elements library (#552); saving reads the project's images.
    Elements {
        request: crate::element_library::Request,
    },
    /// Read or change My library (#96); saving reads the project's files.
    Assets {
        request: crate::asset_library::Request,
    },
    /// An edit that shows files from a library outside the project: the Elements library (#552)
    /// or My library (#96). Those of `media` the project lacks are copied in from `from`, and
    /// land with the edit as one undo step.
    Place {
        from: PlaceFrom,
        media: Vec<nodecraft_types::Blake3>,
        changes: Changeset,
        result: Value,
    },
}

/// The library a [`Effect::Place`] copies missing files from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceFrom {
    Elements,
    Assets,
}

#[derive(Clone, Copy)]
pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Platform-independent shortcut spelling; frontends map Command to their primary modifier.
    pub shortcut: Option<&'static str>,
    pub alternate_shortcuts: &'static [&'static str],
    /// JSON Schema returned on demand for forms and MCP inputSchema.
    pub input_schema: fn() -> Value,
    pub params_doc: &'static str,
    pub enabled: fn(&Context<'_>, &Value) -> Result<(), Error>,
    pub run: fn(&Context<'_>, &Value) -> Result<Effect, Error>,
}

#[derive(Default)]
pub struct Registry {
    commands: BTreeMap<&'static str, CommandSpec>,
}

impl Registry {
    pub fn builtins() -> Result<Self, Error> {
        let mut registry = Self::default();
        // A flat list rather than a chain of iterators: one `Chain` per module nests the
        // iterator type deeper than the compiler's recursion limit. A slice, so that two branches
        // that each add a module still merge.
        let groups: &[fn() -> Vec<CommandSpec>] = &[
            crate::graph_cmds::specs,
            crate::node_cmds::specs,
            crate::assist_cmds::specs,
            crate::bulk_cmds::specs,
            crate::model_cmds::specs,
            crate::model_catalogs::specs,
            crate::edge_cmds::specs,
            crate::keys_cmds::specs,
            crate::browser_providers::specs,
            crate::stale_cmds::specs,
            crate::canvas_cmds::specs,
            crate::sheet_cmds::specs,
            crate::technique_cmds::specs,
            crate::technique_node_cmds::specs,
            crate::app_cmds::specs,
            crate::library_cmds::specs,
            crate::library_browse_cmds::specs,
            crate::library_attach_cmds::specs,
            crate::continue_cmds::specs,
            crate::asset_library_cmds::specs,
            crate::templates::specs,
            crate::describe_cmds::specs,
            crate::option_cmds::specs,
            crate::option_fetch::specs,
            crate::comfy_workflow_cmds::specs,
            crate::comfy_server_cmds::specs,
            crate::named_keys::specs,
            crate::comfy_models::specs,
            crate::update_check::specs,
            crate::update_install::specs,
            crate::navigation_cmds::specs,
            crate::create_cmds::specs,
            crate::clipboard_cmds::specs,
            crate::search_cmds::specs,
            crate::file_cmds::specs,
            crate::storage_window_cmds::specs,
            crate::mcp_server_cmds::specs,
            crate::local_export::specs,
            crate::results_export::specs,
            crate::recipe::specs,
            crate::node_export::specs,
            crate::zip_export::specs,
            crate::layout_cmds::specs,
            crate::comment_cmds::specs,
            crate::run_cmds::specs,
            crate::perf_cmds::specs,
            crate::project_storage::specs,
            crate::cache_cmds::specs,
            crate::variation_cmds::specs,
            crate::bypass_cmds::specs,
            crate::card_layout_cmds::specs,
            crate::folder_cmds::specs,
            crate::shader_cmds::specs,
            crate::shader_assist_cmds::specs,
            crate::shader_library_cmds::specs,
            crate::mask_cmds::specs,
            crate::image_tool_cmds::specs,
            crate::media_cmds::specs,
            #[cfg(not(target_arch = "wasm32"))]
            crate::convert_cmds::specs,
            crate::mesh_cmds::specs,
            crate::mesh_view_cmds::specs,
            crate::document_cmds::specs,
            crate::layer_cmds::specs,
            crate::deck_cmds::specs,
            crate::deck_export::specs,
            crate::save_copy_cmds::specs,
            crate::version_cmds::specs,
            crate::earlier_save_cmds::specs,
            crate::recovery_cmds::specs,
            crate::backup::specs,
            crate::timeline_cmds::specs,
            crate::interchange_cmds::specs,
            crate::timeline_captions::specs,
            crate::timeline_fonts::specs,
            crate::element_cmds::specs,
            crate::element_library_cmds::specs,
            crate::element_share_cmds::specs,
            crate::style_cmds::specs,
            crate::plugin_cmds::specs,
            crate::ownership_cmds::specs,
            crate::resolve_cmds::specs,
            crate::billing_cmds::specs,
            crate::usage_summary_cmds::specs,
            crate::held_cmds::specs,
            crate::run_job_cmds::specs,
            crate::share_cmds::specs,
            crate::private_cmds::specs,
            crate::live_cmds::specs,
            crate::order_cmds::specs,
            crate::history_cmds::specs,
            crate::result_settings::specs,
            crate::export_cmds::specs,
            crate::copy_cmds::specs,
            crate::turn_into_cmds::specs,
            crate::field_cmds::specs,
            crate::tag_cmds::specs,
            crate::tag_filter_cmds::specs,
            crate::skill_cmds::specs,
            crate::migrate_cmds::specs,
            crate::ui_scale_cmds::specs,
            crate::appearance_cmds::specs,
            crate::settings_cmds::specs,
            crate::update_checks::specs,
            crate::shell_view_cmds::specs,
            crate::diagnostics_cmds::specs,
        ];
        for spec in groups.iter().flat_map(|specs| specs()) {
            registry.register(spec)?;
        }
        Ok(registry)
    }

    pub fn register(&mut self, spec: CommandSpec) -> Result<(), Error> {
        validate_id(spec.id)?;
        if self.commands.contains_key(spec.id) {
            return Err(Error::new(ErrorKind::Conflict, "command id is already registered"));
        }
        self.commands.insert(spec.id, spec);
        Ok(())
    }

    pub fn specs(&self) -> impl Iterator<Item = &CommandSpec> {
        self.commands.values()
    }

    pub fn get(&self, id: &str) -> Result<&CommandSpec, Error> {
        self.commands.get(id).ok_or_else(|| Error::new(ErrorKind::NotFound, "unknown command id"))
    }

    pub fn has(&self, id: &str) -> bool {
        self.commands.contains_key(id)
    }
}

fn validate_id(id: &str) -> Result<(), Error> {
    if id.len() > 128
        || !id.contains('.')
        || id.split('.').any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
    {
        return Err(invalid("command/service id must contain lowercase dotted names (letters, digits and underscores)"));
    }
    Ok(())
}

pub(crate) fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

enum JsonItems<'a> {
    Root(std::option::IntoIter<&'a Value>),
    Array(std::slice::Iter<'a, Value>),
    Object(serde_json::map::Values<'a>),
}

impl<'a> JsonItems<'a> {
    fn next(&mut self) -> Option<&'a Value> {
        match self {
            Self::Root(iter) => iter.next(),
            Self::Array(iter) => iter.next(),
            Self::Object(iter) => iter.next(),
        }
    }
}

/// Also protects callers that construct JSON values programmatically instead of using a
/// text decoder. The iterator stack is bounded by nesting depth, not array width.
pub fn validate_json(root: &Value) -> Result<(), Error> {
    validate_json_limit(root, 1024 * 1024)
}

/// Input content retains its per-field limits; this small allowance holds IDs and field names.
pub(crate) fn validate_input_json(root: &Value) -> Result<(), Error> {
    validate_json_limit(root, 1024 * 1024 + 1024)
}

fn validate_json_limit(root: &Value, max_bytes: usize) -> Result<(), Error> {
    const MAX_ITEMS: usize = 16_384;
    let mut stack = vec![JsonItems::Root(Some(root).into_iter())];
    let mut items = 0_usize;
    let mut bytes = 0_usize;
    while let Some(iter) = stack.last_mut() {
        let Some(value) = iter.next() else {
            stack.pop();
            continue;
        };
        items = items.saturating_add(1);
        if items > MAX_ITEMS || stack.len() > 64 {
            return Err(invalid("command JSON exceeds item or depth limit"));
        }
        match value {
            Value::String(text) => bytes = bytes.saturating_add(text.len()),
            Value::Array(values) => {
                if values.len() > MAX_ITEMS {
                    return Err(invalid("command JSON exceeds item limit"));
                }
                stack.push(JsonItems::Array(values.iter()));
            }
            Value::Object(values) => {
                if values.len() > MAX_ITEMS {
                    return Err(invalid("command JSON exceeds item limit"));
                }
                for key in values.keys() {
                    bytes = bytes.saturating_add(key.len());
                }
                stack.push(JsonItems::Object(values.values()));
            }
            _ => {}
        }
        if bytes > max_bytes {
            return Err(invalid("command JSON exceeds text limit"));
        }
    }
    Ok(())
}

pub(crate) fn params<T: DeserializeOwned>(value: &Value) -> Result<T, Error> {
    validate_input_json(value)?;
    serde_path_to_error::deserialize(value).map_err(|error| {
        // Never echo raw serde diagnostics, enum variants or caller-controlled map keys.
        let diagnostic = error.inner().to_string();
        let category = if diagnostic.starts_with("missing field") {
            "missing field"
        } else if diagnostic.starts_with("unknown field") {
            "unknown field"
        } else if diagnostic.starts_with("invalid type") {
            "wrong type"
        } else {
            "invalid value"
        };
        let mut path = String::from("params");
        for segment in error.path().iter().take(64) {
            match segment {
                serde_path_to_error::Segment::Seq { index } => path.push_str(&format!("[{index}]")),
                serde_path_to_error::Segment::Map { key } if safe_field(key) => {
                    path.push('.');
                    path.push_str(key);
                }
                _ => path.push_str(".<field>"),
            }
        }
        if category == "missing field"
            && let Some(field) = diagnostic.strip_prefix("missing field `").and_then(|s| s.split('`').next()).filter(|s| safe_field(s))
        {
            path.push('.');
            path.push_str(field);
        }
        Error::new(ErrorKind::InvalidInput, format!("{path}: {category}; consult the command input schema"))
    })
}
fn safe_field(field: &str) -> bool {
    matches!(
        field,
        "canvas"
            | "node"
            | "id"
            | "kind"
            | "title"
            | "pos"
            | "x"
            | "y"
            | "params"
            | "inputs"
            | "outputs"
            | "history"
            | "active"
            | "tag"
            | "field"
            | "name"
            | "port_type"
            | "modality"
            | "many"
            | "edge"
            | "from"
            | "to"
            | "port"
            | "order"
            | "gesture"
            | "type"
            | "value"
            | "location"
            | "discard_dirty"
    )
}

#[cfg(test)]
mod plugin_ids {
    use nodecraft_plugin::id::{LocalId, PackageId, RegisteredId};

    /// The plugin contract's registered IDs are command IDs as they are, longest included
    /// (#171): nothing is rewritten to fit.
    #[test]
    fn registered_plugin_ids_are_valid_command_ids() {
        let longest = RegisteredId::new(
            &PackageId::parse(&format!("{}.{}.{}.{}", "a".repeat(24), "b".repeat(24), "c".repeat(24), "d".repeat(5))).unwrap(),
            &LocalId::parse(&format!("{}.{}", "e".repeat(15), "f".repeat(15))).unwrap(),
        );
        for id in [longest, RegisteredId::new(&PackageId::parse("io.example.textpack").unwrap(), &LocalId::parse("normalize").unwrap())] {
            super::validate_id(id.as_str()).unwrap();
        }
    }
}
