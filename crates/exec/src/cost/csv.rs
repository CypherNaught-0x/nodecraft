//! The usage log's rows as CSV: one line per charge, and per job without a price where asked for.
use super::*;
use nodecraft_types::ProviderInstanceId;

/// The columns, with the provider's connection when `scoped`. New ones go at the end, so a
/// spreadsheet reading by position keeps working.
pub(super) fn header(scoped: bool) -> &'static [u8] {
    if scoped {
        b"time_ms,session,node,provider,model,amount,currency,status,idempotency_key,provider_instance,project,project_name,basis,quoted\r\n"
    } else {
        b"time_ms,session,node,provider,model,amount,currency,status,idempotency_key,project,project_name,basis,quoted\r\n"
    }
}

/// The columns a charge and a job without a price share.
struct Line<'a> {
    at_ms: u64,
    session: &'a str,
    node: NodeId,
    provider: &'a str,
    instance: Option<ProviderInstanceId>,
    model: &'a str,
    cost: Option<Money>,
    status: &'static str,
    key: &'a str,
    project: Option<ProjectId>,
    basis: Option<Basis>,
    quoted: Option<Money>,
}

/// The number of `money`, without its currency.
fn number(money: Money) -> String {
    let text = format_money(money);
    text.split_once(' ').map_or(text.as_str(), |(number, _)| number).to_owned()
}

impl UsageLog {
    fn csv_line(&self, line: &Line<'_>, scoped: bool) -> String {
        let mut cells = vec![
            line.at_ms.to_string(),
            cell(line.session),
            line.node.to_string(),
            cell(line.provider),
            cell(line.model),
            line.cost.map(number).unwrap_or_default(),
            line.cost.map(|cost| String::from(cost.currency)).unwrap_or_default(),
            line.status.to_owned(),
            cell(line.key),
        ];
        if scoped {
            cells.push(line.instance.map(|instance| instance.to_string()).unwrap_or_default());
        }
        cells.extend([
            line.project.map(|project| project.to_string()).unwrap_or_default(),
            line.project.and_then(|project| self.project_name(project)).map(cell).unwrap_or_default(),
            line.basis.map(Basis::as_str).unwrap_or_default().to_owned(),
            line.quoted.map(number).unwrap_or_default(),
        ]);
        cells.join(",")
    }

    pub(super) fn csv_charge(&self, e: &UsageEntry, scoped: bool) -> String {
        let line = Line {
            at_ms: e.at_ms,
            session: &e.session,
            node: e.node,
            provider: &e.provider,
            instance: e.instance,
            model: &e.model,
            cost: Some(e.cost),
            status: e.status.as_str(),
            key: &e.idempotency_key,
            project: e.project,
            basis: e.basis,
            quoted: e.quoted,
        };
        self.csv_line(&line, scoped)
    }

    /// Everything [`Self::summary`] counts in `period` as CSV, a row at a time: its charges, those
    /// still open included, then its jobs without a price, whose amount is empty and whose status
    /// is `unpriced` (it finished) or `unpriced_unresolved` (it may have been billed).
    pub fn write_period_csv(&self, out: &mut impl std::io::Write, period: Period) -> std::io::Result<()> {
        out.write_all(header(true))?;
        for (entry, _) in self.counted().filter(|(entry, _)| period.has(entry.at_ms)) {
            out.write_all(self.csv_charge(entry, true).as_bytes())?;
            out.write_all(b"\r\n")?;
        }
        for job in self.unpriced().filter(|job| period.has(job.at_ms)) {
            let line = Line {
                at_ms: job.at_ms,
                session: &job.session,
                node: job.node,
                provider: &job.provider,
                instance: job.instance,
                model: &job.model,
                cost: None,
                status: match job.outcome {
                    UnpricedOutcome::Finished => "unpriced",
                    UnpricedOutcome::Unknown => "unpriced_unresolved",
                },
                key: &job.idempotency_key,
                project: job.project,
                basis: None,
                quoted: None,
            };
            out.write_all(self.csv_line(&line, true).as_bytes())?;
            out.write_all(b"\r\n")?;
        }
        Ok(())
    }
}
