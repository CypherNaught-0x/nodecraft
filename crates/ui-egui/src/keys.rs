//! The API keys panel: list provider accounts, check whether each has a key, add and remove keys.
//!
//! Every action is a `keys.*` command dispatched through the app's session. In the app the
//! `keys.store` service runs on a keychain thread (`engine::secrets::KeyWorker`), so commands
//! answer `{pending: id}` and the outcome arrives later through `KeyResults`. The panel accepts
//! both that and an immediate answer (tests, and the browser build, which keeps keys in the
//! browser's storage for the site). Keys are never shown: only the masked tail the engine returns.
//! A typed key is cleared from the field as soon as it is sent.
//!
//! Accounts are listed from settings (`[keys] accounts`) and never read at startup, since each
//! keychain read can show a prompt; "Check" reads one on request. The browser build also lists
//! the accounts it finds in the site's storage at startup (names only; no key is read).
//!
//! A request the keychain hasn't answered within [`KEYCHAIN_TIMEOUT_S`] (an unlock prompt left
//! open) makes its row say the outcome is unknown, and the row can be used again. The keychain call
//! itself is not cancelled and may still succeed, so the panel keeps following the request (up to
//! [`MAX_PENDING`] at once) and applies its answer when it comes: a late save is remembered, a late
//! removal forgotten. A row shows only its newest request's answer; an older one still updates the
//! remembered accounts, which stays right because the keychain worker answers in request order.
//!
//! At most [`KeySettings::MAX_ACCOUNTS`] accounts are remembered. Saving a key for a new account
//! counts the new accounts with a save still in flight (or unknown) as taken, and is refused before
//! anything is written when the list is full; replacing a listed account's key is always allowed.
//! A save that fails releases its place.
//!
//! "Test" (desktop only) asks the provider whether it accepts the stored key, with a request that
//! costs nothing (`keys.test`, #237): the row says it works, can't be verified (and why), or the
//! error, such as the provider rejecting it.

use std::collections::{BTreeMap, BTreeSet};

use nodecraft_engine::Session;
use nodecraft_engine::secrets::Account;
use nodecraft_engine::settings::KeySettings;
use nodecraft_types::Error;
use serde_json::{Value, json};

use crate::controls::{self, Field, Look, MenuRow, Size, Tile};
use crate::feedback::inline_error;
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::type_roles::Role as Type;

mod endpoints;
pub use endpoints::EndpointChange;
mod litellm;
mod named;
pub(crate) use litellm::is_litellm;
pub use litellm::{ACCOUNT as LITELLM_ACCOUNT, LitellmChange};
pub use named::NamedChange;

/// How long a request may wait for the keychain (an unanswered unlock prompt) before the row
/// says its outcome is unknown and can be used again. A late answer is still applied.
pub const KEYCHAIN_TIMEOUT_S: f64 = 120.0;

/// Most keychain requests the panel follows at once, answered or timed out; more are refused
/// until some are answered, so no answer is ever lost. The keychain worker itself holds far fewer.
pub const MAX_PENDING: usize = 256;

/// Where keys are kept, shown at the top of the panel.
#[cfg(not(target_arch = "wasm32"))]
pub const STORED_WHERE: &str = "Keys are kept in your system keychain, never in projects or settings.";
/// The browser has no keychain (#118): say plainly who else can read the keys.
#[cfg(target_arch = "wasm32")]
pub const STORED_WHERE: &str = "Keys are kept in this browser's storage for this site only, never in projects or settings. \
    Anyone who uses this browser profile can read them, so remove them when you finish on a shared computer.";

/// Standard AWS credentials for Bedrock, signed with SigV4 when no Bedrock API key is stored
/// (#1163); the last two only for temporary credentials. They follow the Bedrock quick pick once
/// it (or one of them) is picked, so the list stays short enough for a small window.
const BEDROCK_AWS: &[&str] = &["bedrock:aws-access-key-id", "bedrock:aws-secret-access-key", "bedrock:aws-session-token", "bedrock:aws-expiration"];

/// Common providers, offered as quick picks.
const PRESETS: &[&str] = &[
    "openai",
    "azure-openai",
    "bedrock",
    "anthropic",
    "deepseek",
    "mistral",
    "groq",
    "xai",
    "together",
    "moonshot",
    "zai",
    "minimax",
    "perplexity",
    "hyperbolic",
    "mira",
    "cohere",
    "openrouter",
    "litellm",
    "fal",
    "magnific",
    "stability",
    "replicate",
    "runway",
    "seedream",
    "tripo",
    "meshy",
    "higgsfield",
    "kling",
    "elevenlabs",
    "bfl",
    "gemini",
    "google-cloud",
    "deepgram",
    "huggingface",
    "comfy-cloud",
];

/// A run that waits for a key (#1261).
pub(crate) struct WaitingRun {
    /// The accounts it needs one for; none when which isn't known.
    pub accounts: BTreeSet<String>,
    pub says: String,
}

/// Whether a key saved for `saved` may be what a run that waits for `wanted` needs: the account itself, or
/// another part of the same credentials, as `bedrock:aws-access-key-id` is where `bedrock` is missing.
pub(crate) fn goes_with(saved: &str, wanted: &str) -> bool {
    let part = |of: &str, whole: &str| of.strip_prefix(whole).is_some_and(|rest| rest.starts_with(':'));
    // A named key (#1272) is a whole one.
    let named = |account: &str| nodecraft_engine::named_keys::split_account(account).is_some();
    if named(saved) || named(wanted) {
        return saved == wanted;
    }
    saved == wanted || part(saved, wanted) || part(wanted, saved)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyStatus {
    /// Not read yet (reading can prompt, so it waits for "Check").
    Unchecked,
    /// A request is with the keychain.
    Waiting,
    /// A key is stored; its masked tail (`…abcd` or `…`).
    Stored(String),
    Missing,
    /// A `keys.test` check is with the provider.
    Testing,
    /// The provider accepted the key; its masked tail.
    Verified(String),
    /// The key (its masked tail) can't be checked for free; why.
    Unverifiable(String, String),
    Failed(String),
    /// The keychain didn't answer in time, so the request may still finish (its answer is applied
    /// when it comes); what the user can do meanwhile.
    Unknown(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Set,
    Remove,
    Status,
    Test,
}

/// A change to the remembered account list, for the host to save in settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountChange {
    /// A key was saved for the account.
    Remember(Account),
    /// The account's key was removed.
    Forget(Account),
    /// A check found a key stored for the account: list it (no key changed).
    Found(Account),
}

/// A request the keychain hasn't answered yet.
#[derive(Debug, Clone)]
struct Request {
    account: Account,
    op: Op,
    /// When it was sent, in egui seconds.
    since: f64,
    /// The panel's own order of requests, to tell newer from older answers.
    seq: u64,
    /// Past the timeout: the row says the outcome is unknown, but the answer is still awaited.
    overdue: bool,
}

pub struct KeysPanel {
    pub open: bool,
    /// Seconds a request may wait for the keychain ([`KEYCHAIN_TIMEOUT_S`]).
    pub timeout_s: f64,
    rows: Vec<(Account, KeyStatus)>,
    loaded: bool,
    account: String,
    key: String,
    /// Requests the keychain hasn't answered, by `pending` id (at most [`MAX_PENDING`]).
    pending: BTreeMap<u64, Request>,
    /// Each listed account's newest request: only its answer may change the row.
    latest: BTreeMap<Account, u64>,
    next_seq: u64,
    /// egui time of the current frame.
    now: f64,
    /// Whether the panel was drawn last frame, to notice it closing.
    was_open: bool,
    confirm_remove: Option<Account>,
    pub notice: Option<String>,
    /// The custom endpoint rows (#962), shown when the host gives settings.
    endpoints: endpoints::Endpoints,
    /// The LiteLLM server's address and models (#1270), where the host gives settings.
    litellm: litellm::Litellm,
    /// The name and address of a key beside the provider's own (#1272).
    named: named::Named,
    /// The run that is asked for again once its key is saved, as the host says each frame.
    pub(crate) waiting: Option<WaitingRun>,
    /// Opened to add a key for a known account: the key's field takes the keyboard.
    focus_key: bool,
}

impl Default for KeysPanel {
    fn default() -> Self {
        Self {
            open: false,
            timeout_s: KEYCHAIN_TIMEOUT_S,
            rows: Vec::new(),
            loaded: false,
            account: String::new(),
            key: String::new(),
            pending: BTreeMap::new(),
            latest: BTreeMap::new(),
            next_seq: 1,
            now: 0.0,
            was_open: false,
            confirm_remove: None,
            notice: None,
            endpoints: endpoints::Endpoints::default(),
            litellm: Default::default(),
            named: Default::default(),
            waiting: None,
            focus_key: false,
        }
    }
}

impl KeysPanel {
    /// Opens the panel to add a key for `account`, unless one is being typed for another.
    pub(crate) fn open_for(&mut self, account: &str) {
        self.open = true;
        if self.key.is_empty() {
            self.edit(account);
            self.focus_key = true;
        }
    }

    /// Fills the form in for the key kept under `account`.
    fn edit(&mut self, account: &str) {
        self.named.forget();
        match nodecraft_engine::named_keys::split_account(account) {
            Some((own, name)) => {
                self.account = own.to_owned();
                self.named.name = name.to_owned();
            }
            None => self.account = account.to_owned(),
        }
    }

    /// The account the form's key is kept under.
    fn form_account(&self) -> String {
        let own = self.account.trim();
        self.named.typed(own).map_or_else(|| own.to_owned(), |name| nodecraft_engine::named_keys::account_of(own, name))
    }

    /// The key a run waited for is saved: back to that run, unless another key is being typed.
    pub(crate) fn finished(&mut self) {
        self.open &= !self.key.is_empty();
    }

    /// The account the next key is for, as typed.
    #[cfg(test)]
    pub(crate) fn typed_account(&self) -> &str {
        &self.account
    }

    /// Whether a request is waiting for the keychain within its timeout.
    pub fn is_waiting(&self) -> bool {
        self.pending.values().any(|request| !request.overdue)
    }

    /// Whether any request is still awaited, including ones past the timeout whose outcome is
    /// unknown (the host keeps polling for their answers, more slowly).
    pub fn is_following(&self) -> bool {
        !self.pending.is_empty()
    }

    /// New accounts with a save in flight or of unknown outcome: they keep a place in the
    /// remembered list until answered.
    pub(crate) fn reserved(&self) -> Vec<Account> {
        let accounts: BTreeSet<&Account> = self.pending.values().filter(|request| request.op == Op::Set).map(|request| &request.account).collect();
        accounts.into_iter().cloned().collect()
    }

    /// Whether a LiteLLM key is on its way to the keychain, so a stored one is about to change.
    pub(crate) fn is_saving_litellm(&self) -> bool {
        self.pending.values().any(|request| request.op == Op::Set && !request.overdue && is_litellm(request.account.as_str()))
    }

    /// Whether a new LiteLLM address, or a named LiteLLM key, waits for its key to be saved: none is set
    /// meanwhile.
    pub(crate) fn litellm_waits(&self) -> bool {
        self.litellm.is_parked() || self.named.waits_for(LITELLM_ACCOUNT)
    }

    /// Whether a key typed now for `address`, called `name`, has to wait for the read in progress.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn litellm_key_waits(&self, name: Option<&str>, address: &str) -> bool {
        self.litellm.is_read_elsewhere(name, address)
    }

    /// Saves the `key` of the new LiteLLM `address`, once the host has cleared the address `before` in
    /// settings. [`Self::take_litellm_change`] then says which of the two to set: the new one when the
    /// keychain has the key, however late it answers, and the one before when it can't be saved.
    pub(crate) fn save_litellm_key(
        &mut self,
        session: &mut Session,
        settings: &KeySettings,
        address: String,
        before: String,
        key: &nodecraft_engine::secrets::Secret,
    ) -> Option<AccountChange> {
        let sent = self.next_seq;
        let change = self.save(session, settings, LITELLM_ACCOUNT, key.expose().to_owned());
        self.litellm.park(address, before, sent);
        self.settle(sent, change.is_some());
        change
    }

    /// As [`Self::save_litellm_key`], for a named key whose `entry` the host took out of settings, where
    /// it was `before`.
    pub(crate) fn save_named_key(
        &mut self,
        session: &mut Session,
        settings: &KeySettings,
        entry: nodecraft_engine::named_keys::NamedKey,
        before: Option<nodecraft_engine::named_keys::NamedKey>,
        key: &nodecraft_engine::secrets::Secret,
    ) -> Option<AccountChange> {
        let sent = self.next_seq;
        let account = nodecraft_engine::named_keys::account_of(&entry.provider, &entry.name);
        let change = self.save(session, settings, &account, key.expose().to_owned());
        self.named.park(entry, before, sent);
        self.settle(sent, change.is_some());
        change
    }

    /// Request `sent` may have been answered at once, with a key that was `saved`, or never sent.
    fn settle(&mut self, sent: u64, saved: bool) {
        if !self.pending.values().any(|request| request.seq == sent) {
            self.litellm.answered(sent, saved);
            self.named.answered(sent, saved);
        }
    }

    /// The entry of a named key the person saved, already checked, for the host to save.
    pub fn take_named_change(&mut self) -> Option<NamedChange> {
        self.named.take_change()
    }

    /// Says why saving a named key failed.
    pub fn named_notice(&mut self, notice: Option<String>) {
        self.named.notice = notice;
    }

    /// Keeps the rows bounded: rows for accounts that are neither remembered nor awaiting an
    /// answer (a failed save, a key the full list couldn't take) are dropped, oldest first, once
    /// there are more than [`KeySettings::MAX_ACCOUNTS`] rows. Such a row known to have no key
    /// (a late removal, then a check) has nothing left to show and goes at once.
    fn prune(&mut self, settings: &KeySettings) {
        let remembered = settings.accounts();
        let busy: BTreeSet<Account> = self.pending.values().map(|request| request.account.clone()).collect();
        self.rows.retain(|(account, status)| *status != KeyStatus::Missing || remembered.contains(account) || busy.contains(account));
        let mut extra = self.rows.len().saturating_sub(KeySettings::MAX_ACCOUNTS);
        if extra > 0 {
            self.rows.retain(|(account, _)| {
                if extra == 0 || remembered.contains(account) || busy.contains(account) {
                    true
                } else {
                    extra -= 1;
                    false
                }
            });
        }
        let rows = &self.rows;
        self.latest.retain(|account, _| busy.contains(account) || rows.iter().any(|(a, _)| a == account));
    }

    /// The listed accounts and what is known about each.
    pub fn rows(&self) -> &[(Account, KeyStatus)] {
        &self.rows
    }

    /// Lists `settings`' accounts the first time the panel is shown.
    fn load(&mut self, settings: &KeySettings) {
        if !self.loaded {
            self.rows = settings.accounts().into_iter().map(|a| (a, KeyStatus::Unchecked)).collect();
            self.loaded = true;
        }
    }

    fn set_status(&mut self, account: &Account, status: KeyStatus) {
        match self.rows.iter_mut().find(|(a, _)| a == account) {
            Some((_, current)) => *current = status,
            None => self.rows.push((account.clone(), status)),
        }
    }

    /// Dispatches a `keys.*` command and records the request or its immediate answer.
    fn send(&mut self, session: &mut Session, op: Op, account: &Account, params: Value) -> Option<AccountChange> {
        let id = match op {
            Op::Set => "keys.set",
            Op::Remove => "keys.remove",
            Op::Status => "keys.status",
            Op::Test => "keys.test",
        };
        if self.pending.len() >= MAX_PENDING {
            self.notice = Some("Too many keychain requests are still waiting for an answer. Try again once some have finished.".into());
            return None;
        }
        match session.dispatch(id, &params) {
            Ok(answer) => match answer.get("pending").and_then(Value::as_u64) {
                Some(request) => {
                    self.notice = None;
                    self.track(request, account, op);
                    None
                }
                None => {
                    self.notice = None;
                    let seq = self.next();
                    self.latest.insert(account.clone(), seq);
                    self.apply(account, op, seq, Ok(answer))
                }
            },
            Err(e) => {
                self.notice = Some(e.message);
                None
            }
        }
    }

    fn next(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        seq
    }

    /// Follows the keychain request `id` until it is answered; it is now the account's newest.
    fn track(&mut self, id: u64, account: &Account, op: Op) {
        let seq = self.next();
        self.latest.insert(account.clone(), seq);
        self.pending.insert(id, Request { account: account.clone(), op, since: self.now, seq, overdue: false });
        self.set_status(account, if op == Op::Test { KeyStatus::Testing } else { KeyStatus::Waiting });
    }

    /// Applies the keychain's answer to request `seq`. The remembered accounts follow every
    /// answer, in the order the keychain gave them; the row only follows the account's newest
    /// request, so an older answer never overwrites what a newer one is doing or said.
    fn apply(&mut self, account: &Account, op: Op, seq: u64, result: Result<Value, Error>) -> Option<AccountChange> {
        let newest = self.latest.get(account) == Some(&seq);
        let answer = match result {
            Ok(answer) => answer,
            Err(e) => {
                if newest {
                    self.set_status(account, KeyStatus::Failed(e.message));
                }
                return None;
            }
        };
        let masked = || answer.get("masked").and_then(Value::as_str).unwrap_or("…").to_owned();
        match op {
            Op::Set => {
                if newest {
                    self.set_status(account, KeyStatus::Stored(masked()));
                }
                Some(AccountChange::Remember(account.clone()))
            }
            Op::Remove => {
                if newest {
                    self.rows.retain(|(a, _)| a != account);
                }
                Some(AccountChange::Forget(account.clone()))
            }
            Op::Status => {
                let stored = answer.get("stored").and_then(Value::as_bool).unwrap_or(false);
                if newest {
                    self.set_status(account, if stored { KeyStatus::Stored(masked()) } else { KeyStatus::Missing });
                }
                // A key found for an account the list lost (or never got) is listed again.
                stored.then(|| AccountChange::Found(account.clone()))
            }
            Op::Test => {
                if newest {
                    let status = match answer.get("result").and_then(Value::as_str) {
                        Some("verified") => KeyStatus::Verified(masked()),
                        _ => KeyStatus::Unverifiable(masked(), answer.get("reason").and_then(Value::as_str).unwrap_or("no free check").to_owned()),
                    };
                    self.set_status(account, status);
                }
                None
            }
        }
    }

    /// Saves `key` for the account named `name`, unless the remembered list (counting the new
    /// accounts already being saved) has no room for it: then nothing is written and the notice
    /// says why. Replacing a listed account's key is always allowed.
    pub(crate) fn save(&mut self, session: &mut Session, settings: &KeySettings, name: &str, key: String) -> Option<AccountChange> {
        let account = match Account::new(name.trim()) {
            Ok(account) => account,
            Err(e) => {
                self.notice = Some(e.to_string());
                return None;
            }
        };
        if !settings.admits(&account, &self.reserved()) {
            self.notice =
                Some(format!("NodeCraft can keep keys for at most {} accounts. Remove one you no longer use, then save again.", KeySettings::MAX_ACCOUNTS));
            return None;
        }
        self.send(session, Op::Set, &account, json!({"account": account.as_str(), "key": key}))
    }

    /// Takes the keychain's answers (from the host's `KeyResults`), matched to this panel's
    /// requests by id. Answers to requests made elsewhere are returned untouched. (Native only:
    /// the browser build has no keychain thread.)
    #[cfg(not(target_arch = "wasm32"))]
    pub fn receive(&mut self, outcomes: Vec<nodecraft_engine::secrets::KeyOutcome>) -> (Vec<AccountChange>, Vec<nodecraft_engine::secrets::KeyOutcome>) {
        let mut changes = Vec::new();
        let mut others = Vec::new();
        for outcome in outcomes {
            match self.pending.remove(&outcome.id) {
                Some(request) => {
                    self.litellm.answered(request.seq, outcome.result.is_ok());
                    self.named.answered(request.seq, outcome.result.is_ok());
                    changes.extend(self.apply(&request.account, request.op, request.seq, outcome.result));
                }
                None => others.push(outcome),
            }
        }
        (changes, others)
    }

    /// Shows the custom endpoints `settings` set (#962), with fields to change them. The host
    /// calls it each frame the panel is open, where it can save them.
    /// `None` when there are no settings to save them in: the rows aren't offered.
    pub fn sync_endpoints(&mut self, settings: Option<&nodecraft_engine::settings::ProviderSettings>) {
        self.named.sync(settings);
        match settings {
            Some(settings) => self.endpoints.sync(settings),
            None => self.endpoints.forget(),
        }
    }

    /// Addresses the person saved or reset, already checked, for the host to save.
    pub fn take_endpoint_changes(&mut self) -> Vec<EndpointChange> {
        self.endpoints.take_changes()
    }

    /// Shows the LiteLLM servers `settings` name, whether their models are `waiting` to be read, and which
    /// servers are being asked now. The host calls it each frame the panel is open, where it can save the
    /// address; `None` leaves them out.
    pub fn sync_litellm(
        &mut self,
        settings: Option<&nodecraft_engine::settings::ProviderSettings>,
        waiting: bool,
        reading: &[nodecraft_engine::model_catalogs::Source],
    ) {
        match settings {
            Some(settings) => self.litellm.sync(settings, waiting, reading),
            None => self.litellm.forget(),
        }
    }

    /// The LiteLLM address the person saved or removed, already checked, for the host to save.
    pub fn take_litellm_change(&mut self) -> Option<LitellmChange> {
        self.litellm.take_change()
    }

    /// Says why saving the LiteLLM address failed.
    pub fn litellm_notice(&mut self, notice: Option<String>) {
        self.litellm.notice = notice;
    }

    /// What the endpoint rows say last went wrong.
    #[cfg(test)]
    pub(crate) fn endpoint_notice_text(&self) -> Option<&str> {
        self.endpoints.notice.as_deref()
    }

    /// Says why saving an address failed, under the endpoint rows.
    pub fn endpoint_notice(&mut self, notice: Option<String>) {
        self.endpoints.notice = notice;
    }

    /// Draws the panel (when open) and returns account-list changes to save.
    pub fn show(&mut self, ctx: &egui::Context, session: &mut Session, settings: &KeySettings, t: &Tokens) -> Vec<AccountChange> {
        let mut changes = Vec::new();
        if !self.open {
            // Closed some other way (the toolbar button): still forget anything typed.
            if self.was_open {
                self.forget_typed(ctx);
                self.endpoints.forget();
                self.litellm.forget();
                self.named.forget();
                self.confirm_remove = None;
                self.was_open = false;
            }
            return changes;
        }
        self.was_open = true;
        self.tick(ctx.input(|i| i.time));
        self.load(settings);
        self.prune(settings);
        let mut open = self.open;
        let width = t.side_panel_width.min(crate::floating::body_width(ctx, t));
        let panel = crate::floating::panel(ctx, "API keys", egui::Id::new("nodecraft.keys"), crate::floating::Home::RightTop, t);
        panel.open(&mut open).default_width(width).show(ctx, |ui| {
            explain(ui, t, STORED_WHERE);
            controls::section_head(ui, t, "Your keys", "");
            let rows = self.rows.clone();
            if rows.is_empty() {
                controls::note(ui, t, "No keys yet.");
            }
            for (account, status) in &rows {
                changes.extend(self.row(ui, session, account, status, t));
            }
            if self.litellm.server(ui, session, t) {
                self.edit(LITELLM_ACCOUNT);
            }
            controls::section_head(ui, t, "Add or replace a key", "");
            changes.extend(self.add_key(ui, session, settings, t));
            self.endpoints.show(ui, self.account.trim(), t);
        });
        if !open {
            // Closing forgets anything typed: the key lives only in the keychain.
            self.forget_typed(ctx);
            self.endpoints.forget();
            self.litellm.forget();
            self.named.forget();
            self.confirm_remove = None;
        }
        self.open = open;
        changes
    }

    /// A stored key: whose it is, what is known about it, and what can be done with it.
    fn row(&mut self, ui: &mut egui::Ui, session: &mut Session, account: &Account, status: &KeyStatus, t: &Tokens) -> Option<AccountChange> {
        let (icon, color, text) = match status {
            KeyStatus::Unchecked => (None, t.text_muted, "Not checked".to_owned()),
            KeyStatus::Waiting => (Some(Icon::Clock), t.text_muted, "Waiting for the keychain…".to_owned()),
            KeyStatus::Stored(masked) => (Some(Icon::Lock), t.text_muted, format!("Stored {masked}")),
            KeyStatus::Missing => (None, t.text_muted, "No key".to_owned()),
            KeyStatus::Testing => (Some(Icon::Clock), t.text_muted, "Asking the provider…".to_owned()),
            KeyStatus::Verified(masked) => (Some(Icon::Success), t.done, format!("Stored {masked}, works: the provider accepted it")),
            KeyStatus::Unverifiable(masked, why) => (Some(Icon::Info), t.text_muted, format!("Stored {masked}, can't verify: {why}")),
            KeyStatus::Failed(why) => (Some(Icon::Error), t.danger, why.clone()),
            KeyStatus::Unknown(what) => (Some(Icon::Warning), t.stale, what.clone()),
        };
        let id = account.as_str();
        let own = nodecraft_engine::named_keys::split_account(id);
        let name = account_name(own.map_or(id, |(own, _)| own));
        let address = self.named.address_of(id).map(str::to_owned);
        let mut change = None;
        controls::entry(ui, t, Tile::Letter(name), 0.0, |ui| {
            ui.horizontal(|ui| {
                match own {
                    Some((_, key)) => ui.label(Type::Name.text(format!("{name} · {key}"), t.text)),
                    None => ui.label(Type::Name.text(name, t.text)),
                };
                if let Some(address) = &address {
                    ui.add(egui::Label::new(Type::Hint.text(address, t.text_muted)).truncate()).on_hover_text("Where this key is sent");
                } else if !name.eq_ignore_ascii_case(id) {
                    ui.add(egui::Label::new(Type::Hint.text(id, t.text_muted)).truncate()).on_hover_text("The name this key is kept under");
                }
            });
            match icon {
                Some(icon) => controls::standing(ui, t, icon, color, &text),
                None => controls::note(ui, t, &text),
            };
            controls::entry_buttons(ui, t, |ui| {
                let busy =
                    matches!(status, KeyStatus::Waiting | KeyStatus::Testing).then_some("Waiting for the keychain or the provider; try again once it answers");
                let ask = |text| controls::button(text).size(Size::Card).enabled(busy);
                let params = || json!({"account": id});
                if ask("Check").show(ui, t).on_hover_text("Look whether a key is stored").clicked() {
                    change = self.send(session, Op::Status, account, params());
                }
                // The browser can't send the check (keys.test is unsupported there).
                if cfg!(not(target_arch = "wasm32")) && ask("Test").show(ui, t).on_hover_text("Ask the provider whether it accepts this key (free)").clicked() {
                    change = self.send(session, Op::Test, account, params());
                }
                if own.is_some() && ask("Edit").show(ui, t).on_hover_text("Change its address or replace it, in the form below").clicked() {
                    self.edit(id);
                }
                if self.confirm_remove.as_ref() != Some(account) {
                    if ask("Remove").look(Look::Danger).show(ui, t).clicked() {
                        self.confirm_remove = Some(account.clone());
                    }
                } else if ask("Confirm remove").look(Look::DangerFinal).show(ui, t).clicked() {
                    self.confirm_remove = None;
                    change = self.send(session, Op::Remove, account, params());
                }
            });
        });
        change
    }

    /// The form for a key: whose it is, and the key.
    fn add_key(&mut self, ui: &mut egui::Ui, session: &mut Session, settings: &KeySettings, t: &Tokens) -> Option<AccountChange> {
        ui.spacing_mut().item_spacing.y = t.space_m;
        let shown = if self.account.is_empty() { "Choose a provider" } else { account_name(&self.account) };
        let mut chosen = None;
        Field { label: "Provider", ..Default::default() }.choice(ui, t, shown, |ui| {
            let aws = self.account == "bedrock" || BEDROCK_AWS.contains(&self.account.as_str());
            for preset in PRESETS {
                let more = if *preset == "bedrock" && aws { BEDROCK_AWS } else { &[] };
                for id in std::iter::once(preset).chain(more) {
                    let row = MenuRow { name: account_name(id), detail: Some(id), chosen: Some(self.account == *id), ..Default::default() };
                    if row.show(ui, t).clicked() {
                        chosen = Some(*id);
                    }
                }
            }
        });
        if let Some(id) = chosen {
            self.edit(id);
        }
        let field =
            Field { label: "Account", hint: Some(account_hint(&self.account).unwrap_or(ACCOUNT_HINT)), empty: Some("e.g. openai"), ..Default::default() };
        field.text(ui, t, &mut self.account);
        if self.account == "runway" {
            ui.hyperlink_to(egui::RichText::new("Powered by Runway").underline(), "https://runwayml.com");
        }
        self.about_the_key(ui, session, t);
        let own = self.account.trim().to_owned();
        self.named.fields(ui, &own, t);
        let named = self.named.typed(&own).is_some();
        let litellm = !named && self.litellm.asks(&self.account);
        if litellm {
            let stored = self.rows.iter().any(|(account, status)| account.as_str() == LITELLM_ACCOUNT && *status != KeyStatus::Missing);
            self.litellm.field(ui, t, stored && self.key.trim().is_empty());
        }
        let paste = if litellm { "Paste its key, if it needs one" } else { "Paste the key" };
        let key = Field { label: "Key", empty: Some(paste), secret: true, id: Some(Self::key_field()), ..Default::default() };
        let key = key.text(ui, t, &mut self.key);
        if self.focus_key {
            // Asked for until it is there: what opened the panel may be a dialog, which keeps the
            // keyboard for the frame it closes in.
            self.focus_key = !key.has_focus();
            key.request_focus();
            key.scroll_to_me(Some(egui::Align::Center));
        }
        ui.spacing_mut().item_spacing.y = t.space_s;
        if let Some(notice) = &self.notice {
            inline_error(ui, t, notice);
        }
        let typed = !self.key.trim().is_empty();
        let empty = if named {
            self.litellm.refuses_named(&own, self.named.typed(&own), self.named.url(), typed).or_else(|| self.named.refuses(&own, typed))
        } else if litellm {
            self.litellm.refuses(typed)
        } else {
            (!typed).then_some("Paste a key first")
        };
        if !crate::floating::answers(ui, t, |ui| controls::button("Save").look(Look::Primary).enabled(empty).show(ui, t).clicked()) {
            return None;
        }
        let name = self.account.clone();
        if litellm || named {
            let key = match typed.then(|| nodecraft_engine::secrets::Secret::new(&self.key)).transpose() {
                Ok(key) => key,
                Err(error) => {
                    self.notice = Some(error.to_string());
                    return None;
                }
            };
            if named {
                if self.named.save(&own, key) {
                    self.forget_typed(ui.ctx());
                }
                return None;
            }
            let key = self.litellm.save(key);
            // Kept only when the address can't be used, to be saved once that is mended.
            if self.litellm.notice.is_none() {
                self.forget_typed(ui.ctx());
            }
            return self.save(session, settings, &name, key?.expose().to_owned());
        }
        // The field (and its undo history) is cleared whatever happens: the key lives only in the
        // keychain.
        let key = std::mem::take(&mut self.key);
        self.forget_typed(ui.ctx());
        self.save(session, settings, &name, key)
    }

    /// Where the chosen provider's key is made, what it opens, and which run waits for it.
    fn about_the_key(&self, ui: &mut egui::Ui, session: &Session, t: &Tokens) {
        use nodecraft_engine::provider_guide;
        let account = self.account.trim();
        if let Some(waiting) =
            self.waiting.as_ref().filter(|waiting| waiting.accounts.is_empty() || waiting.accounts.iter().any(|wanted| goes_with(&self.form_account(), wanted)))
        {
            controls::standing(ui, t, Icon::Clock, t.text_muted, &waiting.says);
        }
        let models = session.generation_catalog().map_or(0, |snapshot| provider_guide::models_opened(snapshot.run_catalog().catalog(), account));
        let page = provider_guide::key_page(account);
        if models == 0 && page.is_none() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_s;
            if let Some(page) = page {
                let site = page.trim_start_matches("https://").split('/').next().unwrap_or(page);
                ui.hyperlink_to(egui::RichText::new(format!("Get a key at {site}")).underline(), page).on_hover_text(page);
            }
            if models > 0 {
                controls::note(ui, t, &format!("The key opens {models} model{}.", if models == 1 { "" } else { "s" }));
            }
        });
    }

    /// The key field's id, so its undo history can be cleared.
    fn key_field() -> egui::Id {
        egui::Id::new("nodecraft.keys.key")
    }

    /// Clears the typed key and the field's undo history, which would otherwise bring it back.
    fn forget_typed(&mut self, ctx: &egui::Context) {
        self.key.clear();
        if let Some(mut state) = egui::TextEdit::load_state(ctx, Self::key_field()) {
            state.clear_undoer();
            state.store(ctx, Self::key_field());
        }
    }

    /// Advances the panel's clock to `now` (egui seconds) and marks requests the keychain hasn't
    /// answered in time as of unknown outcome, so the row can be used again. The host calls it
    /// every frame, open or not.
    pub fn tick(&mut self, now: f64) {
        self.now = now;
        self.expire();
    }

    /// Requests past the timeout stay followed (their answer is still applied), but their row
    /// says the outcome is unknown and what to do.
    fn expire(&mut self) {
        let (now, limit) = (self.now, self.timeout_s);
        let mut late = Vec::new();
        for request in self.pending.values_mut() {
            if !request.overdue && now - request.since > limit {
                request.overdue = true;
                late.push((request.account.clone(), request.op, request.seq));
            }
        }
        for (account, op, seq) in late {
            if self.latest.get(&account) == Some(&seq) {
                self.set_status(&account, KeyStatus::Unknown(unknown_outcome(op).into()));
            }
        }
    }
}

/// A sentence that explains, in a floating panel as wide as that opens: a wider one doesn't wrap it into
/// fewer lines, which would make the panel shorter under the pointer that widens it.
fn explain(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    ui.scope(|ui| {
        if !crate::floating::in_dock(ui) {
            ui.set_max_width(ui.available_width().min(t.side_panel_width - t.space_l * 2.0));
        }
        controls::note(ui, t, text);
    });
}

/// What the account field is for.
const ACCOUNT_HINT: &str = "Choosing a provider fills this in.";

/// What people call an account: the provider's name, or what a credential of its own is.
fn account_name(account: &str) -> &str {
    match account {
        "bedrock:aws-access-key-id" => "AWS access key ID",
        "bedrock:aws-secret-access-key" => "AWS secret access key",
        "bedrock:aws-session-token" => "AWS session token",
        "bedrock:aws-expiration" => "AWS expiry time",
        // An endpoint's own key is named after its provider.
        _ => nodecraft_engine::provider_names::provider_name(account),
    }
}

/// What to store under an account whose key isn't simply an API key.
fn account_hint(account: &str) -> Option<&'static str> {
    Some(match account {
        "bedrock" => "A Bedrock API key. To use AWS access keys instead, store them under the bedrock:aws-… accounts; the API key wins when both are stored.",
        "bedrock:aws-access-key-id" => {
            "The AWS access key ID (AKIA… or, for temporary credentials, ASIA…). Bedrock signs with it when no bedrock API key is stored."
        }
        "bedrock:aws-secret-access-key" => "The secret access key that belongs to bedrock:aws-access-key-id.",
        "bedrock:aws-session-token" => "Temporary credentials only: the session token. Also store its expiry as bedrock:aws-expiration.",
        "bedrock:aws-expiration" => "Temporary credentials only: when they expire, as an RFC 3339 time such as 2026-11-08T20:00:00Z.",
        _ => return None,
    })
}

/// What a row says when the keychain hasn't answered `op` in time.
fn unknown_outcome(op: Op) -> &'static str {
    match op {
        Op::Set => "No answer from the keychain yet (is an unlock prompt open?). The key may still be saved; this updates when it answers, or Check later.",
        Op::Remove => {
            "No answer from the keychain yet (is an unlock prompt open?). The key may still be removed; this updates when it answers, or Check later."
        }
        Op::Status | Op::Test => "No answer from the keychain yet (is an unlock prompt open?). Try again.",
    }
}

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
