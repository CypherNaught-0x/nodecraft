//! The plugins panel (#172): the packages in the local store, and every change to them.
//!
//! Every action is a `plugins.*` command dispatched through the app's session. The desktop's
//! `plugins` service runs on a worker (`engine::plugin_cmds::PluginWorker`), so commands answer
//! `{pending: id}`; the panel asks `plugins.result` each frame until the answer is in, then
//! acknowledges it with `plugins.forget`. A host that answers at once (tests) is handled too.
//!
//! Nothing is installed or granted before the person has seen what it is. "Check" runs a dry run
//! and shows who signed the package, its licence and notice text, the IDs it registers and the
//! rights it asks for; only "Install" (or "Update") then imports it, disabled. Granting shows the
//! capabilities and origins being agreed to, and required ones can't be left out.
//!
//! In the browser (#823) there are no paths: the person picks a file, its bytes are held as the
//! host's [`PickedPackage`], and the store lasts only for the session, which the panel says.

use std::collections::{BTreeMap, BTreeSet};

use nodecraft_engine::Session;
use nodecraft_engine::plugin_cmds::PickedPackage;
use nodecraft_types::{Error, ErrorKind};
use serde_json::{Value, json};

use crate::controls::{self, Field, Look, Size, Tile};
use crate::feedback::{Tone, inline_error, remark};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::type_roles::Role;

/// Most packages the panel lists, and most items it shows in one list.
const MAX_ROWS: usize = 256;
const MAX_ITEMS: usize = 64;

/// A package as `plugins.list` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub package_id: String,
    pub version: String,
    pub digest: String,
    pub enabled: bool,
    pub license: String,
    pub signed_by: Option<String>,
    /// Other versions kept, by digest, that it can roll back to.
    pub kept: Vec<String>,
    /// The live grant's ID and the capabilities it covers.
    pub grant: Option<(String, Vec<String>)>,
    /// Whether Reload has a file to install again.
    pub reloadable: bool,
    /// That file's name (the list never names its folders).
    pub reload_file: Option<String>,
}

impl Row {
    fn parse(v: &Value) -> Option<Self> {
        let text = |key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
        let grant = v.get("grant").filter(|g| !g.is_null()).and_then(|g| Some((g.get("grant_id")?.as_str()?.to_owned(), strings(g.get("capabilities")))));
        Some(Self {
            package_id: text("package_id")?,
            version: text("version").unwrap_or_default(),
            digest: text("digest")?,
            enabled: v.get("state").and_then(Value::as_str) == Some("enabled"),
            license: text("license").unwrap_or_default(),
            signed_by: text("signed_by"),
            kept: strings(v.get("kept")),
            grant,
            reloadable: v.get("reloadable").and_then(Value::as_bool) == Some(true),
            reload_file: text("reload_file"),
        })
    }
}

/// A dry run's report, waiting for the person to install it or not.
#[derive(Debug, Clone)]
pub struct Preview {
    pub update: bool,
    pub location: String,
    pub report: Value,
}

/// Rights about to be granted to a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent {
    pub package_id: String,
    pub digest: String,
    pub required: Vec<String>,
    pub optional: Vec<String>,
    pub origins: Vec<String>,
    /// Those of `origins` that receive a key (each keyed provider's API); `None` from a host
    /// that doesn't say.
    pub key_origins: Option<Vec<String>>,
    /// What its provider templates say of their services, one line each: the publisher's word,
    /// shown so the person can weigh it, never part of the grant (#174).
    pub claims: Vec<String>,
    /// The optional capabilities ticked.
    pub chosen: BTreeSet<String>,
}

/// What a request was for, to know what its answer means.
#[derive(Debug, Clone)]
enum Ask {
    List,
    Check {
        update: bool,
        location: String,
    },
    Install {
        digest: String,
        update: bool,
        /// The package had a grant, which an update drops.
        granted: bool,
    },
    Rights,
    /// Installing a package's file again.
    Reload,
    /// A change to an installed package; the text says what was done.
    Change(String),
}

#[derive(Default)]
pub struct PluginsPanel {
    pub open: bool,
    rows: Vec<Row>,
    /// Whether the list was asked for since the panel opened.
    listed: bool,
    /// Requests the worker hasn't answered, by pending ID.
    pending: BTreeMap<String, Ask>,
    /// The package file typed or chosen.
    pub location: String,
    /// Whether the file updates an installed package.
    pub update: bool,
    preview: Option<Preview>,
    consent: Option<Consent>,
    confirm_uninstall: Option<String>,
    /// The last failure, and the last thing done.
    pub notice: Option<String>,
    pub status: Option<String>,
    picking: Option<pick::Picking>,
    /// Where a session-only host holds a picked file (the browser); then there are no paths.
    pub picked_files: Option<PickedPackage>,
    /// The name of the file picked, when `location` is one.
    chosen: Option<String>,
    /// The host's store lasts only for this session.
    session_only: bool,
    /// What was just asked for, a preview or a consent, is brought into view once.
    reveal: bool,
}

/// Publisher claims shown before the rest fold away.
const SHOWN_CLAIMS: usize = 6;

fn panel_id() -> egui::Id {
    egui::Id::new("nodecraft.plugins")
}

/// The publisher's claims in a rights answer, as lines to show.
fn claim_lines(v: Option<&Value>) -> Vec<String> {
    let mut lines = Vec::new();
    for claim in v.and_then(Value::as_array).into_iter().flatten().take(16) {
        let provider = claim.get("provider").and_then(Value::as_str).unwrap_or("A provider");
        for price in claim.get("prices").and_then(Value::as_array).into_iter().flatten().take(64) {
            let model = price.get("model").and_then(Value::as_str).unwrap_or_default();
            let money = price.get("price").cloned().and_then(|p| serde_json::from_value::<nodecraft_types::Money>(p).ok());
            if let Some(money) = money {
                lines.push(format!("{provider} · {model}: {money} a job"));
            }
        }
        if let Some(header) = claim.get("idempotency_header").and_then(Value::as_str) {
            lines.push(format!(
                "{provider}: says its service won't bill twice for a job sent again with the same {header}. NodeCraft never sends a job again on this; a job whose answer is lost is marked as possibly charged."
            ));
        }
    }
    lines
}

/// The strings in a JSON array, at most [`MAX_ITEMS`].
fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).take(MAX_ITEMS).map(str::to_owned).collect()).unwrap_or_default()
}

/// A digest short enough to read: its first twelve hex digits.
pub fn short(digest: &str) -> &str {
    let hex = digest.strip_prefix("blake3:").unwrap_or(digest);
    hex.get(..12).unwrap_or(hex)
}

/// What a capability lets a package do, in words.
pub fn capability_text(capability: &str) -> String {
    match capability {
        "asset.read" => "read the project's media",
        "asset.write" => "add media to the project",
        "network" => "reach the internet, only at the addresses listed",
        "filesystem" => "read and write files on this computer",
        "process" => "start programs on this computer",
        "gpu" => "use the graphics card",
        "secret" => "use one of your API keys",
        // Named, so the person sees exactly what they would agree to.
        _ => return format!("something this NodeCraft doesn't know ({capability})"),
    }
    .to_owned()
}

impl PluginsPanel {
    /// The packages listed.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Whether a request is waiting for the worker.
    pub fn is_waiting(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn preview(&self) -> Option<&Preview> {
        self.preview.as_ref()
    }

    pub fn consent(&self) -> Option<&Consent> {
        self.consent.as_ref()
    }

    /// Dispatches a `plugins.*` command and records the request or its immediate answer.
    fn send(&mut self, session: &mut Session, id: &str, params: Value, ask: Ask) {
        // A new request from the person replaces the last failure; a list refresh never does, so
        // the reason something was refused stays until they act again.
        if !matches!(ask, Ask::List) {
            self.notice = None;
        }
        match session.dispatch(id, &params) {
            Ok(answer) => match answer.get("pending").and_then(Value::as_str) {
                Some(pending) => {
                    self.pending.insert(pending.to_owned(), ask);
                }
                None => self.apply(session, ask, Ok(answer)),
            },
            Err(e) => self.notice = Some(e.message),
        }
    }

    fn list(&mut self, session: &mut Session) {
        self.listed = true;
        if !self.pending.values().any(|ask| matches!(ask, Ask::List)) {
            self.send(session, "plugins.list", json!({}), Ask::List);
        }
    }

    /// Asks the worker for the answers it has, applies them and acknowledges them.
    pub fn poll(&mut self, session: &mut Session) {
        let ids: Vec<String> = self.pending.keys().cloned().collect();
        for id in ids {
            let outcome = match session.dispatch("plugins.result", &json!({"pending": id})) {
                Ok(reply) => match reply.get("status").and_then(Value::as_str) {
                    Some("completed") => Some(Ok(reply.get("result").cloned().unwrap_or(Value::Null))),
                    Some("failed") => {
                        let message = reply.pointer("/error/message").and_then(Value::as_str).unwrap_or("the plugin request failed");
                        Some(Err(Error::new(ErrorKind::Internal, message)))
                    }
                    _ => None,
                },
                // The worker is busy answering: ask again next frame.
                Err(e) if e.kind == ErrorKind::Busy => None,
                Err(e) => Some(Err(e)),
            };
            if let Some(result) = outcome
                && let Some(ask) = self.pending.remove(&id)
            {
                // A finished result that isn't acknowledged only takes a slot until it is evicted.
                let _ = session.dispatch("plugins.forget", &json!({"pending": id}));
                self.apply(session, ask, result);
            }
        }
    }

    /// Applies an answer.
    fn apply(&mut self, session: &mut Session, ask: Ask, result: Result<Value, Error>) {
        let answer = match result {
            Ok(answer) => answer,
            Err(e) => {
                self.notice = Some(e.message);
                self.status = None;
                if matches!(ask, Ask::Install { .. } | Ask::Reload | Ask::Change(_)) {
                    self.list(session);
                }
                return;
            }
        };
        match ask {
            Ask::List => {
                self.session_only = answer.get("session_only").and_then(Value::as_bool) == Some(true);
                self.rows =
                    answer.get("packages").and_then(Value::as_array).map(|p| p.iter().take(MAX_ROWS).filter_map(Row::parse).collect()).unwrap_or_default();
                // A package changed elsewhere (another window, the CLI) isn't what the consent showed.
                if self.consent.as_ref().is_some_and(|c| !self.rows.iter().any(|r| r.package_id == c.package_id && r.digest == c.digest)) {
                    self.consent = None;
                }
            }
            Ask::Check { update, location } => {
                self.status = None;
                self.preview = Some(Preview { update, location, report: answer });
                self.consent = None;
                self.reveal = true;
            }
            Ask::Install { digest, update, granted } => {
                let id = answer.get("package_id").and_then(Value::as_str).unwrap_or_default();
                let version = answer.get("version").and_then(Value::as_str).unwrap_or_default();
                self.status = Some(match (update, granted) {
                    (false, _) => format!("Installed {id} {version}. It stays disabled until you enable it."),
                    (true, false) => format!("Updated {id} to {version}. It stays disabled until you enable it."),
                    (true, true) => format!("Updated {id} to {version}. Its grant was removed: grant it again, then enable it."),
                });
                if answer.get("digest").and_then(Value::as_str) != Some(digest.as_str()) {
                    self.notice = Some("The file changed after it was checked: look at what was installed before you enable it.".into());
                } else if let Some(why) = answer.get("location_not_saved").and_then(Value::as_str) {
                    self.notice = Some(format!("Reload won't be offered for it: {why}"));
                }
                self.preview = None;
                // A consent shown for the digest this replaced no longer applies.
                self.consent = None;
                self.location.clear();
                self.chosen = None;
                self.list(session);
            }
            Ask::Rights => {
                if let Some(why) = answer.get("error").and_then(Value::as_str) {
                    self.notice = Some(format!("This package can't be granted: {why}"));
                    return;
                }
                let text = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
                if answer.get("runs").and_then(Value::as_bool) == Some(false) {
                    self.status = Some(format!("{} is a data package: it runs nothing, so it needs no grant.", text("package_id")));
                    return;
                }
                self.reveal = true;
                // One question at a time: the other's answers would stand in its place.
                self.preview = None;
                self.consent = Some(Consent {
                    package_id: text("package_id"),
                    digest: text("digest"),
                    required: strings(answer.get("required")),
                    optional: strings(answer.get("optional")),
                    origins: strings(answer.get("origins")),
                    key_origins: answer.get("key_origins").map(|k| strings(Some(k))),
                    claims: claim_lines(answer.get("claims")),
                    chosen: BTreeSet::new(),
                });
            }
            Ask::Reload => {
                let id = answer.get("package_id").and_then(Value::as_str).unwrap_or_default();
                let version = answer.get("version").and_then(Value::as_str).unwrap_or_default();
                let flag = |key: &str| answer.get(key).and_then(Value::as_bool) == Some(true);
                let then = if flag("enabled") {
                    "It is enabled again.".to_owned()
                } else if flag("needs_grant") {
                    "It needs a grant to run, so it stays disabled: grant it again, then enable it.".to_owned()
                } else if flag("signer_changed") {
                    let signer = |key: &str| answer.get(key).and_then(Value::as_str).map_or_else(|| "unsigned".to_owned(), |k| format!("signed by {k}"));
                    format!("Its signer changed (was {}, now {}), so it stays disabled until you enable it.", signer("signed_by_before"), signer("key_id"))
                } else {
                    "It stays disabled until you enable it.".to_owned()
                };
                self.status = Some(format!("Reloaded {id} {version} from its file. {then}"));
                if let Some(why) = answer.get("enable_error").and_then(Value::as_str) {
                    self.notice = Some(format!("It couldn't be enabled again: {why}"));
                } else if let Some(why) = answer.get("location_not_saved").and_then(Value::as_str) {
                    self.notice = Some(format!("Reload won't be offered for it again: {why}"));
                }
                // A consent shown for the digest this replaced no longer applies.
                self.consent = None;
                self.list(session);
            }
            Ask::Change(done) => {
                let mut status = done;
                let dependents = strings(answer.get("dependents"));
                if !dependents.is_empty() {
                    status.push_str(&format!(" Also affected: {}.", dependents.join(", ")));
                }
                let unbound = strings(answer.get("unbound"));
                if !unbound.is_empty() {
                    status.push_str(&format!(" Not connected yet: {}.", unbound.join(", ")));
                }
                self.status = Some(status);
                self.list(session);
            }
        }
    }

    /// Runs a dry run of the typed file.
    pub fn check(&mut self, session: &mut Session) {
        let location = self.location.trim().to_owned();
        if location.is_empty() {
            return;
        }
        self.preview = None;
        let (id, update) = if self.update { ("plugins.update", true) } else { ("plugins.import", false) };
        self.send(session, id, json!({"location": location, "dry_run": true}), Ask::Check { update, location });
    }

    /// Holds a file picked as `name` as the package to check; only a session-only host can.
    pub fn choose_bytes(&mut self, name: &str, bytes: Vec<u8>) {
        let Some(files) = &self.picked_files else {
            self.notice = Some("This window installs packages from a path.".into());
            return;
        };
        match files.put(name, bytes) {
            Ok(location) => {
                // The name as `put` kept it: shortened, without control characters.
                self.chosen = location.rsplit('/').next().map(str::to_owned);
                self.location = location;
                self.preview = None;
                self.notice = None;
            }
            Err(e) => self.notice = Some(e.message),
        }
    }

    /// Installs what the preview showed.
    pub fn install(&mut self, session: &mut Session) {
        let Some(preview) = self.preview.clone() else { return };
        let digest = preview.report.get("digest").and_then(Value::as_str).unwrap_or_default().to_owned();
        let id = if preview.update { "plugins.update" } else { "plugins.import" };
        let granted = preview.update && self.drops_grant(&preview);
        // The engine refuses a file that no longer has the digest the person looked at.
        self.send(session, id, json!({"location": preview.location, "digest": digest}), Ask::Install { digest, update: preview.update, granted });
    }

    /// Whether installing `preview` updates a package that is granted now; every update drops it.
    fn drops_grant(&self, preview: &Preview) -> bool {
        let id = preview.report.get("package_id").and_then(Value::as_str);
        preview.update && self.rows.iter().any(|r| Some(r.package_id.as_str()) == id && r.grant.is_some())
    }

    fn change(&mut self, session: &mut Session, id: &str, params: Value, done: String) {
        self.consent = None;
        self.confirm_uninstall = None;
        self.send(session, id, params, Ask::Change(done));
    }

    /// Installs `package`'s file again, as an update (`plugins.reload`).
    pub fn reload(&mut self, session: &mut Session, package: &str) {
        self.consent = None;
        self.confirm_uninstall = None;
        self.send(session, "plugins.reload", json!({"package_id": package}), Ask::Reload);
    }

    /// Asks what `package` would be granted, to show it before granting.
    pub fn ask_rights(&mut self, session: &mut Session, package: &str) {
        self.consent = None;
        self.send(session, "plugins.rights", json!({"package_id": package}), Ask::Rights);
    }

    /// Grants what the consent shows, with the optional capabilities ticked.
    pub fn grant(&mut self, session: &mut Session) {
        let Some(c) = self.consent.clone() else { return };
        let mut capabilities = c.required.clone();
        capabilities.extend(c.chosen.iter().filter(|cap| c.optional.contains(cap)).cloned());
        let mut params = json!({"package_id": c.package_id, "digest": c.digest, "capabilities": capabilities});
        if capabilities.iter().any(|cap| cap == "network")
            && let Some(o) = params.as_object_mut()
        {
            o.insert("origins".into(), json!(c.origins));
        }
        let enabled = self.rows.iter().any(|r| r.package_id == c.package_id && r.enabled);
        let done = if enabled { format!("Granted {}.", c.package_id) } else { format!("Granted {}; enable it to let it run.", c.package_id) };
        self.change(session, "plugins.grant", params, done);
    }

    /// Draws the panel when open.
    pub fn show(&mut self, ctx: &egui::Context, session: &mut Session, t: &Tokens) {
        self.poll(session);
        if !self.pending.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.poll_pick(ctx);
        if !self.open {
            self.listed = false;
            self.confirm_uninstall = None;
            return;
        }
        let available = session.enabled("plugins.list", &json!({})).is_ok();
        if available && !self.listed {
            self.list(session);
        }
        let mut open = self.open;
        let width = t.side_panel_width.min(crate::floating::body_width(ctx, t));
        let panel = crate::floating::panel(ctx, "Plugins", panel_id(), crate::floating::Home::RightTop, t);
        // Answered below what scrolls, where there is the room, so that the answers are in sight.
        let footer = crate::floating::has_footer(ctx, panel_id(), t);
        let question = self.question();
        let mut answer = None;
        let below = question.as_ref().filter(|_| footer).map(|question| |ui: &mut egui::Ui| answer = question.answers(ui, t));
        let body = |ui: &mut egui::Ui| {
            if !available {
                controls::empty(ui, t, Icon::Plugin, "Plugin packages aren't available here.", "", None);
                return;
            }
            controls::note(
                ui,
                t,
                "Packages add actions and catalogue entries. Each installs disabled, and one that runs actions does nothing until you grant it.",
            );
            if self.session_only || self.picked_files.is_some() {
                let short = "Packages last only for this session: closing or reloading the page removes them, and plugins can't run here yet.";
                remark(ui, t, Tone::Warning, short);
            }
            controls::section_head(ui, t, "Install a package", "");
            self.add_section(ui, session, t);
            // Said here, where it is seen, and not below a long list.
            if let Some(notice) = &self.notice {
                inline_error(ui, t, notice);
            }
            if let Some(status) = &self.status {
                controls::standing(ui, t, Icon::Info, t.text_muted, status);
            }
            self.package_list(ui, session, t);
        };
        panel.open(&mut open).default_width(width).show_with(ctx, body, below);
        self.answer(session, answer);
        if !open {
            self.preview = None;
            self.consent = None;
        }
        self.open = open;
    }

    fn checking(&self) -> bool {
        self.pending.values().any(|ask| matches!(ask, Ask::Check { .. } | Ask::Install { .. }))
    }

    /// The file to install, and the preview of a checked one.
    fn add_section(&mut self, ui: &mut egui::Ui, session: &mut Session, t: &Tokens) {
        const FILE: &str = "Package file";
        if self.picked_files.is_none() {
            let typed = Field { label: FILE, empty: Some("Path to a .ncraft-plugin file"), ..Default::default() }.text(ui, t, &mut self.location);
            // A preview is of the file checked, not of the one now named.
            if typed.changed() {
                self.preview = None;
            }
        } else {
            ui.horizontal(|ui| {
                ui.label(Role::Label.text(FILE, t.text_muted));
                ui.add(egui::Label::new(Role::Name.text(self.chosen.as_deref().unwrap_or("none chosen"), t.text)).truncate());
            });
        }
        controls::checkbox(ui, t, "It updates an installed package", &mut self.update);
        crate::floating::answers(ui, t, |ui| {
            let ready = !self.location.trim().is_empty() && !self.checking();
            let why_not = (!ready).then_some("Enter the package's file or address first; one check runs at a time");
            if controls::button("Check").enabled(why_not).show(ui, t).on_hover_text("See what it is before installing anything").clicked() {
                self.check(session);
            }
            // A browser that never reports a cancelled pick leaves it waiting; another replaces it.
            let picking = (cfg!(not(target_arch = "wasm32")) && self.picking.is_some()).then_some("The file dialog is already open");
            if controls::button("Choose…").enabled(picking).show(ui, t).clicked() {
                self.picking = Some(pick::Picking::start());
            }
        });
        let Some(preview) = self.preview.clone() else { return };
        ui.add_space(t.space_xs);
        let top = ui.cursor().min;
        crate::floating::facts(ui, t, |ui| {
            preview_body(ui, &preview.report, t);
            if self.drops_grant(&preview) {
                remark(ui, t, Tone::Warning, "Updating removes its grant: it can't run until you grant it again.");
            }
            self.answers_here(ui, session, t);
        });
        self.show_from(ui, top, t);
    }

    /// Brings what was drawn from `top` to here into view, if it was just asked for.
    fn show_from(&mut self, ui: &egui::Ui, top: egui::Pos2, t: &Tokens) {
        if std::mem::take(&mut self.reveal) {
            ui.scroll_to_rect(egui::Rect::from_min_max(top, egui::pos2(ui.max_rect().right(), ui.cursor().top() + t.space_l)), None);
        }
    }

    /// The installed packages and what can be done with each.
    fn package_list(&mut self, ui: &mut egui::Ui, session: &mut Session, t: &Tokens) {
        let rows = self.rows.clone();
        controls::section_head(ui, t, "Installed", "");
        if rows.is_empty() {
            controls::note(ui, t, "No packages installed.");
        }
        for row in &rows {
            ui.push_id(&row.package_id, |ui| {
                let ink = if row.enabled { t.done } else { t.text_muted };
                controls::entry(ui, t, Tile::Kind(Icon::Plugin, ink), 0.0, |ui| {
                    ui.add(egui::Label::new(Role::Name.text(&row.package_id, t.text)).truncate());
                    let rights = match &row.grant {
                        Some((_, caps)) if caps.is_empty() => "may run".to_owned(),
                        Some((_, caps)) => format!("may run, with {}", caps.join(", ")),
                        None => "not granted".to_owned(),
                    };
                    controls::note(ui, t, &format!("{} · {} · {rights}", row.version, if row.enabled { "Enabled" } else { "Disabled" }));
                    let signer = row.signed_by.as_deref().map_or_else(|| "not signed".to_owned(), |s| format!("signed by {s}"));
                    controls::note(ui, t, &format!("Licence {} · {signer}", row.license));
                    controls::entry_buttons(ui, t, |ui| self.package_buttons(ui, session, row, t));
                });
                if let Some(consent) = self.consent.clone().filter(|c| c.package_id == row.package_id) {
                    let top = ui.cursor().min;
                    crate::floating::facts(ui, t, |ui| self.consent_body(ui, session, consent, t));
                    self.show_from(ui, top, t);
                    ui.add_space(t.space_s);
                }
            });
        }
        if rows.is_empty() {
            return;
        }
        let prune = controls::button("Remove unused versions").size(Size::Card).show(ui, t);
        if prune.on_hover_text("Delete kept versions nothing uses, keeping those this project's cards were made with").clicked() {
            self.change(session, "plugins.prune", json!({}), "Removed unused versions.".into());
        }
    }

    fn package_buttons(&mut self, ui: &mut egui::Ui, session: &mut Session, row: &Row, t: &Tokens) {
        ui.spacing_mut().item_spacing.x = t.space_xs;
        let id = row.package_id.as_str();
        let button = |text: &str| controls::button(text).size(Size::Card);
        if row.enabled {
            if button("Disable").show(ui, t).clicked() {
                self.change(session, "plugins.disable", json!({"package_id": id}), format!("Disabled {id}."));
            }
        } else if button("Enable").show(ui, t).clicked() {
            self.change(session, "plugins.enable", json!({"package_id": id}), format!("Enabled {id}."));
        }
        match &row.grant {
            Some((grant_id, _)) => {
                if button("Revoke").show(ui, t).on_hover_text("Stop it running; packages that depend on it are disabled").clicked() {
                    self.change(session, "plugins.revoke", json!({"grant_id": grant_id}), format!("{id} may no longer run."));
                }
            }
            // Nothing can run in a session-only store, so there is nothing to consent to.
            None if self.session_only => {}
            None => {
                if button("Grant…").show(ui, t).on_hover_text("See what it asks for, then let it run").clicked() {
                    self.ask_rights(session, id);
                }
            }
        }
        // Only a package installed from a path; a browser pick is gone once installed.
        if row.reloadable && !self.session_only {
            let busy = self.pending.values().any(|ask| matches!(ask, Ask::Reload)).then_some("Another reload is running; wait for it to finish");
            let hint = format!("Install its file {} again, if it changed", row.reload_file.as_deref().unwrap_or_default());
            if button("Reload").enabled(busy).show(ui, t).on_hover_text(hint).clicked() {
                self.reload(session, id);
            }
        }
        if !row.enabled {
            for kept in &row.kept {
                if button(&format!("Roll back to {}", short(kept))).show(ui, t).clicked() {
                    self.change(session, "plugins.rollback", json!({"package_id": id, "digest": kept}), format!("Rolled {id} back."));
                }
            }
        }
        if self.confirm_uninstall.as_deref() != Some(id) {
            if button("Uninstall").look(Look::Danger).show(ui, t).clicked() {
                self.confirm_uninstall = Some(id.to_owned());
            }
        } else if button("Confirm uninstall").look(Look::DangerFinal).show(ui, t).clicked() {
            self.change(session, "plugins.uninstall", json!({"package_id": id}), format!("Uninstalled {id}."));
        }
    }

    /// What granting would allow, with the optional capabilities to tick.
    fn consent_body(&mut self, ui: &mut egui::Ui, session: &mut Session, mut consent: Consent, t: &Tokens) {
        let asks = if consent.required.is_empty() && consent.optional.is_empty() { "It asks for nothing beyond its own work." } else { "It may:" };
        ui.add(egui::Label::new(Role::Name.text(format!("Let {} run? {asks}", consent.package_id), t.text)).wrap());
        for cap in &consent.required {
            controls::standing(ui, t, Icon::Check, t.text, &format!("{} (required)", capability_text(cap)));
        }
        for cap in &consent.optional {
            let mut on = consent.chosen.contains(cap);
            if controls::checkbox(ui, t, &capability_text(cap), &mut on).changed() {
                if on {
                    consent.chosen.insert(cap.clone());
                } else {
                    consent.chosen.remove(cap);
                }
            }
        }
        let network = consent.required.iter().chain(consent.chosen.iter()).any(|c| c == "network");
        if network {
            origin_lines(ui, &consent.origins, consent.key_origins.as_deref(), t);
        }
        if !consent.claims.is_empty() {
            ui.add_space(t.space_s);
            ui.add(egui::Label::new(Role::Label.text("Its publisher says (NodeCraft can't check this):", t.text)).wrap());
            let (first, rest) = consent.claims.split_at_checked(SHOWN_CLAIMS).unwrap_or((&consent.claims, &[]));
            for line in first {
                controls::note(ui, t, line);
            }
            // A package with many models keeps the Grant button in reach.
            if !rest.is_empty() {
                controls::fold(ui, t, "plugin-claims", &format!("{} more", rest.len()), |ui| {
                    for line in rest {
                        controls::note(ui, t, line);
                    }
                });
            }
        }
        self.consent = Some(consent);
        self.answers_here(ui, session, t);
    }

    /// The question the panel asks now, if any: there is one at a time.
    fn question(&self) -> Option<Question> {
        if let Some(consent) = &self.consent {
            return Some(Question { about: consent.package_id.clone(), yes: "Grant", why_not: None });
        }
        let preview = self.preview.as_ref()?;
        Some(Question {
            about: preview.report.get("package_id").and_then(Value::as_str).unwrap_or_default().to_owned(),
            yes: if preview.update { "Update" } else { "Install" },
            why_not: self.checking().then_some("Wait for the check to finish"),
        })
    }

    fn answer(&mut self, session: &mut Session, answer: Option<bool>) {
        match answer {
            Some(true) if self.consent.is_some() => self.grant(session),
            Some(true) => self.install(session),
            Some(false) => (self.consent, self.preview) = (None, None),
            None => {}
        }
    }

    /// The answers under the question itself, in a window too short for a footer.
    fn answers_here(&mut self, ui: &mut egui::Ui, session: &mut Session, t: &Tokens) {
        if crate::floating::has_footer(ui.ctx(), panel_id(), t) {
            return;
        }
        if let Some(question) = self.question() {
            let answer = crate::floating::answers(ui, t, |ui| question.answers(ui, t));
            self.answer(session, answer);
        }
    }

    fn poll_pick(&mut self, ctx: &egui::Context) {
        let Some(picking) = self.picking.take() else { return };
        match picking.poll(ctx) {
            pick::Polled::Waiting(picking) => self.picking = Some(picking),
            pick::Polled::Cancelled => {}
            pick::Polled::Chosen(pick::Chosen::File(name, bytes)) => self.choose_bytes(&name, bytes),
            pick::Polled::Chosen(pick::Chosen::Path(path)) => match path.to_str() {
                Some(path) => {
                    self.location = path.to_owned();
                    self.chosen = None;
                    self.preview = None;
                }
                None => self.notice = Some("That file's path isn't valid UTF-8; move it somewhere with a plainer name.".into()),
            },
            pick::Polled::Failed(message) => self.notice = Some(message),
        }
    }
}

/// Something to say yes or no to: whether to install a file, or to let a package run.
struct Question {
    /// The package it is about.
    about: String,
    yes: &'static str,
    why_not: Option<&'static str>,
}

impl Question {
    /// Its answers in a row laid out from the right, and what they are about. Whether it was yes.
    fn answers(&self, ui: &mut egui::Ui, t: &Tokens) -> Option<bool> {
        let yes = controls::button(self.yes).look(Look::Primary).enabled(self.why_not).show(ui, t).clicked();
        let no = controls::button("Cancel").look(Look::Quiet).show(ui, t).clicked();
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(Role::Hint.text(&self.about, t.text_muted)).truncate());
        });
        yes.then_some(true).or(no.then_some(false))
    }
}

/// A dry run's report: who made the package and what it will do.
fn preview_body(ui: &mut egui::Ui, report: &Value, t: &Tokens) {
    let text = |key: &str| report.get(key).and_then(Value::as_str).unwrap_or_default();
    ui.label(Role::Name.text(format!("{} {}", text("package_id"), text("version")), t.text));
    let key = text("key_id");
    match text("provenance") {
        "verified" => {
            let who = format!("Signed by {} with a key you trust ({key}).", report.get("signed_by").and_then(Value::as_str).unwrap_or(key));
            controls::standing(ui, t, Icon::Success, t.done, &who)
        }
        "unknown_key" => remark(ui, t, Tone::Warning, format!("Signed with a key you don't trust ({key}): nobody you trust vouches for who made it.")),
        _ => remark(ui, t, Tone::Warning, "Not signed: nobody vouches for who made it."),
    };
    controls::note(ui, t, &format!("Licence: {}", text("license")));
    if let Some(replaced) = report.get("replaced").and_then(Value::as_str) {
        controls::note(ui, t, &format!("Replaces the installed version {}.", short(replaced)));
    }
    let registrations = strings(report.get("registrations"));
    if !registrations.is_empty() {
        controls::note(ui, t, &format!("Adds: {}", registrations.join(", ")));
    }
    match report.get("rights") {
        Some(rights) if rights.get("error").is_some() => {
            let why = rights.get("error").and_then(Value::as_str).unwrap_or_default();
            inline_error(ui, t, &format!("It can't be granted the right to run: {why}"));
        }
        Some(rights) => {
            let asks: Vec<String> = strings(rights.get("required"))
                .iter()
                .map(|c| format!("{} (required)", capability_text(c)))
                .chain(strings(rights.get("optional")).iter().map(|c| format!("{} (optional)", capability_text(c))))
                .collect();
            if asks.is_empty() {
                controls::note(ui, t, "It asks for no capabilities.");
            } else {
                let asks = format!("If granted, it may {}.", asks.join("; "));
                ui.add(egui::Label::new(Role::Hint.text(asks, t.text)).wrap());
            }
            let keyed = rights.get("key_origins").map(|k| strings(Some(k)));
            origin_lines(ui, &strings(rights.get("origins")), keyed.as_deref(), t);
        }
        None => {}
    }
    if let Some(delta) = report.get("rights_delta") {
        let added: Vec<String> =
            strings(delta.get("added_capabilities")).iter().map(|c| capability_text(c)).chain(strings(delta.get("added_origins"))).collect();
        if !added.is_empty() {
            remark(ui, t, Tone::Warning, format!("New in this version: {}. It must be granted again.", added.join("; ")));
        }
    }
    for notice in report.get("notice_texts").and_then(Value::as_array).into_iter().flatten().take(MAX_ITEMS) {
        let path = notice.get("path").and_then(Value::as_str).unwrap_or("notice");
        controls::fold(ui, t, ("nodecraft.plugins.notice", path), path, |ui| {
            egui::ScrollArea::vertical().id_salt(("notice", path)).max_height(t.card_width).show(ui, |ui| {
                let text = notice.get("text").and_then(Value::as_str).unwrap_or_default();
                ui.label(egui::RichText::new(text).monospace().size(t.caps_size).color(t.text_muted));
            });
            if notice.get("truncated").and_then(Value::as_bool) == Some(true) {
                controls::note(ui, t, "(cut short; the whole text is in the package)");
            }
        });
    }
}

mod pick {
    use std::{
        future::Future,
        path::PathBuf,
        pin::Pin,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
    };

    /// A file on disk (the desktop), or one read in the browser.
    pub(super) enum Chosen {
        #[cfg_attr(any(test, target_arch = "wasm32"), allow(dead_code, reason = "the browser has no paths; tests pick none"))]
        Path(PathBuf),
        #[cfg_attr(any(test, not(target_arch = "wasm32")), allow(dead_code, reason = "only the browser reads a picked file"))]
        File(String, Vec<u8>),
    }

    type Pick = Pin<Box<dyn Future<Output = Result<Option<Chosen>, String>>>>;

    /// A package file being chosen; the dialog never blocks the frame.
    pub(super) struct Picking(Pick);

    pub(super) enum Polled {
        Waiting(Picking),
        Cancelled,
        Chosen(Chosen),
        Failed(String),
    }

    #[cfg(all(not(test), not(target_arch = "wasm32")))]
    fn choose() -> Pick {
        // Built on the UI thread: AppKit finds its window here.
        let future = rfd::AsyncFileDialog::new().set_title("Choose a plugin package").add_filter("NodeCraft plugin", &["ncraft-plugin"]).pick_file();
        Box::pin(async move { Ok(future.await.map(|file| Chosen::Path(file.path().to_path_buf()))) })
    }

    /// The browser reads the file it is given, refusing one over the package limit unread.
    #[cfg(all(not(test), target_arch = "wasm32"))]
    fn choose() -> Pick {
        Box::pin(async move {
            let picked = crate::app::pick_package(nodecraft_engine::plugin_cmds::package_limit()).await?;
            Ok(picked.map(|(name, bytes)| Chosen::File(name, bytes)))
        })
    }

    /// Tests never open a real dialog: the pick is cancelled.
    #[cfg(test)]
    fn choose() -> Pick {
        Box::pin(std::future::ready(Ok(None)))
    }

    struct Repaint(egui::Context);
    impl Wake for Repaint {
        fn wake(self: Arc<Self>) {
            crate::wake::wake(&self.0);
        }
        fn wake_by_ref(self: &Arc<Self>) {
            crate::wake::wake(&self.0);
        }
    }

    impl Picking {
        pub(super) fn start() -> Self {
            Self(choose())
        }

        pub(super) fn poll(mut self, ctx: &egui::Context) -> Polled {
            let waker = Waker::from(Arc::new(Repaint(ctx.clone())));
            let mut cx = Context::from_waker(&waker);
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.0.as_mut().poll(&mut cx))) {
                Ok(Poll::Pending) => Polled::Waiting(self),
                Ok(Poll::Ready(Ok(None))) => Polled::Cancelled,
                Ok(Poll::Ready(Ok(Some(chosen)))) => Polled::Chosen(chosen),
                Ok(Poll::Ready(Err(message))) => Polled::Failed(message),
                Err(_) => Polled::Failed("The file picker failed; nothing was changed.".into()),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;

/// The addresses a grant covers: where a key is sent, apart from where results only come from
/// (#174 review). Without `keyed` (a host that doesn't say), one list, as before.
fn origin_lines(ui: &mut egui::Ui, origins: &[String], keyed: Option<&[String]>, t: &Tokens) {
    if origins.is_empty() {
        return;
    }
    let Some(keyed) = keyed else {
        controls::note(ui, t, &format!("It may reach: {}", origins.join(", ")));
        return;
    };
    let (sent, others): (Vec<&str>, Vec<&str>) = origins.iter().map(String::as_str).partition(|o| keyed.iter().any(|k| k == o));
    if !sent.is_empty() {
        ui.add(egui::Label::new(Role::Hint.text(format!("It sends your key to: {}", sent.join(", ")), t.text)).wrap());
    }
    if !others.is_empty() {
        controls::note(ui, t, &format!("It downloads results from, without the key: {}", others.join(", ")));
    }
}
