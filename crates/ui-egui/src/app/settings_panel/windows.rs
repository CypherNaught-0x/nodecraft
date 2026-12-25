//! What this window does with the settings another window changed: it uses them at once, as if the
//! person had changed them here.
use super::super::NodeCraftApp;
use nodecraft_engine::settings::{NodeCraftSettings, ProjectSettings, ProviderSettings};
use nodecraft_engine::{comfy_server_cmds, comfy_workflow_cmds};
use std::collections::BTreeSet;

impl NodeCraftApp {
    /// Looks at the settings file when this window comes to the front or its panel opens, and uses
    /// what other windows changed since.
    pub(super) fn follow_other_windows(&mut self, ctx: &egui::Context) {
        let now = (self.settings.open, ctx.input(|input| input.focused));
        let was = std::mem::replace(&mut self.settings.was, now);
        if ((now.0 && !was.0) || (now.1 && !was.1))
            && let Some(store) = &mut self.store
        {
            store.refresh();
        }
        if self.use_merged() {
            ctx.request_repaint();
        }
    }

    /// Uses what a look at the settings file, or a save, brought in from other windows. Called right
    /// after each of them: what the window shows and what its runs use must not differ. Whether
    /// anything came in.
    pub(in crate::app) fn use_merged(&mut self) -> bool {
        let Some(before) = self.store.as_mut().and_then(|store| store.take_merged()) else { return false };
        // A change a command made here since the last frame is newer.
        self.use_desk();
        let Some(kept) = self.store.as_ref().map(|store| store.get().clone()) else { return false };
        let appearance = &kept.appearance;
        // One a command set since the last frame is newer, and about to be saved.
        let look = (self.look.theme(), self.look.motion());
        if self.look_applied.is_none_or(|applied| applied == look) && look != (appearance.theme, appearance.motion) {
            self.apply_look(appearance.theme, appearance.motion);
        }
        let size = self.ui_scale.get();
        if self.ui_scale_applied.is_none_or(|applied| applied == size) && size != appearance.interface_size {
            self.apply_interface_size(appearance.interface_size);
        }
        (self.canvas_prefs.scroll, self.canvas_prefs.zoom_speed) = (kept.canvas.scroll, kept.canvas.zoom_speed);
        self.recipes.include = kept.export.include_recipe;
        self.start_at_once.settings = kept.runs.clone();
        self.key_accounts = kept.keys.clone();
        if self.budget_caps != kept.budgets {
            self.set_budget_caps(kept.budgets.clone());
        }
        self.files.projects = ProjectSettings { recent: kept.projects.recent() };
        if let Some(sharing) = self.sharing.as_mut() {
            sharing.set_relay(kept.share.relay.clone());
            sharing.set_called(kept.share.name.clone());
        }
        self.follow_providers(&before, &kept);
        self.settle_desk();
        true
    }

    /// Drops everything that still reaches a provider the old way: at an address, a ComfyUI server or
    /// with a key another window replaced. A run waiting for its provider is set up again the new way;
    /// a price that waits for an answer was the old one's, and is taken back.
    fn follow_providers(&mut self, before: &NodeCraftSettings, now: &NodeCraftSettings) {
        if (&before.providers, &before.keys) == (&now.providers, &now.keys) {
            return;
        }
        let (old, new) = (&before.providers, &now.providers);
        self.follow_comfy_servers(old, new);
        self.start_at_once.forget_press();
        let but_comfy = ProviderSettings { comfyui: new.comfyui.clone(), comfyui_default: new.comfyui_default.clone(), ..old.clone() };
        if but_comfy != *new {
            self.forget_option_lists();
        }
        if self.run_confirm.take().is_some() {
            self.notice = self.notices.warning("Another window changed your providers, so nothing was started. Generate again to see the price.");
        }
        if let Some(runs) = &mut self.runs
            && let Err(error) = runs.settings_changed(&mut self.session, new)
        {
            self.notice = self.notices.error(error.message);
        }
        // Runs that go on, and requests that wait for an answer, as after a key saved in this window.
        let changed = now.keys.changed_since(&before.keys);
        if !changed.is_empty() {
            self.forget_key_adapters(&changed);
        }
    }

    /// Forgets what was read from the ComfyUI servers that changed or went, and shows the new ones.
    fn follow_comfy_servers(&mut self, old: &ProviderSettings, new: &ProviderSettings) {
        let default = |settings: &ProviderSettings| settings.default_comfy().map(|server| server.name.clone());
        let (was, is) = (default(old), default(new));
        let names: BTreeSet<&str> = old.comfy_servers().into_iter().chain(new.comfy_servers()).map(|server| server.name.as_str()).collect();
        let changed: BTreeSet<&str> = names.into_iter().filter(|name| old.comfy_server(name) != new.comfy_server(name)).collect();
        for name in &changed {
            let was_default = was.as_deref() == Some(*name);
            if let Some(fetcher) = &mut self.comfy_nodes {
                fetcher.abandon_for(name, was_default);
            }
            comfy_server_cmds::forget(&mut self.session, name, was_default);
        }
        if was != is {
            // The node list was the old default's.
            if let Some(fetcher) = &mut self.comfy_nodes {
                fetcher.abandon();
            }
            comfy_workflow_cmds::forget(&mut self.session);
        }
        self.comfy_server.follow(new, |name| changed.contains(name));
    }
}
