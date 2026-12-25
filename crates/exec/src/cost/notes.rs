//! What the usage log notes beside the money: jobs whose price was never known, and the names of
//! the projects charged.
//!
//! None of it is counted. A job without a price has no amount to count, so it can't change what a
//! budget allows, and noting one says nothing about whether its key was charged before: it is
//! there so that a list of spending can say what it leaves out.
use super::ownership;
use super::*;
use nodecraft_types::ProviderInstanceId;

/// Most jobs without a price kept; past it the oldest are only counted.
pub const MAX_UNPRICED: usize = 10_000;
/// Longest project name kept, in bytes; a longer one is cut short.
pub const MAX_PROJECT_NAME: usize = 120;

/// Where an actual charge's amount comes from. A charge without one is the estimate it was started
/// at, or was recorded before NodeCraft noted this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// The provider said what the job cost.
    Reported,
    /// The tokens the provider counted, at the catalog's rates: closer than the estimate, but not
    /// what the provider says it charged.
    Measured,
    /// A person looked it up in their provider's records.
    Confirmed,
}

impl Basis {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Reported => "reported",
            Self::Measured => "measured",
            Self::Confirmed => "confirmed",
        }
    }
}

/// How a job without a price ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnpricedOutcome {
    /// It finished, and its provider didn't say what it cost.
    Finished,
    /// The provider has it, or may have, and it hasn't finished here: it may have been billed.
    Unknown,
}

/// A job that was sent without a known price and that no amount was recorded for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnpricedJob {
    /// Milliseconds since the Unix epoch.
    pub at_ms: u64,
    pub session: String,
    pub node: NodeId,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<ProviderInstanceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectId>,
    pub model: String,
    pub idempotency_key: String,
    pub outcome: UnpricedOutcome,
}

impl UnpricedJob {
    fn is(&self, provider: &str, instance: Option<ProviderInstanceId>, key: &str) -> bool {
        self.idempotency_key == key && self.provider == provider && self.instance == instance
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Notes {
    /// Oldest first, at most [`MAX_UNPRICED`].
    pub(super) unpriced: VecDeque<UnpricedJob>,
    /// Jobs dropped from the front of a full `unpriced`.
    pub(super) dropped: u64,
    pub(super) names: BTreeMap<ProjectId, String>,
}

impl Notes {
    /// An amount was recorded for this job after all, or it was never sent. Frees memory, never allocates.
    pub(super) fn priced(&mut self, provider: &str, instance: Option<ProviderInstanceId>, key: &str) {
        if let Some(index) = self.unpriced.iter().rposition(|job| job.is(provider, instance, key)) {
            self.unpriced.remove(index);
        }
    }

    pub(super) fn admit(file: &mut UsageLogFile) -> Result<Self, Error> {
        let bad = |what: &str| Error::new(ErrorKind::InvalidInput, format!("usage log: {what}"));
        if file.unpriced.len() > MAX_UNPRICED {
            return Err(bad("too many jobs without a price"));
        }
        let mut seen = BTreeSet::new();
        for job in &file.unpriced {
            ownership::check_key(&job.provider, &job.idempotency_key)?;
            if job.session.is_empty() || job.session.len() > MAX_TEXT || job.model.len() > MAX_TEXT {
                return Err(bad("invalid job without a price"));
            }
            if !seen.insert(ownership::identity_target(&job.provider, job.instance, &job.idempotency_key)) {
                return Err(bad("a job without a price appears twice"));
            }
        }
        // A name is only shown. One that isn't as it would be kept is cleaned or dropped: refusing
        // the log over it would lose the charges every budget counts.
        let names = std::mem::take(&mut file.project_names);
        let names = names.into_iter().map(|(id, name)| (id, clean(&name))).filter(|(_, name)| !name.is_empty()).take(MAX_PROJECTS).collect();
        Ok(Self { unpriced: std::mem::take(&mut file.unpriced).into(), dropped: file.unpriced_dropped, names })
    }
}

/// A project's name as it is kept: on one line, without characters that can't be seen, and at most
/// [`MAX_PROJECT_NAME`] bytes. Cleaning a clean name changes nothing.
pub(super) fn clean(name: &str) -> String {
    let mut out = String::new();
    let seen = name.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control() && !billing::is_format(*c));
    // Only then the start is trimmed: a space may follow a character that can't be seen.
    for c in seen.skip_while(|c| *c == ' ') {
        if out.len().saturating_add(c.len_utf8()) > MAX_PROJECT_NAME {
            break;
        }
        out.push(c);
    }
    out.truncate(out.trim_end().len());
    out
}

impl UsageLog {
    /// Notes that the job `permit` was reserved for has no price: it was sent, so it may be billed,
    /// or it finished without its provider saying what it cost. An amount recorded for it later
    /// replaces the note. Returns whether it is noted; a permit of another log, or one already
    /// used, notes nothing.
    pub fn note_unpriced(&mut self, permit: &MetadataPermit, outcome: UnpricedOutcome) -> bool {
        self.held_job(permit, outcome).is_some_and(|job| self.note_job(job))
    }

    /// [`Self::note_unpriced`] for a job that is about to be sent: from then on it may be billed, whatever
    /// becomes of this program. Returns whether that is new, so that [`Self::take_back`] takes nothing from an
    /// earlier attempt or run that was sent under the same key.
    pub fn note_out(&mut self, permit: &MetadataPermit) -> bool {
        let Some(job) = self.held_job(permit, UnpricedOutcome::Unknown) else { return false };
        !self.notes.unpriced.iter().any(|known| known.is(&job.provider, job.instance, &job.idempotency_key)) && self.note_job(job)
    }

    /// Takes back what [`Self::note_out`] noted anew: it is proven that the provider didn't take the job.
    pub fn take_back(&mut self, permit: &MetadataPermit) {
        if let Some(job) = self.held_job(permit, UnpricedOutcome::Unknown) {
            self.notes.priced(&job.provider, job.instance, &job.idempotency_key);
        }
    }

    /// Notes a job whose price isn't known and that nobody follows any more, of a session that ended while it
    /// was being sent: it may have been billed. Returns whether it is noted: it isn't if an amount or a
    /// person's decision about it is there, or its texts can't be kept.
    pub fn note_lost(&mut self, target: &nodecraft_types::ProviderTarget, job: UnpricedJob) -> bool {
        let refused = ownership::check_key(&job.provider, &job.idempotency_key).is_err()
            || (job.provider.as_str(), job.instance) != (target.adapter(), target.instance())
            || job.session.is_empty()
            || job.session.len() > MAX_TEXT
            || job.model.len() > MAX_TEXT;
        if refused || self.charge_target(target, &job.idempotency_key).is_some() || self.is_decided(target, &job.idempotency_key) {
            return false;
        }
        self.note_job(UnpricedJob { outcome: UnpricedOutcome::Unknown, ..job })
    }

    fn note_job(&mut self, job: UnpricedJob) -> bool {
        if let Some(known) = self.notes.unpriced.iter_mut().rev().find(|known| known.is(&job.provider, job.instance, &job.idempotency_key)) {
            // When it was first sent stays.
            known.outcome = job.outcome;
            return true;
        }
        if self.notes.unpriced.try_reserve(1).is_err() {
            return false;
        }
        while self.notes.unpriced.len() >= MAX_UNPRICED && self.notes.unpriced.pop_front().is_some() {
            self.notes.dropped = self.notes.dropped.saturating_add(1);
        }
        self.notes.unpriced.push_back(job);
        true
    }

    /// Jobs no amount was recorded for because their price was never known, oldest first.
    pub fn unpriced(&self) -> impl ExactSizeIterator<Item = &UnpricedJob> {
        self.notes.unpriced.iter()
    }

    /// Older jobs without a price that are no longer kept.
    pub fn unpriced_dropped(&self) -> u64 {
        self.notes.dropped
    }

    /// Keeps `name` as what `project` is called, if anything was charged for it.
    pub fn name_project(&mut self, project: ProjectId, name: &str) {
        let name = clean(name);
        if name.is_empty() || self.notes.names.get(&project).is_some_and(|known| *known == name) || !self.has_project(project) {
            return;
        }
        if self.notes.names.len() >= MAX_PROJECTS && !self.notes.names.contains_key(&project) {
            // Both go through the names in the same order.
            let kept: Vec<bool> = self.notes.names.keys().map(|id| self.has_project(*id)).collect();
            let mut kept = kept.into_iter();
            self.notes.names.retain(|_, _| kept.next().unwrap_or(false));
            if self.notes.names.len() >= MAX_PROJECTS {
                return;
            }
        }
        self.notes.names.insert(project, name);
    }

    /// What `project` was called when it was last charged, if that is known.
    pub fn project_name(&self, project: ProjectId) -> Option<&str> {
        self.notes.names.get(&project).map(String::as_str)
    }

    fn has_project(&self, project: ProjectId) -> bool {
        self.projects.contains_key(&project)
            || self.metadata.actuals().any(|(_, entry)| entry.project == Some(project))
            || self.notes.unpriced.iter().any(|job| job.project == Some(project))
    }
}
