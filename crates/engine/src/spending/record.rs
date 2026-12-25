//! The programs' common spending record: the `spending` folder beside the settings.
//!
//! - `lock` is held, as a lock of the operating system's, for every look into the folder and every
//!   change of it. A program that dies lets go of it at once, and nobody ever replaces a file another
//!   program has open.
//! - `app.total.json` is what the app's own usage log comes to, with `app.lock` held for as long as the
//!   app runs. While it doesn't run, its run journal is read instead: that is where its log is.
//! - Each other program (a run of `nodecraft-cli`, a second window) has `<id>.log.json`, its usage log,
//!   `<id>.total.json`, what that comes to, and holds `<id>.lock`. Once its lock is free it has ended or
//!   crashed. The app then takes its log into its own and removes the files; until then they count.
//!   Without the app the next program puts many such logs together in one.
//!
//! What can't be read is an error, never nothing.
use super::{HeldRecord, LastRuns, Outside, SharedSpending, Told, Wait};
use crate::run_journal::{FileJournal, JournalStore};
use nodecraft_exec::cost::{Budgets, MAX_PROJECTS, MAX_TOTAL_MICROS, UsageLog};
use nodecraft_types::{Error, ErrorKind, Money};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// The folder's name in the settings folder.
pub const FOLDER: &str = "spending";
const LOCK: &str = "lock";
const APP: &str = "app";
const TOTAL: &str = ".total.json";
const LOG: &str = ".log.json";
const ALIVE: &str = ".lock";
const VERSION: u32 = 1;
/// Largest file of totals read: room for [`MAX_PROJECTS`] projects in several currencies.
const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// Largest usage log read, as the run journal's.
const MAX_LOG_BYTES: u64 = crate::run_journal::MAX_JOURNAL_BYTES as u64;
/// Most programs counted. Those that ended are put together long before.
const MAX_PROGRAMS: usize = 4096;
/// Logs of ended programs left lying before the next program puts them in one.
const TIDY_AT: usize = 8;
/// Charges in one file of ended programs' logs; past it another is begun.
const MAX_TIDIED: usize = 50_000;
const LOCK_POLL: Duration = Duration::from_millis(5);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TotalFile {
    version: u32,
    spent: Outside,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LogFile {
    version: u32,
    usage: UsageLog,
}

/// Which program this is.
enum Role {
    /// The app's window that keeps the run journal.
    App,
    /// Another window of the app.
    Window,
    /// Any other. With `caps` it is held to the caps saved in the settings, read again for each job.
    Guest { caps: bool },
}

/// Whether the app ran when its journal was read, and that file's size and time.
type JournalStamp = (bool, u64, Option<SystemTime>);

/// See the module docs.
pub struct SpendingRecord {
    /// The settings folder.
    settings: PathBuf,
    dir: PathBuf,
    /// The app's run journal, which holds its usage log.
    journal: PathBuf,
    role: Role,
    id: String,
    /// This program's own lock, held until it ends.
    alive: Mutex<Option<File>>,
    /// What the app's journal came to when it was last read, with its size and time.
    read: Mutex<Option<(u64, Option<SystemTime>, Outside)>>,
    /// The last runs in the app's journal when it was last read.
    app_runs: Mutex<Option<(JournalStamp, LastRuns)>>,
    /// Ended programs whose log can't be taken over: their totals count, and the logs aren't read again.
    kept: Mutex<BTreeSet<String>>,
    /// The caps as a window last read them in the settings, `None` until it could.
    seen: Mutex<Option<Budgets>>,
    trouble: Mutex<Option<String>>,
}

/// Where the desktop app keeps its run journal in `settings`.
pub fn app_journal(settings: &Path) -> PathBuf {
    settings.join("recovery").join("runs.json")
}

fn failed(what: impl Into<String>) -> Error {
    Error::new(ErrorKind::Internal, what)
}

/// What can't be read, by its name only: messages leave the computer, folders shouldn't.
fn unreadable(name: &str, why: impl std::fmt::Display) -> Error {
    failed(format!(
        "what other NodeCraft programs spent isn't known: {name} in the {FOLDER} folder of NodeCraft's settings {why}. Move that file away to go on without counting it"
    ))
}

/// The lower of two caps; `None` is no cap.
fn lower(one: Option<Money>, other: Option<Money>) -> Option<Money> {
    match (one, other) {
        (Some(one), Some(other)) => Some(if other.micros < one.micros { other } else { one }),
        (one, other) => one.or(other),
    }
}

/// The cap that holds: the one that changed since `base`, or the lower where both did.
fn merged(mine: Option<Money>, base: Option<Money>, saved: Option<Money>) -> Option<Money> {
    if mine == base {
        saved
    } else if saved == base {
        mine
    } else {
        lower(mine, saved)
    }
}

fn new_id() -> Result<String, Error> {
    let mut id = [0u8; 8];
    getrandom::fill(&mut id).map_err(|_| failed("no random numbers for the spending record"))?;
    Ok(id.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn is_id(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The bytes of `path`, `None` when it isn't there.
fn read_file(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("couldn't be opened ({error})")),
    };
    let mut bytes = Vec::new();
    file.take(max.saturating_add(1)).read_to_end(&mut bytes).map_err(|error| format!("couldn't be read ({error})"))?;
    if u64::try_from(bytes.len()).map_or(true, |n| n > max) {
        return Err("is too large".into());
    }
    Ok(Some(bytes))
}

/// Refuses a file of another version by its number, before the rest is looked at.
fn versioned<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, String> {
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    match serde_json::from_slice::<Version>(bytes) {
        Ok(found) if found.version != VERSION => return Err("was written by a newer NodeCraft".into()),
        Ok(_) => {}
        Err(_) => return Err("is damaged".into()),
    }
    serde_json::from_slice(bytes).map_err(|_| "is damaged".into())
}

fn read_total(path: &Path) -> Result<Option<Outside>, String> {
    let Some(bytes) = read_file(path, MAX_TOTAL_BYTES)? else { return Ok(None) };
    let file: TotalFile = versioned(&bytes)?;
    let sums = std::iter::once(&file.spent.total).chain(file.spent.projects.values());
    let sound = sums.flat_map(|sums| sums.iter()).all(|(currency, money)| money.currency == *currency && money.micros <= MAX_TOTAL_MICROS);
    if !sound || file.spent.projects.len() > MAX_PROJECTS {
        return Err("is damaged".into());
    }
    Ok(Some(file.spent))
}

fn read_log(path: &Path) -> Result<Option<UsageLog>, String> {
    let Some(bytes) = read_file(path, MAX_LOG_BYTES)? else { return Ok(None) };
    versioned::<LogFile>(&bytes).map(|file| Some(file.usage))
}

fn write_file(path: &Path, value: &impl Serialize, max: u64) -> Result<(), Error> {
    let bytes = serde_json::to_vec(value).map_err(|_| failed("the spending record can't be encoded"))?;
    if u64::try_from(bytes.len()).map_or(true, |n| n > max) {
        return Err(failed("the spending record is too large to save"));
    }
    craft_atomic::atomic_write(path, &bytes).map_err(|error| failed(format!("the spending record can't be saved ({error})")))
}

/// Takes the lock in `file`; `None` when another program has it for longer than `wait`.
fn take(file: File, wait: Duration) -> Result<Option<File>, Error> {
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) if started.elapsed() >= wait => return Ok(None),
            Err(TryLockError::WouldBlock) => std::thread::sleep(LOCK_POLL),
            Err(TryLockError::Error(error)) => return Err(failed(format!("the spending record can't be locked ({error})"))),
        }
    }
}

/// Whether the program that holds the lock at `path` still runs.
fn runs(path: &Path) -> Result<bool, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("couldn't be opened ({error})")),
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(format!("couldn't be locked ({error})")),
    }
}

impl SpendingRecord {
    fn with(settings: &Path, role: Role, id: String) -> Self {
        Self {
            settings: settings.to_path_buf(),
            dir: settings.join(FOLDER),
            journal: app_journal(settings),
            role,
            id,
            alive: Mutex::default(),
            read: Mutex::default(),
            app_runs: Mutex::default(),
            kept: Mutex::default(),
            seen: Mutex::default(),
            trouble: Mutex::default(),
        }
    }

    /// The record for a program beside the app: nothing is made until it spends something. With
    /// `caps` it is held to the caps saved in `settings`.
    pub fn guest(settings: &Path, caps: bool) -> Result<Self, Error> {
        Ok(Self::with(settings, Role::Guest { caps }, new_id()?))
    }

    /// The record for a further window of the app, which has no run journal of its own.
    pub fn window(settings: &Path) -> Result<Self, Error> {
        Ok(Self::with(settings, Role::Window, new_id()?))
    }

    /// The caps that hold in a window told `now`: what another window or program saved since this one
    /// last read them, and what was set here and isn't saved yet. Of one that was changed in both
    /// places the lower counts, until the settings agree.
    fn window_caps(&self, now: &Budgets) -> Result<Budgets, Error> {
        let mut seen = lock(&self.seen);
        // Without a file, or where it never could be read, only the window knows any.
        if !self.settings.join(craft_settings::store::CONFIG_FILE).exists() {
            return Ok(now.clone());
        }
        let saved = match crate::settings::budgets_at(&self.settings) {
            Ok(saved) => saved.budgets(),
            Err(_) if seen.is_none() => return Ok(now.clone()),
            Err(error) => return Err(Error::new(error.kind, format!("{}. Save your spending caps again in Budgets", error.message))),
        };
        let caps = match seen.as_ref() {
            Some(base) => Budgets {
                per_call: merged(now.per_call, base.per_call, saved.per_call),
                session: merged(now.session, base.session, saved.session),
                project: merged(now.project, base.project, saved.project),
                this_project: merged(now.this_project, base.this_project, saved.this_project),
                launch: now.launch,
            },
            None => Budgets {
                per_call: lower(now.per_call, saved.per_call),
                session: lower(now.session, saved.session),
                project: lower(now.project, saved.project),
                this_project: lower(now.this_project, saved.this_project),
                launch: now.launch,
            },
        };
        *seen = Some(saved);
        Ok(caps)
    }

    /// The record for the app's window that keeps its usage log in the run journal at `journal`.
    /// `spent` is what the log it opened comes to. With `lost`, that journal wasn't there or couldn't
    /// be read: what the app had said it spent goes on counting. Refused while another program is the
    /// app.
    pub fn app(settings: &Path, journal: &Path, spent: &Outside, lost: bool) -> Result<Self, Error> {
        let mut this = Self::with(settings, Role::App, APP.into());
        this.journal = journal.to_path_buf();
        {
            let held = this.take_folder(Wait::Short)?;
            held.live()?;
            if lost
                && let Ok(Some(before)) = read_total(&this.file(APP, TOTAL))
                && before != *spent
                && !before.is_nothing()
            {
                std::fs::rename(this.file(APP, TOTAL), this.file(&new_id()?, TOTAL))
                    .map_err(|error| failed(format!("the spending record can't be kept ({error})")))?;
            }
            held.publish(&Told { spent: spent.clone(), log: None })?;
        }
        Ok(this)
    }

    /// Why spending couldn't be written down, once.
    pub fn take_trouble(&self) -> Option<String> {
        lock(&self.trouble).take()
    }

    /// What was spent as far as can be told without changing anything, for a program that only
    /// shows prices.
    pub fn look(settings: &Path) -> Result<Outside, Error> {
        let this = Self::with(settings, Role::Guest { caps: false }, String::new());
        this.peek()?.others()
    }

    /// What was sent last for each card, for a program that only shows prices, as [`Self::look`].
    pub fn look_back(settings: &Path) -> Result<LastRuns, Error> {
        Self::with(settings, Role::Guest { caps: false }, String::new()).last_runs()
    }

    /// The folder for reading alone: nothing is made where nothing was spent yet.
    fn peek(&self) -> Result<Held<'_>, Error> {
        let file = match File::open(self.dir.join(LOCK)) {
            Ok(file) => take(file, Wait::Short.time())?,
            Err(_) => None,
        };
        Ok(Held { record: self, _folder: file })
    }

    /// The last runs in the app's journal, which it keeps up to date while it runs.
    fn app_last_runs(&self) -> Result<LastRuns, Error> {
        let running = runs(&self.file(APP, ALIVE)).map_err(|why| unreadable(&format!("{APP}{ALIVE}"), why))?;
        let unknown = |why: String| failed(format!("what the NodeCraft app may have been charged for isn't known: {why}"));
        let about = match std::fs::metadata(&self.journal) {
            Ok(about) => about,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(LastRuns::default()),
            Err(error) => return Err(unknown(format!("its run journal couldn't be read ({error})"))),
        };
        let stamp = (running, about.len(), about.modified().ok());
        let mut read = lock(&self.app_runs);
        if let Some((at, last)) = read.as_ref()
            && *at == stamp
            && stamp.2.is_some()
        {
            return Ok(last.clone());
        }
        let journal = FileJournal::at(self.journal.clone()).load().map_err(|error| unknown(format!("{}. Open the app to repair it", error.message)))?;
        let last = journal.map(|journal| LastRuns::of(&journal.usage, !running)).unwrap_or_default();
        *read = Some((stamp, last.clone()));
        Ok(last)
    }

    /// Those of the programs beside the app, for the app. It takes over the logs of programs that ended, but not
    /// of those that run. One that can't be read stays in the folder for good, so it is passed over: taken for
    /// a reason to know nothing, it would have the app buy every batch begun on another computer again.
    fn running_last_runs(&self) -> LastRuns {
        let _held = self.peek();
        let mut all = LastRuns::default();
        for id in self.programs().unwrap_or_default() {
            match (runs(&self.file(&id, ALIVE)), read_log(&self.file(&id, LOG))) {
                (Ok(running), Ok(Some(log))) => all.add(LastRuns::of(&log, !running)),
                (Ok(_), Ok(None)) => {}
                (Err(why), _) | (_, Err(why)) => log::warn!("spending record: what {id} was charged for isn't known: a file of it {why}"),
            }
        }
        all
    }

    fn file(&self, id: &str, kind: &str) -> PathBuf {
        self.dir.join(format!("{id}{kind}"))
    }

    fn take_folder(&self, wait: Wait) -> Result<Held<'_>, Error> {
        std::fs::create_dir_all(&self.dir).map_err(|error| failed(format!("the spending record's folder can't be made ({error})")))?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join(LOCK))
            .map_err(|error| failed(format!("the spending record can't be opened ({error})")))?;
        let folder =
            take(file, wait.time())?.ok_or_else(|| Error::new(ErrorKind::Busy, "another NodeCraft program has been using the spending record for too long"))?;
        Ok(Held { record: self, _folder: Some(folder) })
    }

    /// The programs that wrote down what they spent, this one and the app left out.
    fn programs(&self) -> Result<Vec<String>, Error> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(failed(format!("what other NodeCraft programs spent isn't known: the {FOLDER} folder couldn't be read ({error})"))),
        };
        let mut found = Vec::new();
        for entry in entries {
            let entry =
                entry.map_err(|error| failed(format!("what other NodeCraft programs spent isn't known: the {FOLDER} folder couldn't be read ({error})")))?;
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_suffix(TOTAL)).filter(|id| is_id(id) && *id != self.id) else { continue };
            if found.len() >= MAX_PROGRAMS {
                return Err(failed(format!("what other NodeCraft programs spent isn't known: the {FOLDER} folder holds too many files")));
            }
            found.push(id.to_owned());
        }
        found.sort_unstable();
        Ok(found)
    }

    /// What the app spent: what it says while it runs, and what its journal holds otherwise.
    fn app_spent(&self) -> Result<Outside, Error> {
        let name = format!("{APP}{TOTAL}");
        let said = || read_total(&self.file(APP, TOTAL)).map_err(|why| unreadable(&name, why));
        if runs(&self.file(APP, ALIVE)).map_err(|why| unreadable(&format!("{APP}{ALIVE}"), why))? {
            return said()?.ok_or_else(|| unreadable(&name, "is missing"));
        }
        let about = match std::fs::metadata(&self.journal) {
            Ok(about) => about,
            // Never run here, or its journal was lost: then what it said last is what is known.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(said()?.unwrap_or_default()),
            Err(error) => return Err(failed(format!("what the NodeCraft app spent isn't known: its run journal couldn't be read ({error})"))),
        };
        let stamp = (about.len(), about.modified().ok());
        let mut read = lock(&self.read);
        if let Some((len, at, spent)) = read.as_ref()
            && (*len, *at) == stamp
            && at.is_some()
        {
            return Ok(spent.clone());
        }
        let journal = FileJournal::at(self.journal.clone()).load();
        let journal = journal.map_err(|error| failed(format!("what the NodeCraft app spent isn't known: {}. Open the app to repair it", error.message)))?;
        let spent = journal.map(|journal| Outside::of(&journal.usage)).unwrap_or_default();
        *read = Some((stamp.0, stamp.1, spent.clone()));
        Ok(spent)
    }

    /// Removes this program's files if it spent nothing: there is nothing to take over.
    fn leave(&self) {
        let mut alive = lock(&self.alive);
        if matches!(self.role, Role::App) || alive.is_none() {
            return;
        }
        let Ok(held) = self.take_folder(Wait::Short) else { return };
        let nothing =
            matches!(read_log(&self.file(&self.id, LOG)), Ok(Some(log)) if log.is_empty()) || matches!(read_total(&self.file(&self.id, TOTAL)), Ok(None));
        // Windows removes no file that is still open.
        drop(alive.take());
        if nothing {
            held.forget(&self.id);
        }
    }
}

impl Drop for SpendingRecord {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Wait {
    fn time(self) -> Duration {
        Duration::from_millis(match self {
            Self::No => 0,
            Self::Short => 2_000,
            Self::Long => 15_000,
        })
    }
}

impl SharedSpending for SpendingRecord {
    fn hold(&self, wait: Wait) -> Result<Box<dyn HeldRecord + '_>, Error> {
        Ok(Box::new(self.take_folder(wait)?))
    }
    fn keeps_log(&self) -> bool {
        !matches!(self.role, Role::App)
    }
    /// Every write takes the program's own lock first.
    fn wrote(&self) -> bool {
        lock(&self.alive).is_some()
    }
    fn caps(&self, now: &Budgets) -> Result<Budgets, Error> {
        match self.role {
            Role::Guest { caps: true } => crate::settings::budgets_at(&self.settings).map(|caps| Budgets { launch: now.launch, ..caps.budgets() }),
            // `--ignore-budgets`.
            Role::Guest { caps: false } => Ok(now.clone()),
            Role::App | Role::Window => self.window_caps(now),
        }
    }
    fn last_runs(&self) -> Result<LastRuns, Error> {
        if matches!(self.role, Role::App) {
            return Ok(self.running_last_runs());
        }
        let _held = self.peek()?;
        let mut all = self.app_last_runs()?;
        for id in self.programs()? {
            let unknown = |name: String, why: String| unreadable(&name, why);
            let running = runs(&self.file(&id, ALIVE)).map_err(|why| unknown(format!("{id}{ALIVE}"), why))?;
            let log = read_log(&self.file(&id, LOG)).map_err(|why| unknown(format!("{id}{LOG}"), why))?;
            all.add(log.map(|log| LastRuns::of(&log, !running)).unwrap_or_default());
        }
        Ok(all)
    }
    fn trouble(&self, problem: &str) {
        let mut trouble = lock(&self.trouble);
        if trouble.is_none() {
            log::warn!("spending record: {problem}");
            *trouble = Some(problem.to_owned());
        }
    }
}

/// The folder while its lock is held.
struct Held<'a> {
    record: &'a SpendingRecord,
    /// `None` only for a look into a folder that can't be locked.
    _folder: Option<File>,
}

impl Held<'_> {
    /// Takes this program's own lock, which says that it runs.
    fn live(&self) -> Result<(), Error> {
        let mut alive = lock(&self.record.alive);
        if alive.is_some() {
            return Ok(());
        }
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.record.file(&self.record.id, ALIVE))
            .map_err(|error| failed(format!("the spending record can't be opened ({error})")))?;
        // Someone may be looking whether it is free, for an instant.
        let file = take(file, Duration::from_millis(500))?.ok_or_else(|| Error::new(ErrorKind::Busy, "another NodeCraft window keeps the usage log"))?;
        *alive = Some(file);
        drop(alive);
        // The app takes logs into its own instead.
        if self.record.keeps_log() {
            self.tidy();
        }
        Ok(())
    }

    /// Puts the logs of many ended programs in one, so that the app never having run doesn't leave a
    /// file for each. Stopped halfway, both are there: what is in both is counted twice until the
    /// next time, and never lost.
    fn tidy(&self) {
        self.sweep();
        let left = self.left();
        if left.len() < TIDY_AT {
            return;
        }
        let mut all = UsageLog::default();
        let mut done = Vec::new();
        for (id, log) in &left {
            if all.listed().saturating_add(log.listed()) > MAX_TIDIED {
                continue;
            }
            let mut next = all.clone();
            if next.take_over(log).is_ok() {
                (all, _) = (next, done.push(id));
            }
        }
        if done.len() < 2 {
            return;
        }
        let Ok(id) = new_id() else { return };
        let spent = Outside::of(&all);
        if self.write(&id, &Told { spent, log: Some(all) }).is_ok() {
            done.into_iter().for_each(|id| self.forget(id));
        } else {
            self.forget(&id);
        }
    }

    /// Removes what programs that ended left without a total: those files count for nothing.
    fn sweep(&self) {
        let record = self.record;
        for entry in std::fs::read_dir(&record.dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_suffix(LOG).or_else(|| name.strip_suffix(ALIVE))) else { continue };
            if is_id(id) && id != record.id && !record.file(id, TOTAL).exists() && matches!(runs(&record.file(id, ALIVE)), Ok(false)) {
                self.forget(id);
            }
        }
    }

    /// The log first: it is what counts in the end, and totals never say more than it holds.
    fn write(&self, id: &str, told: &Told) -> Result<(), Error> {
        if let Some(log) = &told.log {
            write_file(&self.record.file(id, LOG), &LogFile { version: VERSION, usage: log.clone() }, MAX_LOG_BYTES)?;
        }
        write_file(&self.record.file(id, TOTAL), &TotalFile { version: VERSION, spent: told.spent.clone() }, MAX_TOTAL_BYTES)
    }
}

impl HeldRecord for Held<'_> {
    fn others(&self) -> Result<Outside, Error> {
        let record = self.record;
        let mut all = if matches!(record.role, Role::App) { Outside::default() } else { record.app_spent()? };
        for id in record.programs()? {
            let spent = read_total(&record.file(&id, TOTAL)).map_err(|why| unreadable(&format!("{id}{TOTAL}"), why))?;
            all.add(&spent.unwrap_or_default());
        }
        Ok(all)
    }

    fn publish(&self, told: &Told) -> Result<(), Error> {
        self.live()?;
        self.write(&self.record.id, told)
    }

    fn left(&self) -> Vec<(String, UsageLog)> {
        let record = self.record;
        let mut kept = lock(&record.kept);
        let mut left = Vec::new();
        for id in record.programs().unwrap_or_default() {
            if kept.contains(&id) || !matches!(runs(&record.file(&id, ALIVE)), Ok(false)) {
                continue;
            }
            match read_log(&record.file(&id, LOG)) {
                Ok(Some(log)) if log.lists_everything() => left.push((id, log)),
                _ => {
                    kept.insert(id);
                }
            }
        }
        left
    }

    /// The total goes first: what is saved elsewhere must not count twice for good.
    fn forget(&self, id: &str) {
        for kind in [TOTAL, LOG, ALIVE] {
            let _ = std::fs::remove_file(self.record.file(id, kind));
        }
    }
}

#[cfg(test)]
mod tests;
