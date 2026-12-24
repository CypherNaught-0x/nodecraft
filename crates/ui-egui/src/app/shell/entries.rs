//! Everything the bars, the rail and the project menu open: one list, whatever place each has in
//! a window of this size.
use super::super::*;
use super::{Room, run_bar::Fold};
use crate::icons::Icon;
use nodecraft_engine::shell_view_cmds::View;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Entry {
    File,
    Tags,
    Add,
    Search,
    Techniques,
    Elements,
    Sheets,
    Comments,
    Agent,
    Queue,
    Share,
    /// Everything that changed runs, once its price is confirmed.
    Run,
    Budgets,
    Spending,
    Versions,
    #[cfg(not(target_arch = "wasm32"))]
    BackUp,
    #[cfg(not(target_arch = "wasm32"))]
    RestoreBackup,
    #[cfg(not(target_arch = "wasm32"))]
    RecoveryCopies,
    Keys,
    #[cfg(not(target_arch = "wasm32"))]
    Comfy,
    Providers,
    Automation,
    Plugins,
    Settings,
    Shortcuts,
}

/// Where an entry stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Place {
    /// The project bar itself.
    Project,
    Rail,
    /// The bar at the right.
    Actions,
    Menu(Group),
}

/// The parts of the project menu that hold entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Group {
    /// Below the ways to save.
    File,
    /// **Copies and backups**, a menu of its own: what is needed rarely.
    #[cfg(not(target_arch = "wasm32"))]
    Copies,
    /// The rail's and the run bar's, in a window too small for them.
    Tools,
    Setup,
    /// What the canvas shows, before the submenu for how it looks.
    View,
    Help,
}

impl Entry {
    pub(in crate::app) fn icon(self) -> Icon {
        match self {
            Self::File => Icon::File,
            Self::Tags => Icon::Tag,
            Self::Add => Icon::Plus,
            Self::Search => Icon::Search,
            Self::Techniques => Icon::Technique,
            Self::Elements => Icon::Elements,
            Self::Sheets => Icon::Canvas,
            Self::Comments => Icon::Comments,
            Self::Agent => Icon::Agent,
            Self::Queue => Icon::Queue,
            Self::Share => Icon::Share,
            Self::Run => Icon::Play,
            Self::Budgets => Icon::Wallet,
            Self::Spending => Icon::Chart,
            Self::Versions => Icon::Clock,
            #[cfg(not(target_arch = "wasm32"))]
            Self::BackUp => Icon::Lock,
            #[cfg(not(target_arch = "wasm32"))]
            Self::RestoreBackup => Icon::Open,
            #[cfg(not(target_arch = "wasm32"))]
            Self::RecoveryCopies => Icon::Retry,
            Self::Keys => Icon::Key,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Comfy => Icon::Server,
            Self::Providers => Icon::Cloud,
            Self::Automation => Icon::Plug,
            Self::Plugins => Icon::Plugin,
            Self::Settings => Icon::Sliders,
            Self::Shortcuts => Icon::Keyboard,
        }
    }

    pub(in crate::app) fn label(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Tags => "Tag filter",
            Self::Add => "+ Add card",
            Self::Search => "Search",
            Self::Techniques => "Techniques",
            Self::Elements => "Elements",
            Self::Sheets => "Canvases",
            Self::Comments => "Comments",
            Self::Agent => "Agent",
            Self::Queue => "Queue",
            Self::Share => "Share",
            Self::Run => "Run changed",
            Self::Budgets => "Budgets",
            Self::Spending => "Spending",
            Self::Versions => "Versions…",
            #[cfg(not(target_arch = "wasm32"))]
            Self::BackUp => "Back up…",
            #[cfg(not(target_arch = "wasm32"))]
            Self::RestoreBackup => "Restore a backup…",
            #[cfg(not(target_arch = "wasm32"))]
            Self::RecoveryCopies => "Recovery copies…",
            Self::Keys => "API keys",
            #[cfg(not(target_arch = "wasm32"))]
            Self::Comfy => "ComfyUI",
            Self::Providers => "Providers",
            Self::Automation => "Automation",
            Self::Plugins => "Plugins",
            Self::Settings => "Settings",
            Self::Shortcuts => "Keyboard shortcuts",
        }
    }

    fn place(self, room: Room, fold: Fold) -> Place {
        match self {
            Self::File => Place::Project,
            Self::Add => Place::Rail,
            Self::Search | Self::Techniques | Self::Elements | Self::Sheets | Self::Comments | Self::Agent => {
                if room == Room::Tiny {
                    Place::Menu(Group::Tools)
                } else {
                    Place::Rail
                }
            }
            Self::Run => Place::Actions,
            Self::Queue | Self::Share if fold >= Fold::Few => Place::Menu(Group::Tools),
            Self::Queue | Self::Share => Place::Actions,
            Self::Versions => Place::Menu(Group::File),
            #[cfg(not(target_arch = "wasm32"))]
            Self::BackUp | Self::RestoreBackup | Self::RecoveryCopies => Place::Menu(Group::Copies),
            Self::Tags => Place::Menu(Group::View),
            Self::Shortcuts => Place::Menu(Group::Help),
            _ => Place::Menu(Group::Setup),
        }
    }
}

/// An entry as it is now.
pub(in crate::app) struct Control {
    pub entry: Entry,
    pub enabled: bool,
    /// It is off only while something else has the input, so it isn't dimmed.
    pub waits: bool,
    /// What it opens is open.
    pub active: bool,
    /// A few words that belong beside its name: how many jobs, how many matches, how full.
    pub badge: Option<String>,
    /// What runs and what waits for a decision, in words: it keeps the entry in the bar at every size.
    pub under_way: Option<String>,
    pub hint: String,
}

impl Control {
    /// Where it stands in a window of this size, whose run bar says as much as `fold`. What runs and
    /// what waits for a decision is in the bar at every size.
    pub fn place(&self, room: Room, fold: Fold) -> Place {
        if self.under_way.is_some() { Place::Actions } else { self.entry.place(room, fold) }
    }

    /// Whether the project menu lists it in `group`. One that only stays in the bar for what is under
    /// way is there as well: the bar may have no room for the number.
    pub fn listed(&self, room: Room, fold: Fold, group: Group) -> bool {
        self.entry.place(room, fold) == Place::Menu(group)
    }

    /// Draws the entry's control as `add` makes it, which is told whether to look switched off. Its
    /// hint explains it whether or not it can be used now (#1113).
    pub fn gate(&self, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui, bool) -> egui::Response) -> egui::Response {
        if self.enabled {
            return add(ui, false);
        }
        crate::stock::waiting(ui, true, |ui| ui.add_enabled_ui(false, |ui| add(ui, !self.waits)).inner)
    }

    pub fn hinted(&self, response: egui::Response) -> egui::Response {
        response.on_hover_text(&self.hint).on_disabled_hover_text(&self.hint)
    }

    /// What a screen reader hears: the shortcut, the count and the warning are in it.
    pub fn name(&self, ctx: &egui::Context) -> String {
        let label = self.entry.label();
        match (self.entry, &self.badge) {
            (Entry::Search, _) => crate::shortcut::with_shortcut(ctx, label, "Command+F"),
            (Entry::Settings, _) => crate::shortcut::with_shortcut(ctx, label, "Command+,"),
            (Entry::Run, _) => crate::shortcut::with_shortcut(ctx, label, "Command+Enter"),
            (Entry::Queue, Some(badge)) => format!("{label} ({badge})"),
            (Entry::File, Some(badge)) => format!("{label} (storage {badge})"),
            _ => label.to_owned(),
        }
    }
}

impl NodeCraftApp {
    pub(in crate::app) fn shell_entries(&mut self, ctx: &egui::Context) -> Vec<Control> {
        use Entry::*;
        let sheet = self.on_sheet();
        let search = self.search_context(ctx);
        let comments = self.discussion_context(ctx, None);
        let queue = self.queue_label();
        let queue_badge = queue.as_deref().and_then(|label| label.strip_prefix("Queue (")).and_then(|label| label.strip_suffix(')')).map(str::to_owned);
        let shell_enabled =
            self.palette.is_none() && self.turn_into.is_none() && self.model_choice.is_none() && !self.model_frame_owned && !egui::Popup::is_any_open(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        let (file_enabled, file_open) =
            (self.recovery.is_none() && self.files.idle() && self.model_choice.is_none() && !self.model_frame_owned, self.files.menu_open());
        #[cfg(target_arch = "wasm32")]
        let (file_enabled, file_open) = (!self.web_files.blocking() && self.model_choice.is_none() && !self.model_frame_owned, self.web_files.menu_open);
        // Its answer may replace the project the run would be quoted on.
        #[cfg(not(target_arch = "wasm32"))]
        let recovering = self.recovery.is_some();
        #[cfg(target_arch = "wasm32")]
        let recovering = self.web_recovery_owns_input();
        let storage = self.storage_nearly_full();
        let storage_badge = storage.map(|percent| format!("{percent}% full"));
        let file_hint = storage.map_or_else(
            || "Open, save and set up; finish a save or open first".to_owned(),
            |percent| format!("This project's storage is {percent}% full. Choose Project storage… in this menu to see what makes room."),
        );
        let tags = self.tag_context(ctx);
        let tag_badge = tags.active.then(|| match tags.matches {
            1 => "1 match".to_owned(),
            matches => format!("{matches} matches"),
        });
        let adds = !sheet && self.can_add_nodes();
        let mut entries = vec![
            (File, file_enabled, file_open, storage_badge, file_hint),
            (
                Tags,
                !sheet && tags.viewport_available && !tags.blocked,
                tags.open,
                tag_badge,
                "Highlight the cards with chosen tags on this canvas; finish any active editor or gesture first".to_owned(),
            ),
            (
                Add,
                adds,
                false,
                None,
                if sheet {
                    "Open a canvas to add cards".to_owned()
                } else if adds {
                    crate::shortcut::with_shortcut(ctx, "Open the quick-add palette in the middle of the canvas", "Command+K")
                } else {
                    "You can look at this project but not change it".to_owned()
                },
            ),
            (
                Search,
                !sheet && search.viewport_available && !search.blocked,
                self.search.open,
                None,
                "Search this canvas; finish any active editor or gesture first".to_owned(),
            ),
            (Techniques, true, self.library.open, None, "Place a published technique or keep one in the library".to_owned()),
            (
                Elements,
                self.session.enabled("library.elements", &json!({})).is_ok(),
                self.element_library.open,
                None,
                "Place an Element saved in the library".to_owned(),
            ),
            (Sheets, true, self.sheet.open, None, "Open, add, rename or remove this project's canvases and sheets".to_owned()),
            (Comments, !sheet && !comments.blocked, self.comments.open, None, "Discussions pinned to this canvas".to_owned()),
        ];
        if let Some(open) = self.agent_open() {
            entries.push((Agent, true, open, None, crate::shortcut::with_shortcut(ctx, "Show or hide the agent", "Command+/")));
        }
        entries.extend([
            (Queue, queue.is_some(), self.queue_open, queue_badge, "Every job: status, provider, cost, cancel and retry".to_owned()),
            (
                Share,
                self.sharing.is_some(),
                self.sharing.as_ref().is_some_and(|sharing| sharing.panel.open),
                None,
                self.sharing.as_ref().map_or_else(|| "Live sharing is unavailable in this host".to_owned(), |sharing| sharing.chip()),
            ),
        ]);
        if !sheet {
            // What is being written only reaches the document as the button is pressed, and then there is
            // something to run.
            let written = *self.prices.changed() == super::changed_price::Changed::Nothing && self.editors.values().any(EditorState::has_uncommitted);
            let why = self.prices.changed().why_not().filter(|_| !written).map(str::to_owned);
            let hint = "Run every card whose result is missing or out of date. It shows the price and asks first".to_owned();
            entries.push((Run, why.is_none() && !recovering, false, None, why.unwrap_or(hint)));
        }
        entries.extend([(Versions, true, self.versions.open, None, "Keep the project as it is under a name, and go back to an earlier state".to_owned())]);
        #[cfg(not(target_arch = "wasm32"))]
        entries.extend([
            (BackUp, true, false, None, "The project and your libraries in one protected file".to_owned()),
            (RestoreBackup, true, false, None, "Take a project and libraries out of a backup, beside what you have".to_owned()),
            (RecoveryCopies, true, false, None, "Unsaved work NodeCraft kept when it ended unexpectedly".to_owned()),
        ]);
        entries.extend([
            (Budgets, true, self.budgets.open, None, "The most runs may spend per call, per session and in total".to_owned()),
            (Spending, true, self.spending.open(), None, "What jobs cost: by day, model, provider and project".to_owned()),
            (Keys, true, self.keys.open, None, "Add, check and remove provider keys".to_owned()),
        ]);
        #[cfg(not(target_arch = "wasm32"))]
        entries.push((Comfy, self.comfy_nodes.is_some(), self.comfy_server.open, None, "Set up ComfyUI servers, check them and read their nodes".to_owned()));
        if let Some(providers) = &self.browser_providers {
            entries.push((Providers, true, providers.open, None, "ComfyUI and LiteLLM server addresses for this site".to_owned()));
        }
        if self.automation.installed() {
            entries.push((Automation, true, self.automation.open, None, "Let AI agents on this computer connect over MCP".to_owned()));
        }
        entries.extend([
            (
                Plugins,
                self.session.enabled("plugins.list", &json!({})).is_ok(),
                self.plugin_panel.open,
                None,
                "Install, enable and grant plugin packages".to_owned(),
            ),
            (Settings, true, self.settings.open, None, "Theme, scrolling, updates and media tools".to_owned()),
            (Shortcuts, true, self.shortcuts_open, None, "Every key and what it does".to_owned()),
        ]);
        let busy = |entry: Entry| match entry {
            File => !file_enabled,
            Tags => !sheet && tags.viewport_available && tags.blocked,
            Search => !sheet && search.viewport_available && search.blocked,
            Comments => !sheet && comments.blocked,
            _ => false,
        };
        let mut under_way = self.under_way().words();
        entries
            .into_iter()
            .map(|(entry, enabled, active, badge, hint)| Control {
                entry,
                enabled: enabled && shell_enabled,
                waits: busy(entry) || (enabled && !shell_enabled),
                active,
                badge,
                under_way: if entry == Queue { under_way.take() } else { None },
                hint,
            })
            .collect()
    }

    /// Opens what an entry stands for, or closes it when it is open.
    pub(in crate::app) fn open_entry(&mut self, entry: Entry, ctx: &egui::Context) {
        match entry {
            #[cfg(not(target_arch = "wasm32"))]
            Entry::File => self.toggle_file_menu(ctx),
            #[cfg(target_arch = "wasm32")]
            Entry::File => self.web_files.menu_open = !self.web_files.menu_was_open,
            Entry::Tags => {
                let id = if self.tag_filter.open { "canvas.tag_filter_close" } else { "canvas.tag_filter_open" };
                if let Err(error) = self.dispatch_tag_filter(ctx, id, &json!({})) {
                    self.notice = self.notices.error(error.message);
                }
            }
            Entry::Add => self.open_palette_in_middle(self.viewport),
            Entry::Sheets => self.sheet.open = !self.sheet.open,
            Entry::Techniques => self.toggle_techniques(),
            Entry::Elements => self.toggle_elements(),
            Entry::Agent => self.shell.agent_asked = true,
            Entry::Queue => self.queue_open = !self.queue_open,
            Entry::Share => {
                if let Some(sharing) = &mut self.sharing {
                    sharing.panel.open = !sharing.panel.open;
                }
            }
            Entry::Run => self.shell.run_asked = Some(0),
            Entry::Budgets => {
                if self.budgets.open {
                    self.budgets.open = false;
                } else {
                    self.budgets.open();
                }
            }
            Entry::Spending => self.spending.toggle(),
            Entry::Versions => self.versions.toggle(),
            #[cfg(not(target_arch = "wasm32"))]
            Entry::BackUp => self.open_back_up(),
            #[cfg(not(target_arch = "wasm32"))]
            Entry::RestoreBackup => self.open_restore_backup(),
            #[cfg(not(target_arch = "wasm32"))]
            Entry::RecoveryCopies => self.open_recovery_window(ctx),
            Entry::Keys => self.keys.open = !self.keys.open,
            #[cfg(not(target_arch = "wasm32"))]
            Entry::Comfy => self.comfy_server.open = !self.comfy_server.open,
            Entry::Providers => {
                if let Some(providers) = &mut self.browser_providers {
                    providers.open = !providers.open;
                }
            }
            Entry::Automation => self.automation.open = !self.automation.open,
            Entry::Plugins => self.plugin_panel.open = !self.plugin_panel.open,
            Entry::Settings => self.settings.open = !self.settings.open,
            Entry::Search => {
                self.search_focus_pending = true;
                if let Err(error) = self.dispatch_search(ctx, "canvas.search_open", &json!({})) {
                    self.search_focus_pending = false;
                    self.notice = self.notices.error(error.message);
                }
            }
            Entry::Comments => {
                if let Err(error) = self.dispatch_comments(ctx, "canvas.comments_toggle", &json!({})) {
                    self.notice = self.notices.error(error.message);
                }
            }
            Entry::Shortcuts => self.shortcuts_open = !self.shortcuts_open,
        }
        ctx.request_repaint();
    }

    /// Opens what a `view.*` command asked for. Unlike an entry, a command never closes it, except
    /// for the agent, whose command shows or hides it as its key does.
    pub(in crate::app) fn open_view(&mut self, view: View, ctx: &egui::Context) {
        let entry = match view {
            View::Palette if self.on_sheet() => {
                self.notice = self.notices.warning("Open a canvas to add cards or run its commands.");
                return;
            }
            View::Palette => Entry::Add,
            View::Shortcuts => Entry::Shortcuts,
            View::ProjectMenu => Entry::File,
            View::Sheets => Entry::Sheets,
            View::Techniques => Entry::Techniques,
            View::Elements => Entry::Elements,
            // It is about the selected card, so its button is in that card's toolbar.
            View::App => {
                match self.selected_technique() {
                    Some(node) if self.app_mode.is_none() => self.open_app_mode(node),
                    Some(_) => {}
                    None => self.notice = self.notices.warning(SELECT_TECHNIQUE),
                }
                ctx.request_repaint();
                return;
            }
            View::Queue => Entry::Queue,
            View::Share => Entry::Share,
            View::Budgets => Entry::Budgets,
            View::Spending => Entry::Spending,
            View::Versions => Entry::Versions,
            // About the selected card's result, so its ways in are where results are.
            View::Details => {
                self.open_details(None);
                ctx.request_repaint();
                return;
            }
            View::Viewer => {
                self.view_selected();
                ctx.request_repaint();
                return;
            }
            View::ApiKeys => Entry::Keys,
            #[cfg(not(target_arch = "wasm32"))]
            View::Comfy => Entry::Comfy,
            #[cfg(target_arch = "wasm32")]
            View::Comfy => return,
            View::Providers => Entry::Providers,
            View::Automation => Entry::Automation,
            View::Plugins => Entry::Plugins,
            View::Settings => Entry::Settings,
            View::Agent => Entry::Agent,
        };
        let state = self
            .shell_entries(ctx)
            .into_iter()
            .find(|control| control.entry == entry)
            .map(|control| (control.enabled || (control.waits && entry != Entry::File), control.active, control.hint));
        match state {
            Some((_, true, _)) if entry != Entry::Agent => {}
            Some((false, _, why)) => self.notice = self.notices.warning(why),
            _ => self.open_entry(entry, ctx),
        }
    }
}

/// Why **Open as app** can't be chosen in the palette.
pub(in crate::app) const SELECT_TECHNIQUE: &str = "Select one Technique card first";
