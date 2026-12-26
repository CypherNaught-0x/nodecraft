//! The ComfyUI servers panel in the desktop app (#9, #864): every server with its address, how
//! many jobs it takes at once and its health, one of them the default; a check reads a
//! server's nodes and health with `comfy.nodes.refresh {server}`.
//!
//! Servers are kept in settings (`[[providers.comfyui]]`, `comfyui_default`). Changing or
//! removing one drops only that server's adapter and what was read from it (the node list too
//! when it was the default), then checks it again.
use super::NodeCraftApp;
use crate::controls::{self, Field, Look, MenuRow, Size, Tile};
use crate::icons::Icon;
use crate::stock::StockUi as _;
use crate::theme::Tokens;
use crate::type_roles::Role;
use nodecraft_engine::secrets::Account;
use nodecraft_engine::settings::{ComfyServer, MAX_COMFY_SERVERS, MAX_SERVER_JOBS, ProviderSettings, check_server_name, server_name_for};
use nodecraft_engine::{comfy_server_cmds, comfy_workflow_cmds};
use nodecraft_types::{Error, ErrorKind};
use serde_json::json;

/// The address a local ComfyUI listens on.
const HINT: &str = nodecraft_engine::provider_guide::LOCAL_COMFY;

/// The button that puts [`HINT`] in and checks it.
pub(super) const USE_LOCAL: &str = "Use the server on this computer";

#[derive(Default)]
pub(super) struct ComfyServerPanel {
    pub(super) open: bool,
    /// Each saved server's fields being edited, filled from settings when the panel opens.
    rows: Vec<Row>,
    /// The server being added.
    pub(super) new_name: String,
    pub(super) new_url: String,
    loaded: bool,
}

impl ComfyServerPanel {
    /// Shows the servers of `settings` in the open panel, those that `changed` as they are now. Drafts
    /// in other rows are still the person's edits.
    pub(super) fn follow(&mut self, settings: &ProviderSettings, changed: impl Fn(&str) -> bool) {
        if !self.loaded {
            return;
        }
        let mut rows = std::mem::take(&mut self.rows);
        let row = |server: &ComfyServer| {
            let draft = rows.iter().position(|row| row.name == server.name).filter(|_| !changed(&server.name));
            draft.map_or_else(|| Row::of(server), |at| rows.remove(at))
        };
        self.rows = settings.comfy_servers().into_iter().map(row).collect();
    }
}

/// One server's fields as edited.
#[derive(Clone, Default)]
struct Row {
    name: String,
    url: String,
    cloud: bool,
    /// Jobs at once, as typed; empty for the scheduler's default.
    jobs: String,
    allowed: Allowed,
}

/// What the person lets one server's address have.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Allowed {
    /// Its token, although the address is plain HTTP on a host that isn't local.
    pub(super) insecure: bool,
    /// Their Comfy key, for the partner nodes of the workflows run there.
    pub(super) comfy_key: bool,
}

impl Row {
    fn of(server: &ComfyServer) -> Self {
        Self {
            name: server.name.clone(),
            url: server.url.clone(),
            cloud: server.is_cloud(),
            jobs: server.max_jobs.map(|n| n.to_string()).unwrap_or_default(),
            allowed: Allowed { insecure: server.allow_insecure_token, comfy_key: server.send_comfy_key },
        }
    }
}

/// What a click in the panel asks for.
enum Asked {
    Save(Row),
    Check(String),
    Default(String),
    Remove(String),
    Add,
    AddLocal,
    AddCloud,
}

impl NodeCraftApp {
    pub(super) fn comfy_server_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        if !self.comfy_server.open {
            self.comfy_server.loaded = false;
            return;
        }
        let settings = self.provider_settings();
        let saved: Vec<Row> = settings.comfy_servers().into_iter().map(Row::of).collect();
        if !self.comfy_server.loaded {
            self.comfy_server.rows = saved.clone();
            self.comfy_server.loaded = true;
            // The rows say what their last checks found.
            self.notices.withdraw(&super::notices::Target::Comfy, &mut self.notice);
        }
        let default = settings.default_comfy().map(|server| server.name.clone());
        let waiting = self.comfy_nodes.as_ref().is_some_and(|fetcher| fetcher.is_waiting());
        let nodes = comfy_workflow_cmds::last(&self.session).1;
        let run = self.waits_for_comfy();
        let mut open = true;
        let mut asked = None;
        let width = t.side_panel_width.min(crate::floating::body_width(ctx, t));
        let panel = crate::floating::panel(ctx, "ComfyUI servers", egui::Id::new("nodecraft.comfy_server"), crate::floating::Home::RightTop, t);
        panel.open(&mut open).default_width(width).show(ctx, |ui| {
            let about = "ComfyUI models run on the default server unless a card picks another. Workflows are imported against the default's nodes.";
            controls::note(ui, t, about);
            if let Some(run) = &run {
                controls::standing(ui, t, Icon::Clock, t.text_muted, run);
            }
            if saved.is_empty() {
                controls::note(ui, t, "No server yet. Add one, such as a local ComfyUI, then check it.");
            }
            for (row, kept) in self.comfy_server.rows.iter_mut().zip(&saved) {
                let is_default = default.as_deref() == Some(row.name.as_str());
                let report = comfy_server_cmds::report(&self.session, &row.name);
                let shown = Shown { report, nodes: is_default.then_some(nodes).flatten(), is_default, waiting };
                ui.add_space(t.space_s);
                ui.push_id(&kept.name, |ui| asked = server_row(ui, row, kept, &shown, t).or(asked.take()));
            }
            if saved.len() >= MAX_COMFY_SERVERS {
                return;
            }
            controls::section_head(ui, t, "Add a server", "");
            // Its own row checks it once it is added.
            if !saved.iter().any(|row| is_local(&row.url)) {
                let button = controls::button(USE_LOCAL).show(ui, t);
                if button.on_hover_text(format!("Adds {HINT}, where ComfyUI usually listens, and checks it")).clicked() {
                    asked = Some(Asked::AddLocal);
                }
            }
            Field { label: "New server", empty: Some(HINT), ..Default::default() }.text(ui, t, &mut self.comfy_server.new_url);
            let name = server_name_for(&self.comfy_server.new_url);
            Field { label: "Name", empty: Some(&name), ..Default::default() }.text(ui, t, &mut self.comfy_server.new_name);
            crate::floating::answers(ui, t, |ui| {
                let why_not = self.comfy_server.new_url.trim().is_empty().then_some("Type its address first");
                if controls::button("Add and check").look(Look::Primary).enabled(why_not).show(ui, t).clicked() {
                    asked = Some(Asked::Add);
                }
                let cloud = controls::button("Add Comfy Cloud").show(ui, t);
                if cloud.on_hover_text("Hosted workflows with the comfy-cloud key; GPU usage has an unknown price before running").clicked() {
                    asked = Some(Asked::AddCloud);
                }
            });
        });
        self.comfy_server.open &= open;
        let done = match asked {
            Some(Asked::Save(row)) => self.save_comfy_server(&row.name, &row.url, &row.jobs, row.allowed),
            Some(Asked::Check(name)) => self.check_comfy_server(&name),
            Some(Asked::Default(name)) => self.default_comfy_server(&name),
            Some(Asked::Remove(name)) => self.remove_comfy_server(&name),
            Some(Asked::Add) => {
                let url = self.comfy_server.new_url.clone();
                let typed = self.comfy_server.new_name.trim().to_owned();
                let name = if typed.is_empty() { server_name_for(&url) } else { typed };
                self.add_comfy_server(&name, &url, "")
            }
            Some(Asked::AddLocal) => self.add_local_comfy(),
            Some(Asked::AddCloud) => {
                let typed = self.comfy_server.new_name.trim();
                let name = if typed.is_empty() { "Comfy Cloud".to_owned() } else { typed.to_owned() };
                self.add_comfy_cloud(&name)
            }
            None => Ok(()),
        };
        if let Err(error) = done {
            self.notice = self.notices.error(error.message);
        }
    }

    /// Adds the server `name` at `url`, taking `jobs` at once (empty for the default), and checks
    /// it. The first server added is the default.
    pub(super) fn add_comfy_server(&mut self, name: &str, url: &str, jobs: &str) -> Result<(), Error> {
        self.add_comfy_profile(server_from(name, url, jobs)?)
    }

    /// Adds the server ComfyUI usually is on this computer, and checks it. What was typed for another
    /// one stays.
    fn add_local_comfy(&mut self) -> Result<(), Error> {
        let settings = self.provider_settings();
        let typed = (std::mem::take(&mut self.comfy_server.new_name), std::mem::take(&mut self.comfy_server.new_url));
        let taken = |name: &str| settings.comfyui.iter().any(|kept| kept.name == name);
        let names = ["This computer".to_owned(), server_name_for(HINT)];
        let name = names.into_iter().find(|name| !taken(name)).unwrap_or_default();
        let done = self.add_comfy_server(&name, HINT, "");
        (self.comfy_server.new_name, self.comfy_server.new_url) = typed;
        done
    }

    pub(super) fn add_comfy_cloud(&mut self, name: &str) -> Result<(), Error> {
        check_server_name(name).map_err(|why| Error::new(ErrorKind::InvalidInput, why))?;
        self.add_comfy_profile(ComfyServer::cloud(name))
    }

    fn add_comfy_profile(&mut self, server: ComfyServer) -> Result<(), Error> {
        let name = server.name.clone();
        let name = name.as_str();
        let mut settings = self.provider_settings();
        if settings.comfy_server(name).is_some() || settings.comfyui.iter().any(|kept| kept.name == name) {
            return Err(Error::new(ErrorKind::Conflict, format!("there's already a ComfyUI server called “{name}”")));
        }
        if settings.comfyui.len() >= MAX_COMFY_SERVERS {
            return Err(Error::new(ErrorKind::Budget, format!("NodeCraft keeps at most {MAX_COMFY_SERVERS} ComfyUI servers")));
        }
        let was_default = settings.default_comfy().map(|server| server.name.clone());
        settings.comfyui.push(server);
        if was_default.is_none() {
            settings.comfyui_default = Some(name.to_owned());
        }
        self.keep_comfy_servers(&settings, name, false)?;
        self.comfy_server.new_name.clear();
        self.comfy_server.new_url.clear();
        self.followup_comfy_server(Some(name))
    }

    /// Saves a changed address, job cap or permissions for the server `name`, then
    /// checks it. Only its own adapter and what was read from it are dropped.
    pub(super) fn save_comfy_server(&mut self, name: &str, url: &str, jobs: &str, allowed: Allowed) -> Result<(), Error> {
        let mut server = server_from(name, url, jobs)?;
        // Kept only where it means something, so a later address starts without it.
        server.allow_insecure_token = allowed.insecure && comfy_workflow_cmds::token_in_clear(&server.url);
        server.send_comfy_key = allowed.comfy_key && comfy_workflow_cmds::may_have_comfy_key(&server.url);
        let mut settings = self.provider_settings();
        let was_default = settings.default_comfy().is_some_and(|kept| kept.name == name);
        let Some(kept) = settings.comfyui.iter_mut().find(|kept| kept.name == name) else {
            return Err(Error::new(ErrorKind::NotFound, format!("there's no ComfyUI server called “{name}”")));
        };
        if kept.is_cloud() {
            if url.trim() != nodecraft_providers::comfy_cloud::ORIGIN {
                return Err(Error::new(ErrorKind::InvalidInput, "the Comfy Cloud profile has a fixed address"));
            }
            server.backend = nodecraft_engine::settings::ComfyBackend::Cloud;
        }
        *kept = server;
        self.keep_comfy_servers(&settings, name, was_default)?;
        self.followup_comfy_server(Some(name))
    }

    /// Makes `name` the default server, and reads its nodes, which workflows are imported against.
    pub(super) fn default_comfy_server(&mut self, name: &str) -> Result<(), Error> {
        let mut settings = self.provider_settings();
        if settings.comfy_server(name).is_none() {
            return Err(Error::new(ErrorKind::NotFound, format!("there's no ComfyUI server called “{name}”")));
        }
        settings.comfyui_default = Some(name.to_owned());
        self.save_providers(&settings)?;
        // Cards that follow the default are routed again, a waiting one included.
        if let Some(runs) = &mut self.runs {
            runs.forget_comfy_server(&mut self.session, name, &settings)?;
        }
        // The node list was the old default's; its health stays in its row.
        comfy_workflow_cmds::forget(&mut self.session);
        if let Some(fetcher) = &mut self.comfy_nodes {
            fetcher.abandon();
        }
        self.followup_comfy_server(Some(name))
    }

    /// Removes the server `name`; cards that picked it follow the default.
    pub(super) fn remove_comfy_server(&mut self, name: &str) -> Result<(), Error> {
        let mut settings = self.provider_settings();
        let was_default = settings.default_comfy().is_some_and(|kept| kept.name == name);
        settings.comfyui.retain(|kept| kept.name != name);
        if was_default {
            settings.comfyui_default = settings.comfy_servers().first().map(|server| server.name.clone());
        }
        self.keep_comfy_servers(&settings, name, was_default)?;
        if was_default && settings.default_comfy().is_some() {
            return self.followup_comfy_server(None);
        }
        Ok(())
    }

    /// Reads the nodes and health of the server `name`.
    pub(super) fn check_comfy_server(&mut self, name: &str) -> Result<(), Error> {
        self.session.dispatch("comfy.nodes.refresh", &json!({"server": name})).map(|_| ())
    }

    /// Queues a panel mutation's follow-up behind another server's running check.
    fn followup_comfy_server(&mut self, server: Option<&str>) -> Result<(), Error> {
        if let Some(fetcher) = &mut self.comfy_nodes {
            fetcher.allow_followup(true);
        }
        let result = self.session.dispatch("comfy.nodes.refresh", &json!({"server": server})).map(|_| ());
        if let Some(fetcher) = &mut self.comfy_nodes {
            fetcher.allow_followup(false);
        }
        result
    }

    /// Saves `settings`, in which the server `changed` was added, edited or removed, and drops
    /// that server's adapter and what was read from it.
    fn keep_comfy_servers(&mut self, settings: &ProviderSettings, changed: &str, was_default: bool) -> Result<(), Error> {
        self.save_providers(settings)?;
        if let Some(runs) = &mut self.runs {
            runs.forget_comfy_server(&mut self.session, changed, settings)?;
        }
        // A read of the old server still running is dropped; another server's carries on.
        if let Some(fetcher) = &mut self.comfy_nodes {
            fetcher.abandon_for(changed, was_default);
        }
        comfy_server_cmds::forget(&mut self.session, changed, was_default);
        self.comfy_server.follow(settings, |name| name == changed);
        Ok(())
    }

    /// Writes the ComfyUI servers of `settings` to the settings file.
    fn save_providers(&mut self, settings: &ProviderSettings) -> Result<(), Error> {
        let Some(store) = &mut self.store else {
            return Err(Error::new(ErrorKind::Unsupported, "settings can't be saved here, so ComfyUI servers can't be changed"));
        };
        if store.is_read_only() {
            return Err(Error::new(ErrorKind::Unsupported, "the settings file is read-only, so ComfyUI servers can't be changed"));
        }
        store.update(|saved| {
            saved.providers.comfyui = settings.comfyui.clone();
            saved.providers.comfyui_default = settings.comfyui_default.clone();
        });
        Ok(())
    }
}

/// What is known about a server beside its fields.
struct Shown<'a> {
    report: Option<&'a comfy_workflow_cmds::Report>,
    /// How many node types it has, for the default server.
    nodes: Option<usize>,
    is_default: bool,
    /// A check is on its way.
    waiting: bool,
}

/// One server: how it is, its fields, and what can be done with it.
fn server_row(ui: &mut egui::Ui, row: &mut Row, kept: &Row, shown: &Shown<'_>, t: &Tokens) -> Option<Asked> {
    let mut asked = None;
    controls::entry(ui, t, Tile::Kind(if row.cloud { Icon::Cloud } else { Icon::Server }, t.text_muted), 0.0, |ui| {
        ui.horizontal(|ui| {
            ui.label(Role::Name.text(&row.name, t.text));
            if shown.is_default {
                ui.label(Role::Hint.text("default", t.text_muted));
            }
        });
        status(ui, t, shown.report, shown.nodes);
        ui.add_space(t.space_s);
        ui.spacing_mut().item_spacing.y = t.space_s;
        if row.cloud {
            controls::note(ui, t, "Comfy Cloud · hosted GPU");
            controls::note(ui, t, &row.url);
            controls::note(ui, t, "GPU usage is billed. The amount is unknown before a run; finite budgets block it.");
        } else {
            let address = Field { label: "Address", empty: Some(HINT), ..Default::default() }.text(ui, t, &mut row.url);
            // What was allowed for one address isn't for another.
            if address.changed() {
                row.allowed = Allowed::default();
            }
            super::server_token::insecure_token(ui, t, row.url.trim(), &mut row.allowed.insecure);
            partner_nodes(ui, t, row.url.trim(), &mut row.allowed.comfy_key);
        }
        let jobs = Field { label: "Jobs at once", hint: Some("Over all your runs; one for a single GPU."), empty: Some("4"), ..Default::default() };
        jobs.text(ui, t, &mut row.jobs);
        if kept.cloud {
            controls::note(ui, t, "Add your Comfy API key in API keys, comfy-cloud.");
        } else if let Ok(account) = Account::server("comfyui", kept.url.trim()) {
            controls::note(ui, t, &format!("A token, if it asks for one: API keys, {}.", account.as_str()));
        }
        controls::entry_buttons(ui, t, |ui| {
            let button = |text| controls::button(text).size(Size::Card);
            let edited = row.url.trim() != kept.url.trim() || row.jobs.trim() != kept.jobs.trim() || row.allowed != kept.allowed;
            let label = if edited {
                "Save and check"
            } else if shown.waiting {
                "Checking…"
            } else {
                "Check"
            };
            let why_not = (!edited && shown.waiting).then_some("Checking; wait for the server to answer");
            if button(label).enabled(why_not).show(ui, t).on_hover_text(format!("Check {}", row.name)).clicked() {
                asked = Some(if edited { Asked::Save(row.clone()) } else { Asked::Check(row.name.clone()) });
            }
            if !shown.is_default && button("Make default").show(ui, t).clicked() {
                asked = Some(Asked::Default(row.name.clone()));
            }
            if button("Remove").look(Look::Danger).show(ui, t).on_hover_text(format!("Remove {}", row.name)).clicked() {
                asked = Some(Asked::Remove(row.name.clone()));
            }
        });
    });
    asked
}

/// The ComfyUI servers a card menu offers: every server's name, and the default's.
pub(super) struct ServerChoices {
    names: Vec<String>,
    default: Option<String>,
}

impl ServerChoices {
    pub(super) fn of(settings: &ProviderSettings) -> Self {
        Self {
            names: settings.comfy_servers().into_iter().map(|server| server.name.clone()).collect(),
            default: settings.default_comfy().map(|server| server.name.clone()),
        }
    }
}

/// The "ComfyUI server" submenu of a card whose model runs on ComfyUI, when there's a server to
/// pick: returns the choice clicked, a server's name or `None` to follow the default.
pub(super) fn card_menu(
    ui: &mut egui::Ui,
    node: &nodecraft_graph::Node,
    catalog: Option<&nodecraft_engine::generation_catalog::GenerationCatalog>,
    choices: &ServerChoices,
    t: &Tokens,
) -> Option<Option<String>> {
    if choices.names.is_empty() || !catalog.is_some_and(|catalog| comfy_server_cmds::runs_on_comfy(catalog, node)) {
        return None;
    }
    let picked = match node.config.get(nodecraft_engine::provider_setup::COMFY_SERVER_CONFIG) {
        Some(nodecraft_types::Value::Text(name)) if choices.names.contains(name) => Some(name.as_str()),
        _ => None,
    };
    let mut chosen = None;
    ui.submenu(Icon::Server, "ComfyUI server", t.file_menu_width, |ui| {
        let default = choices.default.as_deref().map_or_else(|| "Default server".to_owned(), |name| format!("Default ({name})"));
        let row = |name, chosen| MenuRow { name, chosen: Some(chosen), ..Default::default() };
        if row(&default, picked.is_none()).show(ui, t).on_hover_text("Run on whichever server is the default").clicked() {
            chosen = Some(None);
        }
        for name in &choices.names {
            if row(name, picked == Some(name.as_str())).show(ui, t).clicked() {
                chosen = Some(Some(name.clone()));
            }
        }
        if chosen.is_some() {
            ui.close();
        }
    });
    chosen
}

impl NodeCraftApp {
    /// Runs the card `id` on the ComfyUI server `server`, or the default with `None`.
    pub(super) fn use_comfy_server(&mut self, id: nodecraft_types::NodeId, server: Option<String>) -> Result<(), Error> {
        self.session.dispatch("comfy.server.use", &json!({"canvas": self.canvas, "id": id, "server": server})).map(|_| ())
    }
}

/// Whether `url` is where ComfyUI usually listens on this computer.
fn is_local(url: &str) -> bool {
    let url = url.trim().trim_end_matches('/');
    url == HINT || url == "http://localhost:8188"
}

/// A server from what was typed: a good name, an address, and a job cap that's empty or 1–16.
fn server_from(name: &str, url: &str, jobs: &str) -> Result<ComfyServer, Error> {
    check_server_name(name).map_err(|why| Error::new(ErrorKind::InvalidInput, why))?;
    let Some(url) = comfy_workflow_cmds::check_url(url)? else {
        return Err(Error::new(ErrorKind::InvalidInput, "a ComfyUI server needs an address"));
    };
    let max_jobs = match jobs.trim() {
        "" => None,
        typed => match typed.parse::<u32>() {
            Ok(n) if (1..=MAX_SERVER_JOBS).contains(&n) => Some(n),
            _ => return Err(Error::new(ErrorKind::InvalidInput, format!("jobs at once is a whole number from 1 to {MAX_SERVER_JOBS}"))),
        },
    };
    Ok(ComfyServer { max_jobs, ..ComfyServer::new(name, &url) })
}

/// The choice to pay for partner nodes on the server at `url` with the person's Comfy key, and
/// what that means. An address the key is never sent to has no choice.
fn partner_nodes(ui: &mut egui::Ui, t: &Tokens, url: &str, allow: &mut bool) {
    if !comfy_workflow_cmds::may_have_comfy_key(url) {
        return;
    }
    controls::checkbox(ui, t, "Send my Comfy key for partner nodes", allow).on_hover_text(
        "Partner nodes run on paid services and need a Comfy account key. It's sent only with workflows that hold one, and whoever runs the server can read it",
    );
    if *allow {
        crate::feedback::remark(
            ui,
            t,
            crate::feedback::Tone::Warning,
            "Partner nodes spend your comfy.org credits, at a price NodeCraft can't tell before a run. Whoever runs this server can read the key. \
             It's the comfy-cloud key in API keys.",
        );
    }
}

/// What the last check of a server found; `nodes` is the default's node list.
fn status(ui: &mut egui::Ui, t: &Tokens, report: Option<&comfy_workflow_cmds::Report>, nodes: Option<usize>) {
    let Some(report) = report else {
        controls::note(ui, t, "Not checked yet.");
        return;
    };
    if let Some(error) = &report.error {
        controls::standing(ui, t, Icon::Error, t.danger, &format!("Check failed: {error}"));
    } else if let Some(health) = &report.server {
        controls::standing(ui, t, Icon::Success, t.done, &health.summary());
    } else {
        controls::standing(ui, t, Icon::Success, t.done, "Reached; it didn't report its version or devices.");
    }
    if let Some(nodes) = nodes {
        controls::note(ui, t, &format!("{nodes} node type{} read; workflows can be imported.", if nodes == 1 { "" } else { "s" }));
    }
}

#[cfg(test)]
pub(in crate::app) mod tests;
