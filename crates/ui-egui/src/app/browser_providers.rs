//! Browser server settings, saved by engine commands. No provider token enters these fields.
use super::NodeCraftApp;
use super::notices::{NoticeKind, Target};
use crate::controls::{self, Field, Look};
use crate::icons::Icon;
use crate::theme::Tokens;
use nodecraft_engine::browser_providers::OriginProviders;
use nodecraft_engine::provider_guide::LOCAL_COMFY;
use nodecraft_engine::settings::ProviderSettings;
use nodecraft_types::Error;

pub(super) struct BrowserProviders {
    pub store: OriginProviders,
    pub open: bool,
    was_open: bool,
    comfyui: String,
    /// Send ComfyUI's token over plain HTTP to a server that isn't local.
    comfyui_insecure: bool,
    litellm: String,
    /// Custom base URLs being edited, by provider (#960); one field per
    /// [`nodecraft_engine::custom_endpoints::PROVIDERS`] entry.
    base_urls: std::collections::BTreeMap<&'static str, String>,
    applied: ProviderSettings,
    notice: Option<String>,
    /// The person asked whether the ComfyUI server saved last answers.
    check: bool,
    /// That check is on its way.
    checking: bool,
    /// What came of it.
    answer: Option<(NoticeKind, String)>,
    /// The run that waits for a server, as the host says each frame.
    waiting: Option<String>,
}

impl BrowserProviders {
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(super) fn new(store: OriginProviders, notice: Option<String>) -> Self {
        let settings = store.settings().unwrap_or_default();
        Self {
            store,
            open: false,
            was_open: false,
            comfyui: nodecraft_engine::browser_providers::comfyui_url(&settings).unwrap_or_default(),
            comfyui_insecure: settings.default_comfy().is_some_and(|server| server.allow_insecure_token),
            litellm: settings.litellm_url.clone().unwrap_or_default(),
            base_urls: base_urls(|provider| settings.base_urls.get(provider).and_then(|entry| entry.text()).map(str::to_owned)),
            applied: settings,
            notice,
            check: false,
            checking: false,
            answer: None,
            waiting: None,
        }
    }

    fn changed(&mut self) -> Result<Option<ProviderSettings>, Error> {
        let settings = self.store.settings()?;
        if settings == self.applied {
            return Ok(None);
        }
        self.applied = settings.clone();
        Ok(Some(settings))
    }

    fn show(&mut self, ctx: &egui::Context, session: &mut nodecraft_engine::Session, t: &Tokens) {
        if self.open && !self.was_open {
            match session.dispatch("providers.settings_get", &serde_json::json!({})) {
                Ok(settings) => {
                    self.comfyui = settings.get("comfyui_url").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned();
                    self.comfyui_insecure = settings.get("comfyui_allow_insecure_token").and_then(serde_json::Value::as_bool).unwrap_or_default();
                    self.litellm = settings.get("litellm_url").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned();
                    let saved = settings.get("base_urls");
                    self.base_urls = base_urls(|provider| saved.and_then(|urls| urls.get(provider)).and_then(serde_json::Value::as_str).map(str::to_owned));
                }
                Err(error) => self.notice = Some(error.message),
            }
        }
        self.was_open = self.open;
        if !self.open {
            return;
        }
        let mut open = self.open;
        let width = t.side_panel_width.min(crate::floating::body_width(ctx, t));
        let panel = crate::floating::panel(ctx, "Provider servers", egui::Id::new("nodecraft.browser_providers"), crate::floating::Home::RightTop, t);
        let saved = self.notice.clone();
        let (mut save, mut local) = (false, false);
        let body = |ui: &mut egui::Ui| {
            let address = |label, id, empty| Field { label, id: Some(id), empty: Some(empty), limit: Some(2048), ..Default::default() };
            controls::note(ui, t, "Server addresses are kept in this browser for this site. Put tokens and virtual keys in API keys.");
            controls::note(
                ui,
                t,
                "Calls go directly from this page to the server. Allow this page's origin in ComfyUI and LiteLLM's CORS settings. HTTPS pages may block HTTP servers.",
            );
            ui.add_space(t.space_xs);
            if let Some(waiting) = &self.waiting {
                controls::standing(ui, t, Icon::Clock, t.text_muted, waiting);
            }
            let comfyui = address("ComfyUI server", egui::Id::new("browser_comfyui_url"), "http://127.0.0.1:8188").text(ui, t, &mut self.comfyui);
            if comfyui.changed() {
                self.comfyui_insecure = false;
                self.answer = None;
            }
            super::server_token::insecure_token(ui, t, self.comfyui.trim(), &mut self.comfyui_insecure);
            let button = controls::button("Use the server on this computer").show(ui, t);
            if button.on_hover_text(format!("Saves {LOCAL_COMFY}, where ComfyUI usually listens, and checks it")).clicked() {
                LOCAL_COMFY.clone_into(&mut self.comfyui);
                self.comfyui_insecure = false;
                local = true;
            }
            if let Some((kind, says)) = &self.answer {
                let (icon, color) = match kind {
                    NoticeKind::Info => (Icon::Clock, t.text_muted),
                    NoticeKind::Success => (Icon::Success, t.done),
                    _ => (Icon::Error, t.danger),
                };
                controls::standing(ui, t, icon, color, says);
            }
            address("LiteLLM server", egui::Id::new("browser_litellm_url"), "http://127.0.0.1:4000").text(ui, t, &mut self.litellm);
            controls::note(ui, t, "Use the LiteLLM proxy's root address, without /v1. Its optional virtual key uses the litellm account in API keys.");
            controls::note(ui, t, "LiteLLM models run in the desktop app and the CLI, not in the browser yet. You can save this address for future use.");
            controls::section_head(ui, t, "Custom endpoints", "");
            controls::note(
                ui,
                t,
                "Send a provider's requests and key to another server that speaks its API, such as a LiteLLM proxy or vLLM. \
                 Leave blank to use the provider's own API. Runs keep the catalog price; a step that would be free needs your consent to an unknown price.",
            );
            // Only the providers the browser can use a base URL for (OpenAI chat).
            for entry in nodecraft_engine::custom_endpoints::available() {
                let url = self.base_urls.entry(entry.provider).or_default();
                address(entry.label, egui::Id::new(("browser_base_url", entry.provider)), entry.default).text(ui, t, url);
            }
        };
        panel.open(&mut open).default_width(width).show_with_footer(ctx, body, |ui| {
            save = controls::button("Save servers").look(Look::Primary).show(ui, t).clicked();
            if let Some(notice) = &saved {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| controls::note(ui, t, notice));
            }
        });
        if save || local {
            let base_urls: serde_json::Map<String, serde_json::Value> =
                self.base_urls.iter().map(|(provider, url)| ((*provider).to_owned(), serde_json::Value::from(url.as_str()))).collect();
            let servers = serde_json::json!({
                "comfyui_url": self.comfyui,
                "comfyui_allow_insecure_token": self.comfyui_insecure,
                "litellm_url": self.litellm,
                "base_urls": base_urls,
            });
            self.answer = self.answer.take_if(|_| self.checking);
            match session.dispatch("providers.settings_set", &servers) {
                Ok(_) => {
                    self.notice = Some("Provider servers saved for this site.".into());
                    self.check = local;
                }
                Err(error) => self.notice = Some(error.message),
            }
        }
        self.open = open;
    }
}

/// One editable text per provider that takes a custom base URL, from what `saved` holds.
fn base_urls(saved: impl Fn(&str) -> Option<String>) -> std::collections::BTreeMap<&'static str, String> {
    nodecraft_engine::custom_endpoints::available().map(|entry| (entry.provider, saved(entry.provider).unwrap_or_default())).collect()
}

impl NodeCraftApp {
    pub(super) fn browser_providers_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        let waiting = self.waits_for_comfy();
        if self.browser_providers.as_ref().is_some_and(|providers| providers.open && !providers.was_open) {
            self.notices.withdraw(&Target::Comfy, &mut self.notice);
        }
        if let Some(providers) = &mut self.browser_providers {
            providers.waiting = waiting;
            providers.show(ctx, &mut self.session, t);
        }
    }

    /// Also observes command-driven saves, so a remote settings change invalidates cached
    /// adapters and an old endpoint's pending list before the next frame accepts input.
    pub(super) fn tick_browser_providers(&mut self) {
        let Some(providers) = &mut self.browser_providers else { return };
        let check = std::mem::take(&mut providers.check);
        let settings = match providers.changed() {
            Ok(Some(settings)) => settings,
            Ok(None) if check => return self.check_browser_comfy(),
            Ok(None) => return,
            Err(error) => {
                self.notice = self.notices.error(error.message);
                return;
            }
        };
        self.run_confirm = None;
        // A check that these settings cut short starts again with them.
        let check = check || (providers.checking && settings.default_comfy().is_some());
        self.forget_option_lists();
        if let Some(runs) = &mut self.runs
            && let Err(error) = runs.settings_changed(&mut self.session, &settings)
        {
            self.notice = self.notices.error(error.message);
        }
        if check {
            self.check_browser_comfy();
        } else if settings.default_comfy().is_some() {
            self.comfy_set_up();
        }
    }

    /// Reads the lists of the ComfyUI server alone: what comes back says whether it answers.
    fn check_browser_comfy(&mut self) {
        if self.browser_providers.as_ref().is_some_and(|providers| providers.checking) {
            return;
        }
        let sources = nodecraft_engine::option_fetch::comfy_sources(&self.session);
        if let Some(fetcher) = &mut self.option_fetch
            && !sources.is_empty()
        {
            let asked = fetcher.ask(sources);
            if let Some(providers) = &mut self.browser_providers {
                providers.checking = asked.is_ok();
            }
            match asked {
                Ok(()) => self.tell_browser_comfy(NoticeKind::Info, "Checking the ComfyUI server…".into()),
                Err(error) => self.tell_browser_comfy(NoticeKind::Error, error.message),
            }
        }
    }

    /// Says what came of a check of the ComfyUI server in the panel it was asked for in, and in a notice
    /// too once that is closed.
    fn tell_browser_comfy(&mut self, kind: NoticeKind, says: String) {
        if let Some(providers) = &mut self.browser_providers {
            providers.answer = Some((kind, says.clone()));
            if providers.open {
                return;
            }
        }
        self.notice = match kind {
            NoticeKind::Error => self.notices.with_target(kind, says, "Open providers", Target::Comfy),
            _ => self.notices.notify(kind, says),
        };
    }

    /// The lists that were asked for are here, or not: `says` tells which.
    pub(super) fn lists_answered(&mut self, kind: NoticeKind, says: String) {
        if self.stops_checking() {
            self.tell_browser_comfy(kind, says);
        } else {
            self.notice = self.notices.notify(kind, says);
        }
    }

    /// Whether a check of the ComfyUI server was on its way: it isn't any more.
    fn stops_checking(&mut self) -> bool {
        self.browser_providers.as_mut().is_some_and(|providers| std::mem::take(&mut providers.checking))
    }

    /// Drops the option lists read from the providers, and a read still under way: the providers are
    /// reached another way now. Whoever asked for that read is told.
    pub(super) fn forget_option_lists(&mut self) {
        nodecraft_engine::option_fetch::invalidate(&mut self.session);
        if let Some(fetcher) = &mut self.option_fetch
            && let Some((kind, notice)) = fetcher.invalidate(&mut self.session)
        {
            self.lists_answered(kind, notice);
        }
        self.session.swap_resource::<nodecraft_types::OptionLists>(None);
        self.schemas.forget_listed();
    }
}

#[cfg(test)]
mod tests;
