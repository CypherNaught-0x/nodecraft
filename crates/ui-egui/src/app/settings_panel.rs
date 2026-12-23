//! The Settings panel (rec-15), drawn from the engine's description of the settings
//! ([`nodecraft_engine::settings::schema`]), and what makes a change count at once.
//!
//! The session and the shell share one [`Desk`] (installed in `from_session`). The panel changes it
//! with the `settings.set` command, saying that a person did; an agent's `settings.set` comes in the
//! same way without that. Each frame the shell uses and saves what it finds changed there, and puts
//! back what it uses itself, so a choice made elsewhere (a menu, the palette, another window) shows
//! in the panel. The theme, motion and interface size are the `Look` and `UiScale` those commands
//! and the project menu's **Appearance** change; their own frames apply them.
use super::*;
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::theme::Tokens;
use nodecraft_engine::settings::schema::{Control, SETTINGS, Section, Setting};
use nodecraft_engine::settings_cmds::{Desk, SET};
use serde_json::Value as Json;

#[cfg(any(test, target_arch = "wasm32"))]
mod browser;
#[cfg(not(target_arch = "wasm32"))]
pub mod tools;

pub(super) const PANEL_ID: &str = "nodecraft.settings";

pub(super) struct SettingsPanel {
    pub(super) open: bool,
    desk: Desk,
    /// What the shell last put on the desk.
    seen: NodeCraftSettings,
    /// The paths the media tools in use were looked up with, at startup or since.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) media: nodecraft_engine::settings::MediaSettings,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) tools: tools::Tools,
    /// The panel was open, and the window in front, in the last frame.
    #[cfg(not(target_arch = "wasm32"))]
    was: (bool, bool),
}

impl SettingsPanel {
    pub(super) fn new(desk: Desk) -> Self {
        Self {
            open: false,
            seen: desk.get(),
            desk,
            #[cfg(not(target_arch = "wasm32"))]
            media: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            tools: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            was: (false, true),
        }
    }

    /// Takes over from the panel of the session before.
    pub(super) fn carry(&mut self, before: &mut Self) {
        self.open = before.open;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.media = std::mem::take(&mut before.media);
            self.tools = std::mem::take(&mut before.tools);
            self.was = before.was;
        }
    }
}

/// What a person did in the panel.
enum Asked {
    Set(&'static str, Json),
    #[cfg(not(target_arch = "wasm32"))]
    Choose(&'static Setting),
    #[cfg(not(target_arch = "wasm32"))]
    Check,
}

/// Which settings do something here: the desktop's need a file to keep them in, the media tools a
/// host that can look for them.
fn offers(file: bool, tools: bool) -> fn(&Setting) -> bool {
    match (file, tools) {
        (false, _) => |setting| setting.web,
        (true, false) => |setting| setting.section != Section::MediaTools,
        (true, true) => |_| true,
    }
}

impl NodeCraftApp {
    /// The settings the shell uses, but for the look and the size, which the desk shares.
    fn settings_in_use(&self) -> NodeCraftSettings {
        let canvas = CanvasSettings { zoom_speed: self.canvas_prefs.zoom_speed(), ..self.canvas_prefs.clone() };
        let export = nodecraft_engine::settings::ExportSettings { include_recipe: self.include_recipe() };
        #[cfg_attr(target_arch = "wasm32", expect(unused_mut))]
        let mut now = NodeCraftSettings { canvas, export, ..Default::default() };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(store) = &self.store {
            now.updates = store.get().updates.clone();
            now.media = store.get().media.clone();
        }
        now
    }

    /// One frame: uses and saves what the commands put on the desk, takes over what other windows
    /// changed, and puts on the desk what is used now.
    pub(super) fn settings_frame(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        match self.settings.tools.picked(ctx) {
            Some(Ok((name, path))) => self.set_setting(name, json!(path)),
            Some(Err(why)) => self.notice = self.notices.error(why),
            None => {}
        }
        self.use_desk();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.follow_other_windows(ctx);
            self.media_tools_frame(ctx);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
        self.settle_desk();
    }

    /// Uses and saves what the commands put on the desk since it was last settled: only the settings
    /// that changed there, so that none of the others is written back as it was.
    pub(super) fn use_desk(&mut self) {
        let seen = &self.settings.seen;
        let wanted = NodeCraftSettings { appearance: seen.appearance.clone(), ..self.settings.desk.get() };
        if wanted == *seen {
            return;
        }
        let changed: Vec<_> = SETTINGS.iter().map(|setting| (setting, setting.get(&wanted))).filter(|(setting, value)| *value != setting.get(seen)).collect();
        let change = |settings: &mut NodeCraftSettings| {
            for (setting, value) in &changed {
                if let Err(error) = setting.set(settings, value) {
                    log::warn!("{} wasn't changed: {}", setting.name, error.message);
                }
            }
        };
        let mut now = self.settings_in_use();
        change(&mut now);
        (self.canvas_prefs.scroll, self.canvas_prefs.zoom_speed) = (now.canvas.scroll, now.canvas.zoom_speed);
        self.recipes.include = now.export.include_recipe;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(store) = &mut self.store {
            store.update(change);
        }
        #[cfg(target_arch = "wasm32")]
        browser::keep(&crate::web_storage::LocalStorage, &self.settings.seen, &now);
        self.settle_desk();
    }

    /// Puts what the window uses on the desk, for the commands and the panel. Also as soon as settings
    /// are applied: a command may come before the first frame, or while the window is hidden.
    pub(super) fn settle_desk(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        let offered = offers(self.store.is_some(), self.settings.tools.can_look());
        #[cfg(target_arch = "wasm32")]
        let offered = offers(false, false);
        self.settings.desk.offer(offered);
        self.settings.seen = self.settings_in_use();
        self.settings.desk.put(&self.settings.seen);
    }

    /// Looks for the media tools when the paths in the settings changed, and uses what was found.
    #[cfg(not(target_arch = "wasm32"))]
    fn media_tools_frame(&mut self, ctx: &egui::Context) {
        if let Some(store) = &self.store
            && store.get().media != self.settings.media
        {
            self.settings.media = store.get().media.clone();
            self.settings.tools.check(self.settings.media.clone(), ctx);
        }
        if let Some(found) = self.settings.tools.poll(ctx) {
            self.set_media_tools(found.pair());
        }
    }

    /// Looks at the settings file when this window comes to the front or its panel opens, and uses
    /// what other windows changed since, also when a save found it.
    #[cfg(not(target_arch = "wasm32"))]
    fn follow_other_windows(&mut self, ctx: &egui::Context) {
        let now = (self.settings.open, ctx.input(|input| input.focused));
        let was = std::mem::replace(&mut self.settings.was, now);
        let Some(store) = &mut self.store else { return };
        if (now.0 && !was.0) || (now.1 && !was.1) {
            store.refresh();
        }
        if !store.take_merged() {
            return;
        }
        let kept = store.get().clone();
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
        self.key_accounts = kept.keys.clone();
        if self.budget_caps != kept.budgets {
            self.set_budget_caps(kept.budgets.clone());
        }
        self.files.projects = nodecraft_engine::settings::ProjectSettings { recent: kept.projects.recent() };
        if let Some(sharing) = self.sharing.as_mut() {
            sharing.set_relay(kept.share.relay.clone());
        }
        ctx.request_repaint();
    }

    /// Gives the panel the way to look for FFmpeg and FFprobe, which it runs on a thread of its own.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_media_tool_finder(&mut self, find: tools::FindTools) {
        self.settings.tools.find_with(find);
        self.settle_desk();
    }

    /// Takes the settings this browser kept.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn apply_browser_settings(&mut self) {
        let kept = browser::kept(&crate::web_storage::LocalStorage);
        self.canvas_prefs = CanvasSettings { minimap: self.canvas_prefs.minimap, ..kept.canvas };
        self.recipes.include = kept.export.include_recipe;
        self.settle_desk();
    }

    /// Keeps whether exports include the recipe in this browser.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn keep_include_recipe(&self) {
        browser::keep(&crate::web_storage::LocalStorage, &self.settings.seen, &self.settings_in_use());
    }

    /// Sets a setting as the person at the panel does.
    fn set_setting(&mut self, name: &str, value: Json) {
        let desk = self.settings.desk.clone();
        if let Err(error) = desk.as_person(|| self.session.dispatch(SET, &json!({"name": name, "value": value}))) {
            self.notice = self.notices.error(error.message);
        }
    }

    /// ⌘, and Ctrl+, open the panel, from a text field too: they type nothing.
    pub(super) fn settings_key(&mut self, ui: &egui::Ui) {
        let id = nodecraft_engine::shell_view_cmds::View::Settings.id();
        let Some(shortcut) = self.session.registry().get(id).ok().and_then(|spec| spec.shortcut) else { return };
        if ui.input_mut(|input| consume_shortcut(input, shortcut))
            && let Err(error) = self.session.dispatch(id, &json!({}))
        {
            self.notice = self.notices.error(error.message);
        }
    }

    /// Why a change won't be there the next time, if it won't.
    fn settings_not_kept(&self) -> Option<&'static str> {
        #[cfg(target_arch = "wasm32")]
        return None;
        #[cfg(not(target_arch = "wasm32"))]
        match &self.store {
            Some(store) if store.is_read_only() => Some("The settings file can't be written, so changes last until NodeCraft closes."),
            Some(store) if store.is_persistent() => None,
            _ => Some("There is no settings file here, so changes last until NodeCraft closes."),
        }
    }

    pub(super) fn settings_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        if !self.settings.open {
            return;
        }
        let now = self.settings.desk.get();
        let settings: Vec<_> = self.settings.desk.offered().collect();
        let not_kept = self.settings_not_kept();
        let mut asked = None;
        let mut open = true;
        crate::floating::panel(ctx, "Settings", egui::Id::new(PANEL_ID), crate::floating::Home::RightTop, t)
            .open(&mut open)
            .default_width(t.side_panel_width.min(crate::floating::body_width(ctx, t)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if let Some(why) = not_kept {
                    controls::standing(ui, t, Icon::Warning, t.stale, why);
                    ui.add_space(t.space_m);
                }
                let mut first = true;
                for section in Section::ALL {
                    let mut rows = settings.iter().filter(|setting| setting.section == section).peekable();
                    if rows.peek().is_none() {
                        continue;
                    }
                    if std::mem::take(&mut first) {
                        controls::first_head(ui, t, section.title())
                    } else {
                        controls::section_head(ui, t, section.title(), "")
                    };
                    for setting in rows {
                        self.setting(ui, setting, &now, &mut asked, t);
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if section == Section::MediaTools && self.settings.tools.check_button(ui, t) {
                        asked = Some(Asked::Check);
                    }
                }
                ui.add_space(t.space_m);
                controls::note(ui, t, ELSEWHERE);
            });
        self.settings.open = open;
        match asked {
            None => return,
            Some(Asked::Set(name, value)) => self.set_setting(name, value),
            #[cfg(not(target_arch = "wasm32"))]
            Some(Asked::Choose(setting)) => self.settings.tools.choose(setting),
            #[cfg(not(target_arch = "wasm32"))]
            Some(Asked::Check) => self.settings.tools.check(now.media, ctx),
        }
        // Every part of the window shows it from the next frame on.
        ctx.request_repaint();
    }

    /// One setting: its name with what changes it at the right, and what it does.
    fn setting(&self, ui: &mut egui::Ui, setting: &'static Setting, now: &NodeCraftSettings, asked: &mut Option<Asked>, t: &Tokens) {
        let value = setting.get(now);
        let row = controls::Entry { name: setting.label, hint: setting.about, whole: true, ..Default::default() };
        row.show(ui, t, |ui| {
            match setting.control {
                Control::Choice(words) => {
                    let before = value.as_str().unwrap_or_default();
                    let mut chosen = before;
                    if controls::segmented(ui, t, setting.label, &mut chosen, words).changed() {
                        *asked = Some(Asked::Set(setting.name, json!(chosen)));
                    }
                }
                Control::Switch => {
                    let mut on = value.as_bool().unwrap_or_default();
                    if controls::switch(ui, t, setting.label, &mut on).changed() {
                        *asked = Some(Asked::Set(setting.name, json!(on)));
                    }
                }
                Control::Number { min, max, step, unit, .. } => {
                    let number = value.as_f64().unwrap_or(min);
                    let label = setting.label.to_lowercase();
                    let (lower, raise) = (format!("Lower {label}"), format!("Raise {label}"));
                    let by = controls::number_stepper(ui, t, &format!("{number}{unit}"), [number > min, number < max], [&lower, &raise]);
                    if by != 0 {
                        *asked = Some(Asked::Set(setting.name, json!(next_step(number, step, by > 0))));
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                Control::Program => {
                    let choose = controls::button("Choose…").size(Size::Card).enabled(self.settings.tools.busy_with());
                    if choose.name(&format!("Choose… {}", setting.label)).show(ui, t).clicked() {
                        *asked = Some(Asked::Choose(setting));
                    }
                }
                #[cfg(target_arch = "wasm32")]
                Control::Program => {}
            }
            let default = setting.default();
            if value != default {
                let reset = controls::button("Reset").look(Look::Quiet).size(Size::Card);
                if reset.name(&format!("Reset {}", setting.label.to_lowercase())).show(ui, t).clicked() {
                    *asked = Some(Asked::Set(setting.name, default));
                }
            }
        });
        #[cfg(not(target_arch = "wasm32"))]
        if setting.control == Control::Program {
            self.settings.tools.says(ui, setting, &value, t);
        }
        ui.add_space(t.space_xs);
    }
}

/// The panel's last words: where the rest is.
#[cfg(target_arch = "wasm32")]
const ELSEWHERE: &str = "API keys, budgets and provider servers have panels of their own in the project menu.";
#[cfg(not(target_arch = "wasm32"))]
const ELSEWHERE: &str = "API keys, budgets, servers and automation have panels of their own in the project menu.";

/// The whole number of steps next to `number`, above or below. Out of range is the setting's to say.
fn next_step(number: f64, step: f64, up: bool) -> f64 {
    let at = number / step;
    // A number a hair off its step, as 0.30000000000000004 is, counts as on it.
    let next = if up { (at + 1e-6).floor() + 1.0 } else { (at - 1e-6).ceil() - 1.0 };
    next * step
}

#[cfg(test)]
#[path = "settings_panel_tests.rs"]
pub(super) mod tests;
