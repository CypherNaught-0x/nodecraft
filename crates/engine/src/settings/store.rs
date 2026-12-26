//! `config.toml` shared by every open window. The upstream store writes all of a window's values;
//! this one first takes over what another window (or a hand edit) changed since this one last saw
//! the file, so that a window writes only what it changed itself.
use super::{AgentSettings, AppearanceSettings, AutomationSettings, BudgetSettings, CanvasSettings, ExportSettings, KeySettings};
use super::{
    Location, MediaSettings, NodeCraftSettings, NoticeSettings, OpenOptions, ProjectSettings, ProviderSettings, RunSettings, ShareSettings, UpdateSettings,
};
use craft_settings::document;
use craft_settings::migrate::{Upgrade, upgrade};
use craft_settings::store::retry_delay;
use craft_settings::{LoadReport, SaveStatus, SettingsError, TickResult};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Held while the file is read, merged and replaced, so two windows never do that at once.
const LOCK: &str = ".config.lock";
/// How often, and how far apart, a lock another window holds is tried. Then the file is written
/// all the same: a window that hangs must not keep the others from saving.
const LOCK_TRIES: u32 = 200;
const LOCK_WAIT: Duration = Duration::from_millis(5);

macro_rules! every_key {
    ($($section:ident: $type:ident { $($key:ident),+ $(,)? })+) => {
        /// Every key `config.toml` can hold, as `section.key`.
        pub const KEYS: &[&str] = &[$($(concat!(stringify!($section), ".", stringify!($key)),)+)+];

        /// Puts the keys that changed from `base` to `theirs`, and not from `base` to `mine`, in `mine`.
        fn take_theirs(mine: &mut NodeCraftSettings, base: &NodeCraftSettings, theirs: &NodeCraftSettings) {
            // Without `..`: a section or a key added to the settings doesn't build until it is listed.
            let NodeCraftSettings { $($section),+ } = theirs;
            $({
                let $type { $($key),+ } = $section;
                $(if mine.$section.$key == base.$section.$key && *$key != base.$section.$key {
                    mine.$section.$key = $key.clone();
                })+
            })+
        }
    };
}

every_key! {
    appearance: AppearanceSettings { theme, motion, interface_size }
    canvas: CanvasSettings { scroll, zoom_speed, minimap }
    keys: KeySettings { accounts, changed }
    providers: ProviderSettings {
        comfyui, comfyui_default, litellm_url, azure_openai_url, bedrock_region, google_cloud_location, base_urls, keys, install_salt,
    }
    projects: ProjectSettings { recent }
    updates: UpdateSettings { check, channel, dismissed }
    media: MediaSettings { ffmpeg, ffprobe }
    agent: AgentSettings { endpoint, model, base_url, mode, budget_usd_cents, open }
    share: ShareSettings { relay, name }
    budgets: BudgetSettings { per_call_usd_cents, session_usd_cents, project_usd_cents, total_usd_cents }
    automation: AutomationSettings { mcp_server, mcp_port }
    export: ExportSettings { include_recipe }
    notices: NoticeSettings { runs }
    runs: RunSettings { start_without_asking, at_most_usd_cents }
}

/// `mine` with what `theirs` added since `base`, and without what it removed.
fn merge_list(mine: &mut Vec<String>, base: &[String], theirs: &[String]) {
    if mine.as_slice() == base || theirs == base {
        return;
    }
    let base: BTreeSet<&String> = base.iter().collect();
    let kept: BTreeSet<&String> = theirs.iter().collect();
    mine.retain(|item| kept.contains(item) || !base.contains(item));
    let have: BTreeSet<String> = mine.iter().cloned().collect();
    mine.extend(theirs.iter().filter(|item| !base.contains(item) && !have.contains(*item)).cloned());
}

/// [`merge_list`] for the recent projects, which are newest first and only so many: what this window
/// opened since `base`, then what the file has, so that the project another window opened last isn't
/// the first to drop out.
fn merge_recent(mine: &mut ProjectSettings, base: &ProjectSettings, theirs: &ProjectSettings) {
    if mine == base || theirs == base {
        return;
    }
    let (ours, was) = (mine.recent(), base.recent());
    // What wasn't opened here since stands at the end, in the order it had.
    let mut end = was.len();
    let same = ours.iter().rev().take_while(|path| {
        let at = was.iter().take(end).position(|old| old == *path);
        end = at.unwrap_or_default();
        at.is_some()
    });
    let opened = ours.len().saturating_sub(same.count());
    let gone = |path: &String| was.contains(path) && !ours.contains(path);
    let recent = ours.iter().take(opened).cloned().chain(theirs.recent().into_iter().filter(|path| !gone(path))).collect();
    mine.recent = ProjectSettings { recent }.recent();
}

/// NodeCraft's settings and the file they are kept in (native only).
#[derive(Debug)]
pub struct SettingsStore {
    inner: craft_settings::SettingsStore<NodeCraftSettings>,
    /// The values as this window last saw or wrote them in the file.
    base: NodeCraftSettings,
    /// This window changed something the file doesn't have yet.
    dirty: bool,
    due: Option<Instant>,
    failures: u32,
    debounce: Duration,
    /// The values before other windows' came in, until somebody asks.
    merged: Option<Box<NodeCraftSettings>>,
}

impl SettingsStore {
    /// Opens the settings for `location`. Never fails; problems are in the report.
    pub fn open(location: Location) -> (Self, LoadReport) {
        Self::open_with(OpenOptions::new(location))
    }

    pub fn open_with(mut options: OpenOptions<NodeCraftSettings>) -> (Self, LoadReport) {
        let debounce = options.debounce;
        let name = <NodeCraftSettings as craft_settings::Settings>::APP_ID;
        options.probe = super::with_config_dir_var(name, options.probe);
        let (inner, mut report) = craft_settings::SettingsStore::open_with(options);
        // The log names the variable that was read.
        report.rule = report.rule.replace(&craft_settings::paths::env_var_name(name), super::CONFIG_DIR_VAR);
        let (base, dirty) = (inner.get().clone(), inner.is_dirty());
        (Self { inner, base, dirty, due: None, failures: 0, debounce, merged: None }, report)
    }

    /// The settings folder; `None` when the settings are in memory only.
    pub fn dir(&self) -> Option<&Path> {
        self.inner.dir()
    }

    /// The settings file; `None` when the settings are in memory only.
    pub fn path(&self) -> Option<&Path> {
        self.inner.path()
    }

    pub fn is_persistent(&self) -> bool {
        self.inner.is_persistent()
    }

    /// The settings now. In memory; cheap to call every frame.
    pub fn get(&self) -> &NodeCraftSettings {
        self.inner.get()
    }

    /// Whether the file is never written; the load report says why.
    pub fn is_read_only(&self) -> bool {
        self.inner.is_read_only()
    }

    /// Damaged files found and moved aside while saving. Drains the list.
    pub fn take_moved_aside(&mut self) -> Vec<PathBuf> {
        self.inner.take_moved_aside()
    }

    /// Changes the settings. Returns true, and schedules a save, only if that changed anything.
    pub fn update(&mut self, f: impl FnOnce(&mut NodeCraftSettings)) -> bool {
        let changed = self.inner.update(f);
        if changed && self.is_persistent() {
            self.dirty = true;
            // A save that failed waits for its turn all the same.
            if self.failures == 0 {
                self.due = Instant::now().checked_add(self.debounce);
            }
        }
        changed
    }

    /// Saves what is waiting once it is due. Call every frame, and again at `next_deadline`.
    pub fn tick(&mut self, now: Instant) -> TickResult {
        if !self.dirty || self.is_read_only() {
            return TickResult { status: SaveStatus::Idle, next_deadline: None };
        }
        if let Some(due) = self.due.filter(|due| now < *due) {
            return TickResult { status: SaveStatus::Pending, next_deadline: Some(due) };
        }
        match self.save() {
            Ok(()) => TickResult { status: SaveStatus::Saved, next_deadline: None },
            Err(error) => {
                self.failures = self.failures.saturating_add(1);
                self.due = now.checked_add(retry_delay(self.failures));
                TickResult { status: SaveStatus::Failed(error), next_deadline: self.due }
            }
        }
    }

    /// Saves now, on exit too. The file is made even when nothing changed, so that it can be found.
    pub fn flush(&mut self) -> Result<(), SettingsError> {
        let there = self.path().is_none_or(Path::exists);
        if !self.is_read_only() && !self.dirty && there {
            return Ok(());
        }
        self.save()
    }

    /// [`Self::flush`], and writes everything again where the file can't be used as it is, though
    /// nothing changed here.
    pub fn repair(&mut self) -> Result<(), SettingsError> {
        let sound = self.dir().is_none_or(|dir| matches!(super::read_at(dir), Some((_, true))));
        if !sound && !self.is_read_only() {
            let same = self.get().clone();
            // The upstream store writes only what changed.
            self.inner.update(|settings| settings.notices.runs = !settings.notices.runs);
            self.inner.update(|settings| *settings = same);
            self.dirty = true;
        }
        self.flush()
    }

    /// Takes over what other windows, or a hand edit, changed in the file since this window last
    /// saw it. What this window changed and hasn't saved stays. Whether anything came in is what
    /// [`Self::take_merged`] says.
    pub fn refresh(&mut self) {
        let Some((theirs, true)) = self.dir().and_then(super::read_at) else { return };
        let mut mine = self.get().clone();
        merge_recent(&mut mine.projects, &self.base.projects, &theirs.projects);
        merge_list(&mut mine.keys.accounts, &self.base.keys.accounts, &theirs.keys.accounts);
        // Both may have saved a key, each of another account.
        for (account, at) in &theirs.keys.changed {
            let mine = mine.keys.changed.entry(account.clone()).or_default();
            *mine = (*mine).max(*at);
        }
        take_theirs(&mut mine, &self.base, &theirs);
        let before = self.get();
        // Without it ComfyUI is off, and a new one would forget which runs were this install's.
        if mine.providers.install_salt.trim().is_empty() {
            mine.providers.install_salt.clone_from(&before.providers.install_salt);
        }
        if mine != *before {
            let before = Box::new(before.clone());
            self.inner.update(|settings| *settings = mine);
            self.merged.get_or_insert(before);
        }
        self.base = theirs;
    }

    /// The settings as they were before values of other windows came in, if any did since this was
    /// last asked. Whoever uses the settings must then use the new ones.
    pub fn take_merged(&mut self) -> Option<Box<NodeCraftSettings>> {
        self.merged.take()
    }

    /// Takes a value this window emptied out of the file: the upstream store writes only what there is
    /// and leaves every other key where it was, so an address or a path that was cleared came back at
    /// the next start.
    fn drop_emptied(&self) -> Result<(), SettingsError> {
        if self.is_read_only() {
            return Ok(());
        }
        let Some((path, Ok(mut doc))) = self.dir().and_then(|dir| Some((self.path()?, document::parse(&super::read_text(dir)?)))) else { return Ok(()) };
        let (Ok(before), Ok(after)) = (serde_json::to_value(&self.base), serde_json::to_value(self.get())) else { return Ok(()) };
        // One the upstream store won't write either, and says why.
        if !matches!(upgrade::<NodeCraftSettings>(&mut doc), Ok(done) if !matches!(done, Upgrade::Newer { .. })) {
            return Ok(());
        }
        let mut places = Vec::new();
        emptied(&before, &after, &[], &mut places);
        let mut dropped = false;
        for place in &places {
            let Some((key, tables)) = place.split_last() else { continue };
            let table = tables.iter().try_fold(doc.as_item_mut(), |item, table| item.get_mut(table));
            dropped |= table.and_then(|table| table.as_table_like_mut()).is_some_and(|table| table.remove(key).is_some());
        }
        if dropped {
            craft_atomic::WriteOptions::default().atomic_write(path, document::render(&doc).as_bytes())?;
        }
        Ok(())
    }

    fn save(&mut self) -> Result<(), SettingsError> {
        let _lock = self.dir().and_then(lock);
        self.refresh();
        self.drop_emptied()?;
        self.inner.flush()?;
        self.base = self.get().clone();
        (self.dirty, self.due, self.failures) = (false, None, 0);
        Ok(())
    }
}

/// The places, key by key, of what `before` holds and `after` no longer does.
fn emptied<'a>(before: &'a Value, after: &Value, at: &[&'a str], found: &mut Vec<Vec<&'a str>>) {
    for (key, was) in before.as_object().into_iter().flatten().filter(|(_, was)| !was.is_null()) {
        let place = [at, &[key.as_str()]].concat();
        match after.get(key).filter(|now| !now.is_null()) {
            None => found.push(place),
            Some(now) => emptied(was, now, &place, found),
        }
    }
}

/// The lock of the settings in `dir`, held until it is dropped; `None` where there can't be one.
fn lock(dir: &Path) -> Option<File> {
    let file = File::options().read(true).write(true).create(true).truncate(false).open(dir.join(LOCK)).ok()?;
    for _ in 0..LOCK_TRIES {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(TryLockError::WouldBlock) => std::thread::sleep(LOCK_WAIT),
            Err(TryLockError::Error(_)) => return None,
        }
    }
    None
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
