//! A LiteLLM server in the API keys panel (#1270): its address, typed next to its key, and the models
//! read from it. OpenAI's own endpoint and key are separate and stay as they are. Saving the address
//! is the host's, as for the endpoint rows; it reads the models then.
use nodecraft_engine::Session;
use nodecraft_engine::model_catalogs;
use nodecraft_engine::secrets::Secret;
use nodecraft_engine::settings::ProviderSettings;

use crate::controls::{self, Field, Look, Size};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::type_roles::Role;

/// The account its key is kept under.
pub const ACCOUNT: &str = "litellm";
/// The longest address the field takes.
const MAX_URL_CHARS: usize = 2048;

/// What to do with the address in settings.
#[derive(Debug, Clone)]
pub enum LitellmChange {
    Address(String),
    /// A new address and the key that belongs to it. Neither may be used with the other one's
    /// predecessor, so no address is set while the key is on its way ([`super::KeysPanel::save_litellm_key`]).
    WithKey(String, Secret),
    /// The key for a new address couldn't be saved: the address before is set again, as it was.
    Back(String),
    Removed,
}

/// A new address that waits for its key to be in the keychain.
struct Parked {
    address: String,
    /// What settings held before.
    before: String,
    /// The panel's number of the request that saves the key.
    seq: u64,
}

#[derive(Default)]
pub(super) struct Litellm {
    /// The address in settings; `None` until the host has said (no settings here).
    saved: Option<String>,
    typed: String,
    /// Its models are being read.
    reading: bool,
    change: Option<LitellmChange>,
    parked: Option<Parked>,
    pub(super) notice: Option<String>,
    focus: bool,
}

impl Litellm {
    /// Takes what settings say now. A field the person hasn't touched follows it.
    pub(super) fn sync(&mut self, settings: &ProviderSettings, reading: bool) {
        self.reading = reading;
        let saved = settings.litellm_url.as_deref().unwrap_or_default().trim().to_owned();
        if self.saved.as_ref() != Some(&saved) {
            if self.saved.as_ref().is_none_or(|before| *before == self.typed) {
                self.typed.clone_from(&saved);
            }
            self.saved = Some(saved);
        }
    }

    /// Forgets what was typed, when the panel closes.
    pub(super) fn forget(&mut self) {
        *self = Self { change: self.change.take(), parked: self.parked.take(), ..Self::default() };
    }

    pub(super) fn take_change(&mut self) -> Option<LitellmChange> {
        self.change.take()
    }

    pub(super) fn is_parked(&self) -> bool {
        self.parked.is_some()
    }

    /// `address` waits for request `seq` to save its key; `before` is set again if that fails.
    pub(super) fn park(&mut self, address: String, before: String, seq: u64) {
        self.parked = Some(Parked { address, before, seq });
    }

    /// Request `seq` was answered: an address that waited for it is used if its key was `saved`.
    pub(super) fn answered(&mut self, seq: u64, saved: bool) {
        if let Some(parked) = self.parked.take_if(|parked| parked.seq == seq) {
            self.change = Some(if saved { LitellmChange::Address(parked.address) } else { LitellmChange::Back(parked.before) });
        }
    }

    /// Whether the address typed is another than the one in use, so that the stored key would go there.
    fn moves(&self) -> bool {
        let typed = self.typed.trim();
        !typed.is_empty() && self.saved.as_deref() != Some(typed) && model_catalogs::server_root(typed).is_ok_and(|root| root != self.saved)
    }

    /// Whether the form for `account` asks for the server's address too.
    pub(super) fn asks(&self, account: &str) -> bool {
        self.saved.is_some() && account.trim() == ACCOUNT
    }

    /// Why nothing can be saved, given whether a key is typed.
    pub(super) fn refuses(&self, key: bool) -> Option<&'static str> {
        if self.parked.is_some() {
            Some("Waiting for the keychain to save this server's key; if it never answers, restart NodeCraft")
        } else if key && self.reading && self.moves() {
            // The read in progress may not have fetched its key yet, and would take the new one to the server before.
            Some("The models of the server before are still being read")
        } else if self.typed.trim().is_empty() {
            Some("Enter the server's address first")
        } else if !key && self.saved.as_deref() == Some(self.typed.trim()) {
            Some("Change the address or paste a key first")
        } else {
            None
        }
    }

    /// Hands a changed address over to be saved, with `key` if one was typed. Returns the key when the
    /// address stays and only the key is to be saved. An address that can't be used says why and saves
    /// nothing: the key would have nowhere to go.
    pub(super) fn save(&mut self, key: Option<Secret>) -> Option<Secret> {
        match model_catalogs::server_root(&self.typed) {
            Ok(Some(address)) => {
                self.notice = None;
                self.typed.clone_from(&address);
                if self.saved.as_ref() == Some(&address) {
                    return key;
                }
                self.change = Some(match key {
                    Some(key) => LitellmChange::WithKey(address, key),
                    None => LitellmChange::Address(address),
                });
            }
            Ok(None) => {}
            Err(error) => self.notice = Some(error.message),
        }
        None
    }

    /// The address field of the form. `keeps_key`: a key is stored and no other is typed.
    pub(super) fn field(&mut self, ui: &mut egui::Ui, t: &Tokens, keeps_key: bool) {
        let field = Field {
            label: "Server address",
            hint: Some("Your LiteLLM server's address. Its key goes there and its models are read from there; OpenAI's own endpoint stays as it is."),
            empty: Some("https://litellm.example.com"),
            limit: Some(MAX_URL_CHARS),
            id: Some(egui::Id::new("nodecraft.keys.litellm")),
            ..Default::default()
        };
        let shown = field.text(ui, t, &mut self.typed);
        if self.focus {
            self.focus = !shown.has_focus();
            shown.request_focus();
            shown.scroll_to_me(Some(egui::Align::Center));
        }
        if self.parked.is_some() {
            controls::standing(ui, t, Icon::Clock, t.text_muted, "Used once the keychain has saved its key");
        } else if keeps_key && self.moves() {
            controls::standing(ui, t, Icon::Warning, t.stale, "The stored key will be sent to this server. Paste its own key if it has another.");
        }
        if let Some(notice) = &self.notice {
            crate::feedback::inline_error(ui, t, notice);
        }
    }

    /// The server in use and what was read from it; nothing without one. Returns whether its address
    /// is to be changed in the form.
    pub(super) fn server(&mut self, ui: &mut egui::Ui, session: &mut Session, t: &Tokens) -> bool {
        let Some(address) = self.saved.clone().filter(|address| !address.is_empty()) else { return false };
        controls::section_head(ui, t, "LiteLLM server", "");
        ui.add(egui::Label::new(Role::Hint.text(&address, t.text)).truncate()).on_hover_text("The address in use, with the litellm key");
        let report = model_catalogs::last(session);
        let failed = report.is_some_and(|report| report.error.is_some());
        let (icon, color, says) = match report {
            _ if self.reading => (Icon::Clock, t.text_muted, "Reading its models…".to_owned()),
            Some(report) if failed => (Icon::Error, t.danger, report.summary()),
            Some(report) if report.text + report.image > 0 => (Icon::Success, t.done, report.summary()),
            Some(report) => (Icon::Info, t.text_muted, report.summary()),
            None => (Icon::Info, t.text_muted, "Its models haven't been read yet".to_owned()),
        };
        controls::standing(ui, t, icon, color, &says);
        let mut change = false;
        controls::entry_buttons(ui, t, |ui| {
            let button = |text| controls::button(text).size(Size::Card);
            let busy = self.reading.then_some("Its models are being read");
            if button("Refresh models").enabled(busy).show(ui, t).on_hover_text("Read again which models the server offers (free)").clicked()
                && let Err(error) = session.dispatch("models.catalog_refresh", &serde_json::json!({}))
            {
                self.notice = Some(error.message);
            }
            if button("Change address").show(ui, t).clicked() {
                (change, self.focus) = (true, true);
            }
            let removes = "Forget the address; its models are no longer offered. The key stays until you remove it.";
            if button("Remove address").look(Look::Quiet).show(ui, t).on_hover_text(removes).clicked() {
                self.notice = None;
                self.change = Some(LitellmChange::Removed);
            }
        });
        change
    }
}
