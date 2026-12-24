//! The look of the window: the theme and motion the `view.theme.set` and `view.motion.set`
//! commands pick, installed on the egui context by the app's own frame, so every host, tests
//! included, draws the interface people see and not egui's stock widgets.
//!
//! The session and the shell share one [`Look`] (installed in `from_session`). The commands set it;
//! each frame the shell applies what it holds and saves a change with the other app settings
//! (`[appearance] theme` and `motion`, or this origin's `localStorage` in the browser).
use super::*;
pub(super) use nodecraft_engine::appearance_cmds::Look;
use nodecraft_engine::settings::Motion;

/// Where the browser keeps them.
#[cfg(target_arch = "wasm32")]
const WEB_KEYS: [&str; 2] = ["nodecraft.theme", "nodecraft.motion"];

/// What **File → Appearance** offers: a name, and the command that sets it.
const CHOICES: [(&str, &str, &str, &str); 4] = [
    ("Dark theme", "view.theme.set", "theme", "dark"),
    ("Light theme", "view.theme.set", "theme", "light"),
    ("Full motion", "view.motion.set", "motion", "full"),
    ("Less motion", "view.motion.set", "motion", "less"),
];

fn kind(theme: Theme) -> ThemeKind {
    match theme {
        Theme::Dark => ThemeKind::Dark,
        Theme::Light => ThemeKind::Light,
    }
}

impl NodeCraftApp {
    /// Whether the interface moves as little as it can.
    pub fn reduced_motion(&self) -> bool {
        self.look.motion() == Motion::Less
    }

    /// Installs the look on the window when it isn't there yet or has changed, and saves a change.
    pub(super) fn look_frame(&mut self, ui: &mut egui::Ui) {
        let wanted = (self.look.theme(), self.look.motion());
        if self.look_applied != Some(wanted) {
            self.theme = kind(wanted.0);
            self.save_look(wanted);
            self.look_applied = Some(wanted);
        } else if self.theme != kind(wanted.0) {
            // Set on the app rather than through the command.
            self.look.set_theme(if self.theme == ThemeKind::Light { Theme::Light } else { Theme::Dark });
            self.look_applied = Some((self.look.theme(), wanted.1));
        }
        let ctx = ui.ctx().clone();
        let less = wanted.1 == Motion::Less;
        if theme::applied(&ctx) == Some(self.theme) && theme::reduced_motion(&ctx) == less {
            return;
        }
        if crate::fonts::install(&ctx) {
            // They are in use from the next pass: draw this one again rather than show it in egui's own.
            ctx.request_discard("the interface's fonts");
        }
        theme::set_reduced_motion(&ctx, less);
        theme::apply(&ctx, self.theme);
        // This frame's `Ui` was made with the style from before.
        ui.set_style(ctx.global_style());
        // Whatever a host drew before the shell this frame is still in the old look.
        ctx.request_repaint();
    }

    /// Takes the look from settings.
    pub(super) fn apply_look(&mut self, theme: Theme, motion: Motion) {
        self.look.set_theme(theme);
        self.look.set_motion(motion);
        self.theme = kind(theme);
        self.look_applied = None;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_look(&mut self, (theme, motion): (Theme, Motion)) {
        if let Some(store) = &mut self.store
            && (store.get().appearance.theme, store.get().appearance.motion) != (theme, motion)
        {
            store.update(|settings| {
                settings.appearance.theme = theme;
                settings.appearance.motion = motion;
            });
        }
    }

    /// Kept only once it isn't what this browser starts with, so a changed system setting still counts.
    #[cfg(target_arch = "wasm32")]
    fn save_look(&mut self, (theme, motion): (Theme, Motion)) {
        use nodecraft_engine::secrets::OriginStorage;
        let storage = crate::web_storage::LocalStorage;
        let words = [web_word(theme), web_word(motion)];
        let first = [web_word(Theme::default()), web_word(system_motion())];
        for ((key, word), first) in WEB_KEYS.into_iter().zip(words).zip(first) {
            let stored = storage.get(key).ok().flatten();
            if stored == word || (stored.is_none() && word == first) {
                continue;
            }
            if let Some(word) = word
                && let Err(error) = storage.set(key, &word)
            {
                log::warn!("{key} wasn't kept in this browser: {error}");
            }
        }
    }

    /// The look this browser kept; where it kept none, the usual theme and the motion the system asks for.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn browser_look() -> (Theme, Motion) {
        fn stored<T: serde::de::DeserializeOwned>(key: &str) -> Option<T> {
            use nodecraft_engine::secrets::OriginStorage;
            let word = crate::web_storage::LocalStorage.get(key).ok().flatten()?;
            serde_json::from_value(serde_json::Value::String(word)).ok()
        }
        let [theme, motion] = WEB_KEYS;
        (stored(theme).unwrap_or_default(), stored(motion).unwrap_or_else(system_motion))
    }

    /// **Appearance** in the File menu: the theme and motion, with the ones in use marked, and the
    /// interface size. Returns the command of the one chosen.
    pub(super) fn appearance_menu(&self, ui: &mut egui::Ui) -> Option<(&'static str, serde_json::Value)> {
        let now = (self.look.theme(), self.look.motion());
        let used = [now.0 == Theme::Dark, now.0 == Theme::Light, now.1 == Motion::Full, now.1 == Motion::Less];
        let mut chosen = None;
        let t = self.theme.tokens();
        ui.submenu(crate::icons::Icon::Sun, "Appearance", t.project_menu_width, |ui| {
            for (at, ((label, id, name, value), used)) in CHOICES.into_iter().zip(used).enumerate() {
                if at == 2 {
                    ui.separator();
                }
                if (crate::controls::MenuRow { name: label, chosen: Some(used), ..Default::default() }).show(ui, t).clicked() {
                    chosen = Some((id, json!({name: value})));
                }
            }
            ui.separator();
            for id in ui_scale::COMMANDS {
                let Ok(spec) = self.session.registry().get(id) else { continue };
                let off = self.session.enabled(id, &json!({})).err().map(|error| error.message);
                let keys = spec.shortcut.map(|keys| crate::shortcut::format_shortcut(ui.ctx(), keys));
                let row = crate::controls::MenuRow { name: spec.label, keys: keys.as_deref(), why_not: off.as_deref(), ..Default::default() };
                if row.show(ui, t).clicked() {
                    chosen = Some((id, json!({})));
                }
            }
        });
        chosen
    }

    pub(super) fn set_appearance(&mut self, (id, params): (&'static str, serde_json::Value)) {
        if let Err(error) = self.session.dispatch(id, &params) {
            self.notice = self.notices.error(error.message);
        }
    }
}

/// A setting as the word `localStorage` keeps.
#[cfg(target_arch = "wasm32")]
fn web_word(setting: impl serde::Serialize) -> Option<String> {
    serde_json::to_value(setting).ok()?.as_str().map(str::to_owned)
}

/// Less motion where the page's `prefers-reduced-motion` asks for it.
#[cfg(target_arch = "wasm32")]
fn system_motion() -> Motion {
    let asked = web_sys::window().and_then(|window| window.match_media("(prefers-reduced-motion: reduce)").ok().flatten()).is_some_and(|query| query.matches());
    if asked { Motion::Less } else { Motion::Full }
}

#[cfg(test)]
#[path = "appearance_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "look_tests.rs"]
pub(super) mod look_tests;
