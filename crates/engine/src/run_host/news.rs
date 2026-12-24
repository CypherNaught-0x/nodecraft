//! What a host whose window may be out of sight calls the person back for: a run that is over, or
//! one that waits for their decision, which may be while it goes on. Read off what each pump
//! reports; nothing here changes a run, and a host that never looks loses nothing.
use super::RunNotice;
use crate::run_jobs::cause_of;
use crate::run_journal::Submitted;
use nodecraft_providers::ErrorKind as Cause;
use nodecraft_types::NodeId;

/// What there is to know about a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewsKind {
    /// It is over, and nothing went wrong.
    Ended,
    /// It is over, and something of it failed or is incomplete.
    Failed,
    /// It is over because it was asked to stop, by whoever asked: nothing else came of it since.
    Stopped,
    /// It waits for a decision: a result is held, or a budget stopped it. The rest of it may go on.
    Decision,
}

/// News of one run, from the last pump ([`super::RunHost::news`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunNews {
    /// The run's number ([`crate::run_jobs::JobKey::run`]). The jobs followed after a restart have
    /// one together, used again for the next ones; a run that couldn't start has none.
    pub run: Option<u64>,
    pub kind: NewsKind,
    /// How long it took; `None` when that isn't known.
    pub took_ms: Option<u64>,
}

impl RunNews {
    /// Whether nothing more comes of the run.
    pub fn is_over(&self) -> bool {
        self.kind != NewsKind::Decision
    }

    /// A run that was accepted and couldn't start.
    pub(super) fn refused() -> Self {
        Self { run: None, kind: NewsKind::Failed, took_ms: None }
    }
}

/// What a run came to so far.
#[derive(Debug)]
pub(super) struct Story {
    run: u64,
    started_ms: Option<u64>,
    /// Something of it failed that nobody stopped.
    failed: bool,
    /// Nothing came of it but what it was asked to stop, since it was last asked.
    stopped: bool,
    /// All of it was asked to stop: whatever still arrives, it ends as asked.
    all_stopped: bool,
}

impl Story {
    pub(super) fn begun(run: u64, now_ms: u64) -> Self {
        Self { run, started_ms: Some(now_ms), failed: false, stopped: false, all_stopped: false }
    }

    /// The jobs followed after a restart. All of them may have been stopped before it.
    pub(super) fn followed(run: u64) -> Self {
        Self { run, started_ms: None, failed: false, stopped: true, all_stopped: false }
    }

    /// A job of the last session can't be followed any more. One that was stopped ends as asked.
    pub(super) fn lose(&mut self, entry: &Submitted) {
        if !entry.stopped {
            (self.failed, self.stopped) = (true, false);
        }
    }

    /// Whether something of it failed that wasn't told yet: its end tells it, which is now if
    /// nothing is followed.
    pub(super) fn lost(&self) -> bool {
        self.failed
    }

    /// A job or a card of it was asked to stop.
    pub(super) fn stop(&mut self) {
        self.stopped = true;
    }

    pub(super) fn stop_all(&mut self) {
        self.all_stopped = true;
    }

    /// Takes in what a pump reported of it. `asked` says which cards were asked to stop, and
    /// `holds` whether a result of it is held since the last pump.
    pub(super) fn read(&mut self, told: &[RunNotice], asked: impl Fn(NodeId) -> bool, holds: bool, news: &mut Vec<RunNews>) {
        let mut decision = holds;
        for notice in told {
            let (counts, failed) = match notice {
                RunNotice::Recorded { node, .. } => (!asked(*node), false),
                RunNotice::Partial { node, .. } | RunNotice::CutShort { node, .. } => (!asked(*node), true),
                RunNotice::Failed { node, reason, .. } => {
                    let counts = !asked(*node);
                    decision |= counts && !self.all_stopped && cause_of(reason) == Some(Cause::Budget);
                    (counts, true)
                }
                // It stopped the rest of the run by itself.
                RunNotice::Unaccounted { .. } => (true, true),
                _ => (false, false),
            };
            self.stopped &= !counts;
            self.failed |= counts && failed;
        }
        if decision {
            news.push(RunNews { run: Some(self.run), kind: NewsKind::Decision, took_ms: None });
        }
    }

    pub(super) fn end(&self, now_ms: u64) -> RunNews {
        let kind = match self {
            Self { all_stopped: true, .. } | Self { stopped: true, .. } => NewsKind::Stopped,
            Self { failed: true, .. } => NewsKind::Failed,
            _ => NewsKind::Ended,
        };
        RunNews { run: Some(self.run), kind, took_ms: self.started_ms.map(|started| now_ms.saturating_sub(started)) }
    }
}
