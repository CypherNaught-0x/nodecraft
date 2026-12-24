//! What a usage log has to say to the other programs that spend against the same budgets (#1239),
//! and how the log of one that ended is taken over by another.
use super::ownership;
use super::*;

impl UsageLog {
    /// Everything the log records, and what of it is each project's: what others count.
    pub fn totals(&self) -> (BTreeMap<Currency, Money>, BTreeMap<ProjectId, BTreeMap<Currency, Money>>) {
        (self.reported_spent("").project, self.merged_projects())
    }

    /// Whether the log has nothing to tell: no charge, and no job without a price.
    pub fn is_empty(&self) -> bool {
        self.listed() == 0 && self.pending.is_empty() && self.notes.unpriced.is_empty() && self.reported_spent("").project.values().all(|m| m.micros == 0)
    }

    /// Whether the charges still listed one by one make up the whole total. A log that let old ones
    /// go can't be taken over: what they came to would be lost.
    pub fn lists_everything(&self) -> bool {
        let mut listed = Totals::new();
        let counted = self.entries().chain(self.pending()).all(|entry| add_to(&mut listed, entry.cost).is_ok());
        listed.retain(|_, money| money.micros > 0);
        let mut total = self.reported_spent("").project;
        total.retain(|_, money| money.micros > 0);
        counted && self.ownership.uncertain.is_empty() && listed == total
    }

    /// Records what `other`, the log of a program that ended, holds and this one doesn't have yet:
    /// its charges, its jobs without a price and what its projects are called. Doing it again changes
    /// nothing. A charge still open there belongs to a job nobody follows any more and that may have
    /// been billed, so it is taken as unresolved. Returns how many charges were new. After an error
    /// some may have been taken: try it on a copy first.
    pub fn take_over(&mut self, other: &UsageLog) -> Result<usize, Error> {
        self.take_over_with(other, |_| false)
    }

    /// The same where some of `other`'s jobs go on: an open charge that `followed` knows stays open.
    pub fn take_over_with(&mut self, other: &UsageLog, followed: impl Fn(&UsageEntry) -> bool) -> Result<usize, Error> {
        if !other.lists_everything() {
            return Err(Error::new(ErrorKind::Unsupported, "that usage log no longer lists every charge it counts"));
        }
        let mut new = 0usize;
        for entry in other.pending().chain(other.entries()) {
            let mut entry = entry.clone();
            if entry.status == Charge::Estimate && !followed(&entry) {
                entry.status = Charge::Unresolved;
            }
            if self.record(entry)? {
                new = new.saturating_add(1);
            }
        }
        for job in &other.notes.unpriced {
            let known = |mine: &UnpricedJob| {
                ownership::identity_target(&mine.provider, mine.instance, &mine.idempotency_key)
                    == ownership::identity_target(&job.provider, job.instance, &job.idempotency_key)
            };
            if self.notes.unpriced.iter().any(known) || self.has_recorded_identity(&job.provider, job.instance, &job.idempotency_key)? {
                continue;
            }
            while self.notes.unpriced.len() >= MAX_UNPRICED && self.notes.unpriced.pop_front().is_some() {
                self.notes.dropped = self.notes.dropped.saturating_add(1);
            }
            self.notes.unpriced.push_back(job.clone());
        }
        for (project, name) in &other.notes.names {
            if self.project_name(*project).is_none() {
                self.name_project(*project, name);
            }
        }
        Ok(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usd(micros: u64) -> Money {
        Money::new(Currency::USD, micros)
    }
    fn charge(key: &str, project: u8, cost: u64, status: Charge) -> UsageEntry {
        UsageEntry {
            at_ms: 1,
            session: "cli".into(),
            node: NodeId::from_bytes([1; 16]),
            provider: "fal".into(),
            instance: None,
            project: Some(ProjectId::from_bytes([project; 16])),
            model: "m".into(),
            cost: usd(cost),
            idempotency_key: key.into(),
            status,
            basis: None,
            quoted: None,
        }
    }

    #[test]
    fn a_log_taken_over_counts_once_and_what_was_open_stays_charged() {
        let mut other = UsageLog::default();
        assert!(other.is_empty() && other.lists_everything());
        other.record(charge("done", 1, 30, Charge::Actual)).unwrap();
        other.record(charge("open", 2, 12, Charge::Estimate)).unwrap();
        other.name_project(ProjectId::from_bytes([1; 16]), "Poster");
        assert!(!other.is_empty() && other.lists_everything());
        let mut mine = UsageLog::default();
        mine.record(charge("mine", 1, 5, Charge::Actual)).unwrap();
        assert_eq!(mine.take_over(&other).unwrap(), 2);
        let (total, projects) = mine.totals();
        assert_eq!(total[&Currency::USD], usd(47));
        assert_eq!(projects[&ProjectId::from_bytes([1; 16])][&Currency::USD], usd(35));
        assert_eq!(mine.charge("fal", "open").unwrap().status, Charge::Unresolved, "nobody follows it any more, and it may have been billed");
        assert_eq!(mine.project_name(ProjectId::from_bytes([1; 16])), Some("Poster"));
        assert_eq!(mine.take_over(&other).unwrap(), 0, "a second time changes nothing");
        assert_eq!(mine.totals().0[&Currency::USD], usd(47));
    }

    #[test]
    fn a_log_that_let_charges_go_is_not_taken_over() {
        let mut file = UsageLogFile::default();
        file.project.insert(Currency::USD, usd(9));
        file.sessions.insert("cli".into(), [(Currency::USD, usd(9))].into());
        let other = UsageLog::try_from(file).unwrap();
        assert!(!other.is_empty() && !other.lists_everything());
        assert!(UsageLog::default().take_over(&other).is_err());
    }
}
