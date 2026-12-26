//! LiteLLM servers in the API keys panel (#1270): the main one's address, typed next to its key, and what
//! was read from it and from those of the named LiteLLM keys (#1282), which [`super::named`] adds. OpenAI's own endpoint and key are separate and stay as they are. Saving the address
//! is the host's, as for the endpoint rows; it reads the models then.
use nodecraft_engine::Session;
use nodecraft_engine::model_catalogs::{self, Source};
use nodecraft_engine::named_keys;
use nodecraft_engine::secrets::Secret;
use nodecraft_engine::settings::ProviderSettings;

use crate::controls::{self, Field, Look, Size};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::type_roles::Role;

/// The account its key is kept under.
pub const ACCOUNT: &str = "litellm";
/// Whether `account` keeps a LiteLLM key, the main one or a named one.
pub(crate) fn is_litellm(account: &str) -> bool {
    named_keys::split_account(account).map_or(account, |(own, _)| own) == ACCOUNT
}

const STILL_READ: &str = "The models of the server before are still being read";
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
    /// The main server and those of named keys.
    sources: Vec<Source>,
    /// Their models are to be read, or being read.
    waiting: bool,
    /// The servers being asked now. The new key of one must not be saved before that is done: the read may
    /// not have fetched the key yet, and would take the new one to the address before.
    reading: Vec<Source>,
    change: Option<LitellmChange>,
    parked: Option<Parked>,
    pub(super) notice: Option<String>,
    focus: bool,
}

impl Litellm {
    /// Takes what settings say now. A field the person hasn't touched follows it.
    pub(super) fn sync(&mut self, settings: &ProviderSettings, waiting: bool, reading: &[Source]) {
        self.waiting = waiting;
        self.reading = reading.to_vec();
        self.sources = model_catalogs::sources(settings);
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
        } else if key && self.is_read_elsewhere(None, &self.typed) {
            Some(STILL_READ)
        } else if self.typed.trim().is_empty() {
            Some("Enter the server's address first")
        } else if !key && self.saved.as_deref() == Some(self.typed.trim()) {
            Some("Change the address or paste a key first")
        } else {
            None
        }
    }

    /// As [`Self::refuses`], for a key of `account` called `name` that is to go to `address`.
    pub(super) fn refuses_named(&self, account: &str, name: Option<&str>, address: &str, key: bool) -> Option<&'static str> {
        (key && account == ACCOUNT && name.is_some() && self.is_read_elsewhere(name, address)).then_some(STILL_READ)
    }

    /// Whether the key called `name` may still be fetched for another server than the one at `address`,
    /// which is the main one's if blank.
    pub(super) fn is_read_elsewhere(&self, name: Option<&str>, address: &str) -> bool {
        let address = if name.is_some() && address.trim().is_empty() { self.saved.as_deref().unwrap_or_default() } else { address };
        let server = model_catalogs::server_root(address).ok().flatten();
        self.reading.iter().any(|source| source.key.as_deref() == name && source.server != server)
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

    /// The servers in use and what was read from them; nothing without one. Returns whether the main
    /// one's address is to be changed in the form.
    pub(super) fn server(&mut self, ui: &mut egui::Ui, session: &mut Session, t: &Tokens) -> bool {
        if self.sources.is_empty() {
            return false;
        }
        let address = self.saved.clone().filter(|address| !address.is_empty());
        let named = self.sources.iter().any(|source| source.key.is_some());
        controls::section_head(ui, t, if named { "LiteLLM servers" } else { "LiteLLM server" }, "");
        if let Some(address) = &address {
            ui.add(egui::Label::new(Role::Hint.text(address, t.text)).truncate()).on_hover_text("The address in use, with the litellm key");
        }
        let report = model_catalogs::last(session);
        let failed = report.is_some_and(|report| report.error.is_some());
        let (icon, color, says) = match report {
            _ if self.waiting => (Icon::Clock, t.text_muted, if named { "Reading their models…" } else { "Reading its models…" }.to_owned()),
            Some(report) if failed && !named => (Icon::Error, t.danger, report.summary()),
            // What went wrong is said next to the key it went wrong for.
            Some(_) if failed => (Icon::Warning, t.stale, "Not every key's models could be read".to_owned()),
            Some(report) if report.text + report.image > 0 => (Icon::Success, t.done, report.summary()),
            Some(report) => (Icon::Info, t.text_muted, report.summary()),
            None => (Icon::Info, t.text_muted, if named { "Their models haven't been read yet" } else { "Its models haven't been read yet" }.to_owned()),
        };
        controls::standing(ui, t, icon, color, &says);
        if named {
            for source in report.iter().flat_map(|report| &report.sources) {
                let (icon, color) = match &source.error {
                    Some(_) => (Icon::Error, t.danger),
                    None if source.pending => (Icon::Clock, t.text_muted),
                    None if source.text + source.image > 0 => (Icon::Success, t.done),
                    None => (Icon::Info, t.text_muted),
                };
                let label = source.key.as_deref().map_or_else(|| "Main key".to_owned(), |name| format!("LiteLLM · {name}"));
                controls::standing(ui, t, icon, color, &format!("{label}: {}", source.summary()));
            }
        }
        let mut change = false;
        controls::entry_buttons(ui, t, |ui| {
            let button = |text| controls::button(text).size(Size::Card);
            let busy = self.waiting.then_some(if named { "Their models are being read" } else { "Its models are being read" });
            if button("Refresh models").enabled(busy).show(ui, t).on_hover_text("Read again which models your LiteLLM keys offer (free)").clicked()
                && let Err(error) = session.dispatch("models.catalog_refresh", &serde_json::json!({}))
            {
                self.notice = Some(error.message);
            }
            if address.is_none() {
                return;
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
