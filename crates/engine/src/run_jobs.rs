//! Every job a [`crate::run_host::RunHost`] runs, for the queue panel and card status (#82).
//!
//! A [`JobView`] is made when a job is queued and follows the driver's events and the provider's
//! progress reports. When a job ends it moves to a short list of recent jobs, so the panel can say
//! how it ended. Cancelling is a request: the job's end says what happened.
//!
//! - **Never sent:** cancelled before it started. Nothing was charged.
//! - **Sent:** cancelled after it started, when a request may already be with the provider. It
//!   may still be billed, so the cost stays unresolved. It is never shown as refunded or free.
//! - **Refused:** the provider refused to stop it, or didn't answer. It may still be billed, so it is
//!   followed to its end and its result kept ([`JobView::cancel_refused`]).
//! - **Stopping:** the provider took the cancel, but the job goes on for now, as one that stops only
//!   between two steps does. It is followed the same way ([`JobView::stopping`]).
//! - **Skipped:** the card never got a job, because it or a card it waits on was stopped. It has a
//!   view of its own that says so ([`JobView::skipped`]).
//! - **Too late:** it finished, or failed, before the cancel took effect. The result is kept.
use nodecraft_exec::run::Unfinished;
use nodecraft_exec::scheduler::JobId;
use nodecraft_providers::{ErrorKind as Cause, JobProgress, Output, RunUpdate};
use nodecraft_types::{Blake3, CanvasId, Money, NodeId};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Most recently ended jobs kept for the panel; older ones are dropped first.
pub const MAX_RECENT: usize = 64;
/// Longest progress message or failure reason kept, in characters.
const MAX_TEXT: usize = 240;
/// Most lines of [`JobView::detail`] kept.
const MAX_DETAIL_LINES: usize = 4;
/// Largest preview of a sound kept (#875): as much as the largest speech reply read. A bigger
/// one is dropped, and the job shows the one before.
pub const MAX_PREVIEW_BYTES: usize = 32 * 1024 * 1024;
/// Largest preview picture kept: they are for a glance while the job runs.
pub const MAX_PICTURE_BYTES: usize = 4 * 1024 * 1024;

/// A job's identity in the host: its run (numbered in start order) and its id in that run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobKey {
    pub run: u64,
    pub job: JobId,
}

/// Where a job is.
#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    /// Waiting in NodeCraft's queue for a free slot.
    Queued,
    /// Working. `waiting` while the provider has it queued, at `position` when it says, or while
    /// a local job waits for other work here, which its `message` names;
    /// `fraction` is 0–1 when the provider says; `reconnecting` while a failed poll is retried.
    Running { attempt: u32, waiting: bool, position: Option<u32>, fraction: Option<f32>, message: Option<String>, reconnecting: bool },
    /// Failed for a passing reason and waiting to try again.
    Retrying { next_attempt: u32, reason: String },
    /// Finished; its result is recorded on its card.
    Done,
    /// Ended without a result. `cause` names the provider's reason when there is one.
    Failed { reason: String, cause: Option<Cause> },
    /// Cancelled. See [`JobView::sent`] for whether it may still be billed.
    Cancelled,
}

impl JobState {
    /// Whether the job has ended.
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Done | Self::Failed { .. } | Self::Cancelled)
    }
}

/// One job, as the queue panel shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct JobView {
    pub key: JobKey,
    pub canvas: CanvasId,
    pub node: NodeId,
    /// The provider target and model of a model job; `None` for a local job.
    pub provider: Option<String>,
    pub model: Option<String>,
    /// What the run admitted for it, when it is priced.
    pub estimate: Option<Money>,
    /// It costs something, known beforehand or not. False for local jobs and for models that are free,
    /// such as those on a ComfyUI of one's own.
    pub priced: bool,
    /// [`Self::estimate`] is the most it can cost: the provider measures what it bills.
    pub up_to: bool,
    pub state: JobState,
    /// It waits in the queue because other runs' jobs have all the slots its provider or server
    /// allows at once.
    pub behind_run: bool,
    /// The scheduler lane it waits on.
    pub(crate) lane: Option<nodecraft_exec::scheduler::Lane>,
    /// A model job that started: it may have reached the provider, so it may be billed even if
    /// it is cancelled or fails. `false` proves nothing was sent.
    pub sent: bool,
    /// A cancel was asked for and has not yet been answered by the job's end.
    pub cancel_requested: bool,
    /// The provider refused to stop the job, or didn't answer: it may still be billed, so it is
    /// followed to its end.
    pub cancel_refused: bool,
    /// The provider took the cancel, and the job hadn't ended when it was last asked about.
    pub stopping: bool,
    /// No job at all: a card that was never sent because it, or a card it waits on, was stopped.
    /// It ended as [`JobState::Cancelled`].
    pub skipped: bool,
    /// The provider itself reported the job (submitted, queued or running), or answered it with
    /// blocked content it may have made first, so it was sent and may be billed.
    pub(crate) reported_sent: bool,
    /// The text answer so far, while it streams (#504), at most
    /// [`nodecraft_providers::MAX_STREAMED_TEXT`] bytes. View state: only the finished answer is
    /// recorded. Dropped when the job finishes; a cancelled or failed job keeps it, to be kept
    /// on its card if the person asks ([`crate::run_host::RunHost::keep_partial`]).
    pub partial: Option<Arc<String>>,
    /// The attempt `partial` streamed from; text from an earlier attempt is dropped.
    pub(crate) partial_attempt: u32,
    /// An earlier attempt reached the provider and then failed for a reason that isn't a
    /// refusal (a timeout, a lost reply), so the job may have been charged whatever its last
    /// attempt says (#163).
    pub(crate) unrefused_attempt: bool,
    /// The latest preview of a sound still arriving (#875), while the job runs. View state, like
    /// `partial`: never recorded, saved or undone; dropped when the job ends or tries again.
    pub preview: Option<AudioPreview>,
    /// The latest picture of what the job is making, while it runs: a ComfyUI sampler's. View
    /// state, like `preview`.
    pub picture: Option<PicturePreview>,
    /// What a finished job made (#875), so a card knows the sound it shows is this job's take.
    pub made: Option<Made>,
    /// What the provider said about a result it only partly delivered: files too large to fetch,
    /// and where they still are.
    pub note: Option<String>,
    /// More about why a local job failed than its reason says, such as what the video tool it ran
    /// said: a few short lines without paths. View state: it isn't recorded with the project.
    pub detail: Option<String>,
    /// How long it has been working, and how long its model usually takes.
    pub timing: Timing,
    /// What the usage log says it cost, once it ended. `None` while it runs, for a job without a
    /// price, and when the log doesn't say.
    pub charge: Option<JobCharge>,
    /// It got a held result ([`crate::run_host::HeldAction::Use`]) that an earlier run paid for, so
    /// nothing is sent and nothing charged for it.
    pub paid_before: bool,
    /// The provider and the key its charge is under, before any failed generation of it.
    pub(crate) charged_as: Option<(nodecraft_types::ProviderTarget, String)>,
}

/// What an ended job cost, from the usage log. All its amounts are in one currency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JobCharge {
    /// What it was charged when it finished.
    pub settled: Option<Money>,
    /// [`Self::settled`] is what the provider said it charged, or a person found in its records;
    /// otherwise it is NodeCraft's own estimate.
    pub reported: bool,
    /// What it may have been billed besides, at its estimate, until a person decides.
    pub unresolved: Option<Money>,
    /// It was never billed: a person found so, it wasn't sent, or its provider proved that it took nothing.
    pub released: bool,
    /// A newer job followed it to its end, and has its charge.
    pub moved: bool,
}

/// How long a job has been working. Waiting in a queue, here or at the provider, doesn't count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    /// When it began, on the host's clock.
    started_ms: Option<u64>,
    /// `None` while it isn't running, and for a job followed after a restart, whose start is
    /// unknown. Stands still while a local job waits for other work.
    pub elapsed_ms: Option<u64>,
    /// See [`crate::run_times::RunTimes::typical_ms`]; `None` when nothing is known.
    pub typical_ms: Option<u64>,
}

/// Shorter work than this shows no time: most of it is over before a clock would help.
const SHOW_TIME_AFTER_MS: u64 = 5_000;

/// One attempt of one job (#875): a retry is another take, whose sound starts afresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Take {
    pub job: JobKey,
    /// 1 for the first attempt.
    pub attempt: u32,
}

/// The sound a job has sent so far, as one playable file (#875): ElevenLabs' MP3 while it streams.
#[derive(Clone, PartialEq, Eq)]
pub struct AudioPreview {
    /// The attempt making it: its later previews, and the result it finishes with, continue it.
    pub take: Take,
    /// What the bytes sniff as, never what the provider claimed.
    pub mime: &'static str,
    /// The bytes' BLAKE3 digest, so a player keys it like an asset.
    pub hash: Blake3,
    pub bytes: Arc<[u8]>,
}

/// A picture of a result still being made: small, rough, and never the result.
#[derive(Clone, PartialEq, Eq)]
pub struct PicturePreview {
    /// What the bytes sniff as, never what the provider claimed.
    pub mime: &'static str,
    /// The bytes' BLAKE3 digest, so an image cache keys it like an asset.
    pub hash: Blake3,
    pub bytes: Arc<[u8]>,
}

/// The result a job finished with (#875): the attempt that made it and the assets in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub attempt: u32,
    /// Its outputs' media, at most [`MAX_MADE`] of them.
    pub assets: Vec<Blake3>,
}

/// Most assets of a finished job's result kept in [`Made`].
pub const MAX_MADE: usize = 64;

/// A preview reported by a job and not yet shown, made off the UI thread by [`Preview::of`].
#[derive(Clone)]
pub(crate) struct Preview {
    mime: &'static str,
    hash: Blake3,
    bytes: Arc<[u8]>,
}

impl std::fmt::Debug for PicturePreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PicturePreview").field("mime", &self.mime).field("hash", &self.hash).field("bytes", &self.bytes.len()).finish()
    }
}

// Up to 32 MiB of sound: say how much, never every byte.
impl std::fmt::Debug for AudioPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioPreview").field("take", &self.take).field("mime", &self.mime).field("hash", &self.hash).field("bytes", &self.bytes.len()).finish()
    }
}

impl std::fmt::Debug for Preview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preview").field("mime", &self.mime).field("hash", &self.hash).field("bytes", &self.bytes.len()).finish()
    }
}

impl Preview {
    /// The sound or picture in `update`'s `partial`, if it has one a card can show: bytes that
    /// sniff as audio, at most [`MAX_PREVIEW_BYTES`], or as a common web image, at most
    /// [`MAX_PICTURE_BYTES`]. Anything else (text, a link, a drawing or HDR image) shows nothing.
    pub(crate) fn of(update: &RunUpdate) -> Option<Self> {
        let RunUpdate::Progress(JobProgress::Running { partial: Some(Output::Bytes { bytes, .. }), .. }) = update else { return None };
        if bytes.is_empty() || bytes.len() > MAX_PREVIEW_BYTES {
            return None;
        }
        let mime = nodecraft_media::sniff(bytes).map(|sniffed| sniffed.mime)?;
        if !(mime.starts_with("audio/") || is_picture(mime) && bytes.len() <= MAX_PICTURE_BYTES) {
            return None;
        }
        Some(Self { mime, hash: Blake3::from_bytes(*blake3::hash(bytes).as_bytes()), bytes: Arc::clone(bytes) })
    }
}

fn is_picture(mime: &str) -> bool {
    matches!(mime, "image/jpeg" | "image/png" | "image/webp")
}

impl JobView {
    /// A job of `node` that waits in the queue, or, `skipped`, one of a card that never gets one.
    pub(crate) fn new(key: JobKey, canvas: CanvasId, node: NodeId, skipped: bool) -> Self {
        Self {
            key,
            canvas,
            node,
            provider: None,
            model: None,
            estimate: None,
            priced: false,
            up_to: false,
            state: if skipped { JobState::Cancelled } else { JobState::Queued },
            behind_run: false,
            lane: None,
            sent: false,
            cancel_requested: false,
            cancel_refused: false,
            stopping: false,
            skipped,
            reported_sent: false,
            partial: None,
            partial_attempt: 0,
            unrefused_attempt: false,
            preview: None,
            picture: None,
            made: None,
            note: None,
            detail: None,
            timing: Timing::default(),
            charge: None,
            paid_before: false,
            charged_as: None,
        }
    }

    /// A job of `node` in `state`, for tests of what shows it.
    #[doc(hidden)]
    pub fn fixture(canvas: CanvasId, node: NodeId, state: JobState) -> Self {
        Self { state, ..Self::new(JobKey { run: 1, job: JobId(1) }, canvas, node, false) }
    }

    /// The time a running job has taken, against what is usual, once it has taken a while:
    /// `1:40, usually about 2 min`.
    fn time_note(&self) -> Option<String> {
        let elapsed = self.timing.elapsed_ms.filter(|ms| *ms >= SHOW_TIME_AFTER_MS)?;
        let clock = crate::run_times::clock(elapsed);
        let typical = self.timing.typical_ms.filter(|ms| *ms > 0);
        Some(match typical {
            Some(typical) if elapsed > typical.saturating_mul(2) => format!("{clock}, longer than the usual {}", crate::run_times::round(typical)),
            Some(typical) => format!("{clock}, usually about {}", crate::run_times::round(typical)),
            None => clock,
        })
    }

    /// Moves the job's clock to `now` on the host's clock. It starts afresh when an attempt
    /// starts and when the provider takes the job off its queue. A local job may wait for other
    /// work between its steps, so its clock stops for that and then goes on.
    pub(crate) fn tick(&mut self, now: u64) {
        if matches!(self.state, JobState::Running { waiting: false, .. }) {
            let started = *self.timing.started_ms.get_or_insert(now);
            self.timing.elapsed_ms = Some(now.saturating_sub(started));
        } else if let (true, JobState::Running { .. }, Some(worked)) = (self.provider.is_none(), &self.state, self.timing.elapsed_ms) {
            self.timing.started_ms = Some(now.saturating_sub(worked));
        } else {
            self.timing.started_ms = None;
            self.timing.elapsed_ms = None;
        }
    }

    /// How long a job that just finished worked, by `now` on the host's clock.
    pub(crate) fn took_ms(&self, now: u64) -> Option<u64> {
        self.timing.started_ms.filter(|_| self.state == JobState::Done && !self.paid_before).map(|started| now.saturating_sub(started))
    }

    /// A short, plain status line for the panel.
    pub fn status(&self) -> String {
        match &self.state {
            JobState::Queued if self.cancel_requested => "Cancelling…".into(),
            JobState::Queued if self.behind_run => BEHIND_RUN.into(),
            JobState::Queued => "Queued".into(),
            JobState::Running { .. } if self.cancel_refused || self.stopping => {
                let what = if self.cancel_refused { "Cancel refused" } else { "Asked to stop" };
                format!("{what}; still running{}", if self.priced { " (may be billed)" } else { "" })
            }
            JobState::Running { .. } if self.cancel_requested => "Cancelling…".into(),
            JobState::Running { reconnecting: true, .. } => "Couldn't check on it, retrying".into(),
            // A local job says what it is doing or waiting for in its own words, how far it is
            // included.
            JobState::Running { message: Some(message), .. } if self.provider.is_none() => message.clone(),
            JobState::Running { waiting: true, position: Some(0), .. } => "Next in the provider's queue".into(),
            JobState::Running { waiting: true, position: Some(position), .. } => format!("Waiting at the provider (#{position})"),
            JobState::Running { waiting: true, .. } => "Waiting at the provider".into(),
            JobState::Running { fraction: Some(fraction), .. } => format!("Generating {}%", percent(*fraction)),
            JobState::Running { message: Some(message), .. } => self.time_note().map_or_else(|| message.clone(), |time| format!("{message} ({time})")),
            JobState::Running { .. } => self.time_note().map_or_else(|| "Generating".into(), |time| format!("Generating {time}")),
            JobState::Retrying { .. } if self.cancel_requested => "Cancelling…".into(),
            JobState::Retrying { next_attempt, .. } => format!("Retrying (attempt {next_attempt})"),
            JobState::Done if self.cancel_refused => "Finished; the provider refused to cancel".into(),
            JobState::Done if self.cancel_requested => "Finished before it could be cancelled".into(),
            JobState::Done if self.paid_before => "Done with a held result".into(),
            JobState::Done => "Done".into(),
            JobState::Failed { .. } if self.cancel_requested => "Failed before it could be cancelled".into(),
            JobState::Failed { cause: Some(cause), reason } => format!("Failed: {}", failure_label(*cause, reason)),
            JobState::Failed { .. } => "Failed".into(),
            JobState::Cancelled if self.skipped => "Stopped before it was sent".into(),
            JobState::Cancelled if self.sent && self.priced => "Cancelled after it was sent (cost unresolved)".into(),
            JobState::Cancelled if self.sent => "Cancelled after it was sent".into(),
            JobState::Cancelled => "Cancelled before it was sent".into(),
        }
    }
}

impl JobView {
    /// Whether this ended job may have been charged with no result kept for it: it reached the
    /// provider and then ended for a reason that doesn't prove the provider refused it (a
    /// timeout, a lost connection, a provider-side failure, an unreadable reply, a cancel after
    /// it was sent). Running its row again sends new keys, so a bulk "retry failed" leaves such a
    /// row for the person to decide (#163). A create refused outright (blocked content,
    /// unsupported input, busy, rate limited, budget, API key) was not run, so it isn't. The same
    /// causes prove nothing about a job the provider took: a safety filter may withhold a result
    /// that was made and billed, and a refused status check says nothing about the job.
    pub fn may_have_been_charged(&self) -> bool {
        match &self.state {
            JobState::Failed { cause, .. } => self.sent && (self.unrefused_attempt || self.reported_sent || !refusal(*cause)),
            JobState::Cancelled => self.sent,
            _ => false,
        }
    }
}

/// What a job says that waits for a slot of its provider which other runs' jobs have.
pub const BEHIND_RUN: &str = "Waiting for another run";

/// Whether a job admitted at `estimate` costs something: a price of zero is free, one that isn't
/// known is not.
pub(crate) fn costs(estimate: Option<Money>) -> bool {
    estimate.is_none_or(|price| price.micros > 0)
}

/// A cause that, as the answer to a create, means the provider refused the job before running it,
/// so it wasn't charged. It says nothing about a job the provider already took.
fn refusal(cause: Option<Cause>) -> bool {
    matches!(cause, Some(Cause::BlockedContent | Cause::UnsupportedInput | Cause::Busy | Cause::RateLimited | Cause::Budget | Cause::Auth))
}

fn percent(fraction: f32) -> u32 {
    // `fraction` is clamped to 0–1 when stored, so the cast can't overflow.
    (fraction * 100.0).round().clamp(0.0, 100.0) as u32
}

/// A short name for what went wrong.
pub fn cause_label(cause: Cause) -> &'static str {
    match cause {
        Cause::BlockedContent => "content blocked",
        Cause::UnsupportedInput => "input not supported",
        Cause::Busy => "provider busy",
        Cause::RateLimited => "rate limited",
        Cause::Timeout => "timed out",
        Cause::Budget => "budget or credit",
        Cause::Auth => "API key",
        Cause::Network => "network",
        Cause::Server => "provider error",
        Cause::Malformed => "unexpected reply",
        Cause::TooLarge => "too large",
        Cause::NotFound => "job not found",
        Cause::Cancelled => "cancelled",
        Cause::JobFailed => "the job failed",
        Cause::Expired => "took too long",
        _ => "error",
    }
}

/// What to do about a failure, in one sentence.
pub fn fix_hint(cause: Cause) -> &'static str {
    match cause {
        Cause::BlockedContent => "Change the prompt or the input the provider refused, then run it again.",
        Cause::UnsupportedInput => "Check the input's format, size or length against the model, or pick another model.",
        Cause::Busy | Cause::RateLimited => "The provider is overloaded. Wait a moment and retry.",
        Cause::Timeout | Cause::Network => "Check your connection and retry.",
        Cause::Budget => "Raise the budget in Settings, or add credit with the provider.",
        Cause::Auth => "Check the API key for this provider in Settings.",
        Cause::Server | Cause::Malformed => "The provider failed on its side. Retry, or try another model.",
        Cause::TooLarge => "Make a smaller or shorter result, or save fewer files in one run.",
        Cause::NotFound | Cause::Expired => "The provider lost the job. Run it again; it may already have been charged.",
        Cause::JobFailed => "The model ran and failed. Change its inputs or settings before running it again.",
        _ => "Retry, or check the error.",
    }
}

/// What a context-window refusal (#84) is called where other failures show their cause.
pub const CONTEXT_LIMIT_LABEL: &str = "too long for the model";
/// What to do about a context-window refusal, in one sentence.
pub const CONTEXT_LIMIT_HINT: &str = "Shorten the prompt, connect fewer or smaller inputs, or pick a model with a larger context.";

/// What a failure is called where the provider has no such model for this account.
pub const MODEL_REFUSED_LABEL: &str = "the model isn't offered to your account";
/// What to do about it, in one sentence.
pub const MODEL_REFUSED_HINT: &str = "Choose another model, or ask the provider for access to this one.";

/// Whether a provider answered that it has no such model for this account: it doesn't exist there,
/// was withdrawn, or has to be asked for. An answer about a job that is gone is something else, and so is
/// one whose adapter says that it may have been billed (it doesn't take it for a refusal), or about a job
/// that the provider has. That a request without a proven refusal may have been charged, which the host
/// adds, doesn't change what the provider said: whoever shows this says that as well.
pub fn is_model_refused(reason: &str) -> bool {
    let (_, why) = Unfinished::read(reason);
    let Some(cause @ (Cause::NotFound | Cause::Auth)) = Cause::from_error_text(why) else { return false };
    let said = why.get(cause.label().len()..).unwrap_or_default().to_lowercase();
    if ["billed", "may still finish it", "its result once more", "stopped asking"].iter().any(|words| said.contains(words)) {
        return false;
    }
    match cause {
        // "The model `x` does not exist or you do not have access to it", "model: x".
        Cause::NotFound => said.contains("model") && !["task", "prompt", "no longer has this", "resumable"].iter().any(|words| said.contains(words)),
        // ModelArk's name for one that has to be switched on first. Any other refusal is about the key.
        _ => ["modelnotopen", "invalidendpointormodel.notfound"].iter().any(|code| said.contains(code)),
    }
}

/// What a job is called that its run didn't send, having reached the most it may cost.
pub const LIMIT_LABEL: &str = "the run reached its limit";
/// What to do about it, in one sentence.
pub const LIMIT_HINT: &str = "Continue with a higher limit to run only what is missing.";

/// What a job is called that its run didn't send, having sent as many without a price as were accepted.
pub const COUNT_LABEL: &str = "the run sent all the jobs it was accepted for";
/// What to do about it, in one sentence.
pub const COUNT_HINT: &str = "Continue at a new price to run only what is missing.";

/// The same where a run that goes on can't tell what is missing, or there is no such run: nothing is
/// promised about what was finished.
pub const LIMIT_AGAIN_HINT: &str = "Run it again with a higher limit. The price is shown first.";

/// [`cause_label`] for a failure whose text is known: a context-window refusal is named as one
/// rather than as just another unsupported input, and the run's own limit isn't called a budget.
pub fn failure_label(cause: Cause, reason: &str) -> &'static str {
    if is_limit_stop(reason) {
        return if crate::run_ceiling::is_count_stop(reason) { COUNT_LABEL } else { LIMIT_LABEL };
    }
    if is_model_refused(reason) {
        return MODEL_REFUSED_LABEL;
    }
    if cause == Cause::UnsupportedInput && nodecraft_providers::is_context_limit_text(reason) { CONTEXT_LIMIT_LABEL } else { cause_label(cause) }
}

/// Whether a job failed because its run reached the most it may cost, or the first of a card's items or
/// variations that are missing did.
pub fn is_limit_stop(reason: &str) -> bool {
    refused_for_money(reason).is_some_and(|(_, why)| crate::run_ceiling::is_limit_stop(why))
}

/// For a failure because of a budget or the run's own limit: how much is missing where the rest was
/// made, and what was refused why. A technique's failure names the card inside it that was refused,
/// before or after the count.
pub fn refused_for_money(reason: &str) -> Option<(Option<Unfinished>, &str)> {
    let unnamed = |reason: &'_ str| -> usize {
        let name = reason.strip_prefix('“').and_then(|rest| rest.split_once("”: "));
        name.map_or(0, |(_, rest)| reason.len().saturating_sub(rest.len()))
    };
    let (unfinished, why) = Unfinished::read(reason.get(unnamed(reason)..)?);
    let why = why.get(unnamed(why)..)?;
    why.strip_prefix(crate::jobs::REFUSAL_PREFIX).map(|why| (unfinished, why))
}

/// [`fix_hint`] for a failure whose text is known, with the context-window refusal's own advice.
pub fn failure_hint(cause: Cause, reason: &str) -> &'static str {
    if is_limit_stop(reason) {
        return if crate::run_ceiling::is_count_stop(reason) { COUNT_HINT } else { LIMIT_HINT };
    }
    if is_model_refused(reason) {
        return MODEL_REFUSED_HINT;
    }
    if cause == Cause::UnsupportedInput && nodecraft_providers::is_context_limit_text(reason) { CONTEXT_LIMIT_HINT } else { fix_hint(cause) }
}

/// Whether a card's run ended with `reason` only because a card before it gave no result: it was
/// never sent, and runs once that one does.
pub fn is_skipped(reason: &str) -> bool {
    reason.starts_with(nodecraft_exec::run::SKIPPED)
}

/// Whether a failure reason itself says that the job may be billed: its provider may have taken it,
/// or may still finish it. [`JobView::may_have_been_charged`] goes by the cause alone, and an answer
/// that names a refusal doesn't always prove that nothing was accepted.
pub fn says_may_be_billed(reason: &str) -> bool {
    ["may have been charged", "may still finish it", "couldn't get its result from the provider"].iter().any(|words| reason.contains(words))
}

/// The cause named by a job's failure reason: a provider error's own prefix, or a budget refusal. For a
/// card that made the rest of its items or variations, why the first of those is missing that aren't there.
pub fn cause_of(reason: &str) -> Option<Cause> {
    if refused_for_money(reason).is_some() {
        return Some(Cause::Budget);
    }
    Cause::from_error_text(Unfinished::read(reason).1)
}

/// The provider's reports for each job since the last pump, written by the update sink off the
/// UI thread. A job keeps one entry, so repeated reports replace each other.
#[derive(Default)]
pub(crate) struct Reports(BTreeMap<JobId, Report>);

#[derive(Default)]
pub(crate) struct Report {
    sent: bool,
    /// The latest progress, which replaces what the job showed.
    latest: Option<Latest>,
    /// A poll failed after the latest progress and is being retried.
    reconnecting: bool,
    cancel_refused: bool,
    stopping: bool,
    /// Text streamed since the last pump, by attempt `text_attempt`.
    text: String,
    text_attempt: u32,
    /// What the finished job wants the user to know about its result.
    note: Option<String>,
    /// The latest preview since the last pump, and the attempt it came from.
    preview: Option<(u32, Preview)>,
    /// What a local job said about why it is failing.
    detail: Option<String>,
}

enum Latest {
    Waiting(Option<u32>),
    /// A local job waits for other work here.
    WaitingHere(String),
    Running {
        fraction: Option<f32>,
        message: Option<String>,
    },
}

impl Reports {
    /// Notes `preview` from `attempt` of `job`, replacing one not yet shown. A late one from an
    /// earlier attempt is dropped.
    pub(crate) fn note_preview(&mut self, job: JobId, attempt: u32, preview: Preview) {
        let report = self.0.entry(job).or_default();
        report.sent = true;
        if report.preview.as_ref().is_none_or(|(had, _)| attempt >= *had) {
            report.preview = Some((attempt, preview));
        }
    }

    /// Notes what local job `job` says about itself. It says nothing about being sent: a local
    /// job costs nothing.
    pub(crate) fn note_local(&mut self, job: JobId, said: nodecraft_exec::run::Report) {
        use nodecraft_exec::run::Report as Said;
        let report = self.0.entry(job).or_default();
        match said {
            Said::Progress { fraction, message } => {
                let fraction = fraction.filter(|f| f.is_finite()).map(|f| f.clamp(0.0, 1.0));
                report.latest = Some(Latest::Running { fraction, message: Some(bounded(&message)) });
            }
            Said::Waiting(message) => report.latest = Some(Latest::WaitingHere(bounded(&message))),
            Said::Detail(detail) => report.detail = Some(bounded_detail(&detail)),
        }
    }

    /// Notes `update` from `attempt` of `job` (1 for the first).
    pub(crate) fn note(&mut self, job: JobId, attempt: u32, update: &RunUpdate) {
        let report = self.0.entry(job).or_default();
        match update {
            RunUpdate::Submitted(_) | RunUpdate::Withheld => report.sent = true,
            RunUpdate::Progress(JobProgress::Queued { position }) => {
                report.sent = true;
                report.latest = Some(Latest::Waiting(*position));
                report.reconnecting = false;
            }
            RunUpdate::Progress(JobProgress::Running { fraction, message, .. }) => {
                report.sent = true;
                let fraction = fraction.filter(|f| f.is_finite()).map(|f| f.clamp(0.0, 1.0));
                report.latest = Some(Latest::Running { fraction, message: message.as_deref().map(bounded) });
                report.reconnecting = false;
            }
            RunUpdate::Progress(JobProgress::Done(_) | JobProgress::Failed(_)) => report.sent = true,
            RunUpdate::PollRetry(_) => report.reconnecting = true,
            RunUpdate::CancelRefused(_) => {
                report.sent = true;
                report.cancel_refused = true;
            }
            RunUpdate::Stopping(_) => {
                report.sent = true;
                report.stopping = true;
            }
            RunUpdate::Note(note) => report.note = Some(bounded(note)),
            RunUpdate::Text(piece) => {
                report.sent = true;
                // A later attempt answers afresh; a late piece of an earlier one is dropped.
                if attempt > report.text_attempt {
                    report.text.clear();
                    report.text_attempt = attempt;
                }
                if attempt == report.text_attempt {
                    append(&mut report.text, piece);
                }
            }
        }
    }
}

/// The jobs of one run, live ones by id.
#[derive(Default)]
pub(crate) struct RunJobs {
    pub(crate) live: BTreeMap<JobId, JobView>,
    /// Jobs that ended since the host last collected them.
    pub(crate) ended: Vec<JobView>,
    /// What finished jobs reported about their results, for the host to raise as notices.
    pub(crate) notes: Vec<(CanvasId, NodeId, String)>,
    /// Lanes whose slots other runs' jobs have.
    held: Vec<nodecraft_exec::scheduler::Lane>,
}

impl RunJobs {
    /// Folds the provider's latest reports into the live jobs. The text they streamed is taken,
    /// so absorbing the same reports again doesn't repeat it.
    pub(crate) fn absorb_reports(&mut self, reports: &mut Reports) {
        for (job, report) in &mut reports.0 {
            let Some(view) = self.live.get_mut(job) else { continue };
            view.sent |= report.sent;
            view.reported_sent |= report.sent;
            view.cancel_refused |= report.cancel_refused;
            view.stopping |= report.stopping;
            if let Some(note) = report.note.take() {
                self.notes.push((view.canvas, view.node, note.clone()));
                view.note = Some(note);
            }
            if let Some(detail) = report.detail.take() {
                view.detail = Some(detail);
            }
            if !report.text.is_empty() {
                let text = std::mem::take(&mut report.text);
                // The scheduler's retry events may come in the same pump as the new attempt's
                // text, before or after it: the attempt decides, not the order.
                if report.text_attempt > view.partial_attempt {
                    view.partial = None;
                    view.partial_attempt = report.text_attempt;
                }
                if report.text_attempt == view.partial_attempt {
                    append(Arc::make_mut(view.partial.get_or_insert_default()), &text);
                }
            }
            // Shown only while the attempt that made it runs: a retry starts afresh. Like text,
            // a preview of the next attempt may come before its start event, so it waits.
            let running = match view.state {
                JobState::Running { attempt, .. } => Some(attempt),
                _ => None,
            };
            match report.preview.take() {
                Some((attempt, Preview { mime, hash, bytes })) if running == Some(attempt) && is_picture(mime) => {
                    view.picture = Some(PicturePreview { mime, hash, bytes });
                }
                Some((attempt, preview)) if running == Some(attempt) => {
                    let take = Take { job: view.key, attempt };
                    view.preview = Some(AudioPreview { take, mime: preview.mime, hash: preview.hash, bytes: preview.bytes });
                }
                Some((attempt, preview)) if running.is_none_or(|running| attempt > running) => report.preview = Some((attempt, preview)),
                _ => {}
            }
            let JobState::Running { waiting, position, fraction, message, reconnecting, .. } = &mut view.state else { continue };
            match &report.latest {
                Some(Latest::Waiting(at)) => {
                    *waiting = true;
                    *position = *at;
                    *message = None;
                }
                Some(Latest::WaitingHere(what_for)) => {
                    *waiting = true;
                    *position = None;
                    *message = Some(what_for.clone());
                }
                Some(Latest::Running { fraction: reported, message: said }) => {
                    *waiting = false;
                    *position = None;
                    // A provider that sometimes leaves the fraction out keeps the last one.
                    if reported.is_some() {
                        *fraction = *reported;
                    }
                    message.clone_from(said);
                }
                None => {}
            }
            *reconnecting = report.reconnecting || (*reconnecting && report.latest.is_none());
        }
    }

    /// Puts a new job on `lane`'s queue.
    pub(crate) fn queue(&mut self, job: JobId, lane: &nodecraft_exec::scheduler::Lane) {
        let behind = self.held.contains(lane);
        if let Some(view) = self.live.get_mut(&job) {
            (view.behind_run, view.lane) = (behind, Some(lane.clone()));
        }
    }

    /// Notes whether the jobs waiting on `lane` wait for other runs' jobs.
    pub(crate) fn lane_held(&mut self, lane: &nodecraft_exec::scheduler::Lane, held: bool) {
        for view in self.live.values_mut().filter(|view| view.lane.as_ref() == Some(lane)) {
            view.behind_run = held && view.state == JobState::Queued;
        }
        if held {
            if !self.held.contains(lane) {
                self.held.push(lane.clone());
            }
        } else {
            self.held.retain(|held| held != lane);
        }
    }

    pub(crate) fn started(&mut self, job: JobId, attempt: u32) {
        if let Some(view) = self.live.get_mut(&job) {
            view.behind_run = false;
            view.state = JobState::Running { attempt, waiting: false, position: None, fraction: None, message: None, reconnecting: false };
            // From here a request may be in flight, whether or not the provider says so.
            view.sent |= view.provider.is_some() && !view.paid_before;
        }
    }

    pub(crate) fn retrying(&mut self, job: JobId, next_attempt: u32, reason: &str) {
        if let Some(view) = self.live.get_mut(&job) {
            // The attempt that failed may have been run: a later refusal doesn't undo that.
            view.unrefused_attempt |= view.sent && !refusal(cause_of(reason));
            view.state = JobState::Retrying { next_attempt, reason: bounded(reason) };
            view.preview = None;
            view.picture = None;
            // The next attempt answers afresh, unless its text already arrived this pump.
            if view.partial_attempt < next_attempt {
                view.partial = None;
            }
        }
    }

    /// Notes the media in the result `outputs` that job `job` is about to finish with (#875).
    pub(crate) fn made(&mut self, job: JobId, outputs: &[(String, nodecraft_types::Value)]) {
        let Some(view) = self.live.get_mut(&job) else { return };
        let attempt = match view.state {
            JobState::Running { attempt, .. } => attempt,
            _ => 1,
        };
        let mut assets = Vec::new();
        for (_, value) in outputs {
            media(value, &mut assets, 0);
        }
        view.made = Some(Made { attempt, assets });
    }

    /// Ends a job, moving it to `ended`. A job that already ended is left as it was.
    pub(crate) fn end(&mut self, job: JobId, state: JobState) {
        let Some(mut view) = self.live.remove(&job) else { return };
        view.behind_run = false;
        let first_attempt = match &view.state {
            JobState::Queued => true,
            JobState::Running { attempt, .. } => *attempt <= 1,
            _ => false,
        };
        view.state = match state {
            JobState::Failed { reason, cause } => {
                // The runner refuses before it sends anything; an earlier attempt may have.
                if crate::jobs::is_budget_refusal(&reason) && first_attempt && !view.reported_sent {
                    view.sent = false;
                }
                JobState::Failed { cause: cause.or_else(|| cause_of(&reason)), reason: bounded(&reason) }
            }
            other => other,
        };
        // A finished answer is recorded whole; what streamed of it is no longer needed.
        if view.state == JobState::Done {
            view.partial = None;
        }
        // A sound is played from its result once it has one; a preview of one that never
        // finished isn't kept, so the recent jobs hold no audio.
        view.preview = None;
        view.picture = None;
        if view.state != JobState::Done {
            view.made = None;
        }
        if !matches!(view.state, JobState::Failed { .. }) {
            view.detail = None;
        }
        self.ended.push(view);
    }
}

/// Adds the media in `value` (and in its lists, `depth` deep so far) to `assets`, up to
/// [`MAX_MADE`].
fn media(value: &nodecraft_types::Value, assets: &mut Vec<Blake3>, depth: usize) {
    match value {
        nodecraft_types::Value::Media(asset) if assets.len() < MAX_MADE => assets.push(asset.hash),
        nodecraft_types::Value::List(items) if depth < 2 => {
            for item in items {
                media(item, assets, depth.saturating_add(1));
            }
        }
        _ => {}
    }
}

/// Appends `piece` to `text`, up to [`nodecraft_providers::MAX_STREAMED_TEXT`] bytes.
fn append(text: &mut String, piece: &str) {
    let room = nodecraft_providers::MAX_STREAMED_TEXT.saturating_sub(text.len());
    let mut end = room.min(piece.len());
    while !piece.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.push_str(piece.get(..end).unwrap_or_default());
}

/// The first few lines of `text`, each cut to [`MAX_TEXT`] characters.
fn bounded_detail(text: &str) -> String {
    text.lines().take(MAX_DETAIL_LINES).map(bounded).collect::<Vec<_>>().join("\n")
}

/// `text` cut to [`MAX_TEXT`] characters.
fn bounded(text: &str) -> String {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}…", text.get(..end).unwrap_or_default()),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_providers::ProviderError;
    use nodecraft_types::{AssetRef, Value};

    #[test]
    fn a_model_the_account_has_no_access_to_is_told_from_a_job_that_is_gone() {
        let failed = |kind, message: &str| ProviderError::new(kind, message).to_string();
        for reason in [
            failed(Cause::NotFound, "The model `gpt-9` does not exist or you do not have access to it."),
            failed(Cause::NotFound, "the requested OpenAI image model or endpoint is unavailable"),
            failed(Cause::NotFound, "model: claude-9"),
            failed(Cause::Auth, "Seedream refused the request (HTTP 404, ModelNotOpen)"),
            failed(Cause::NotFound, "model: claude-9; it may have been charged. Run this card again, unchanged, to get its result without paying twice"),
        ] {
            assert!(is_model_refused(&reason), "{reason}");
            let cause = cause_of(&reason).unwrap();
            assert_eq!((failure_label(cause, &reason), failure_hint(cause, &reason)), (MODEL_REFUSED_LABEL, MODEL_REFUSED_HINT));
        }
        for reason in [
            failed(Cause::NotFound, "Black Forest Labs no longer has this task"),
            failed(Cause::NotFound, "the server no longer knows this prompt (was it restarted?)"),
            failed(Cause::NotFound, "HTTP 404: no details"),
            failed(Cause::Auth, "check OpenAI image model access and the API key"),
            failed(Cause::Server, "the model is overloaded"),
            // Not taken for a refusal by its adapter.
            failed(Cause::NotFound, "Higgsfield doesn't know that request or model on this account: no details; it may have been billed"),
            failed(Cause::NotFound, "no such model or endpoint; the request may have been billed"),
            failed(Cause::NotFound, "no model here; the provider may still finish it. Run this card again, unchanged, to get the result without paying twice"),
            failed(Cause::Auth, "Seedream refused the request (HTTP 404, ModelNotOpen); it may have been billed"),
            "the model does not exist".to_owned(),
            String::new(),
        ] {
            assert!(!is_model_refused(&reason), "{reason}");
        }
    }

    fn view(state: JobState) -> JobView {
        JobView {
            key: JobKey { run: 1, job: JobId(1) },
            canvas: CanvasId::from_bytes([1; 16]),
            node: NodeId::from_bytes([2; 16]),
            provider: Some("mock".into()),
            model: Some("m".into()),
            estimate: None,
            priced: true,
            up_to: false,
            state,
            behind_run: false,
            lane: None,
            sent: false,
            cancel_requested: false,
            cancel_refused: false,
            stopping: false,
            skipped: false,
            reported_sent: false,
            partial: None,
            partial_attempt: 0,
            unrefused_attempt: false,
            preview: None,
            picture: None,
            made: None,
            note: None,
            detail: None,
            timing: Timing::default(),
            charge: None,
            paid_before: false,
            charged_as: None,
        }
    }

    #[test]
    fn a_job_without_progress_shows_its_time_against_the_usual() {
        let running = |waiting, fraction| JobState::Running { attempt: 1, waiting, position: None, fraction, message: None, reconnecting: false };
        let mut v = view(running(false, None));
        v.timing.typical_ms = Some(118_000);
        v.tick(1_000);
        assert_eq!(v.status(), "Generating", "a clock helps only once it takes a while");
        v.tick(101_000);
        assert_eq!(v.status(), "Generating 1:40, usually about 2 min");
        v.tick(301_000);
        assert_eq!(v.status(), "Generating 5:00, longer than the usual 2 min");
        v.timing.typical_ms = None;
        assert_eq!(v.status(), "Generating 5:00");
        v.state = running(false, Some(0.4));
        assert_eq!(v.status(), "Generating 40%", "the provider's own progress says more");
        let message = Some("Veo is generating the video".to_owned());
        v.state = JobState::Running { attempt: 1, waiting: false, position: None, fraction: None, message, reconnecting: false };
        assert_eq!(v.status(), "Veo is generating the video (5:00)");
        // Time in the provider's queue isn't time spent working.
        v.state = running(true, None);
        v.tick(400_000);
        v.state = running(false, None);
        v.tick(500_000);
        v.tick(510_000);
        assert_eq!(v.status(), "Generating 0:10");
        assert_eq!(v.took_ms(512_000), None, "only a finished job counts");
        v.state = JobState::Done;
        assert_eq!(v.took_ms(512_000), Some(12_000));
    }

    #[test]
    fn the_place_in_the_providers_queue_is_shown() {
        let waiting = |position| view(JobState::Running { attempt: 1, waiting: true, position, fraction: None, message: None, reconnecting: false }).status();
        assert_eq!(waiting(Some(3)), "Waiting at the provider (#3)");
        assert_eq!(waiting(Some(0)), "Next in the provider's queue");
        assert_eq!(waiting(None), "Waiting at the provider");
    }

    #[test]
    fn every_provider_error_names_its_cause() {
        for kind in Cause::ALL {
            assert_eq!(cause_of(&ProviderError::new(kind, "details: with a colon").to_string()), Some(kind));
        }
        assert_eq!(cause_of("budget: over the session cap"), Some(Cause::Budget));
        // A technique names its card that was refused, before or after what is missing.
        let limit = "budget: the run stopped at its limit of 1 USD; quote and accept a higher one to go on";
        for (reason, missing) in [
            (format!("“An owl”: {limit}"), None),
            (format!("“A: b”: 1 of 2 items didn't finish: {limit}"), Some(1)),
            (format!("2 of 3 items didn't finish: “An owl”: {limit}"), Some(2)),
            (format!("“An owl”: 1 of 4 variations didn't finish: “An owl”: {limit}"), Some(1)),
        ] {
            assert!(is_limit_stop(&reason) && cause_of(&reason) == Some(Cause::Budget), "{reason}");
            let (unfinished, why) = refused_for_money(&reason).unwrap();
            assert_eq!(unfinished.map(|unfinished| unfinished.missing), missing, "{reason}");
            assert!(why.starts_with("the run stopped at its limit"), "{why}");
        }
        for reason in ["“An owl”", "“An owl”: ", "“", "", "“An owl”: unsupported input: budget: 1", "“An owl”: it said budget: 1"] {
            assert!(refused_for_money(reason).is_none() && !is_limit_stop(reason), "{reason}");
        }
        assert_eq!(cause_of("the model's result went missing"), None);
    }

    #[test]
    fn cancelled_jobs_say_whether_they_may_be_billed() {
        let mut v = view(JobState::Cancelled);
        assert_eq!(v.status(), "Cancelled before it was sent");
        v.sent = true;
        assert!(v.status().contains("cost unresolved"), "{}", v.status());
        v.priced = false;
        assert_eq!(v.status(), "Cancelled after it was sent", "free work has no cost to resolve");
        let mut done = view(JobState::Done);
        done.cancel_requested = true;
        assert_eq!(done.status(), "Finished before it could be cancelled");
    }

    /// A provider that took the cancel refused nothing, and free work is never billed.
    #[test]
    fn a_job_that_goes_on_after_its_cancel_says_why_and_whether_it_may_be_billed() {
        let after = |update: RunUpdate, priced: bool| {
            let mut jobs = RunJobs::default();
            let running = JobState::Running { attempt: 1, waiting: false, position: None, fraction: None, message: None, reconnecting: false };
            jobs.live.insert(JobId(1), JobView { cancel_requested: true, priced, ..view(running) });
            let mut reports = Reports::default();
            reports.note(JobId(1), 1, &update);
            jobs.absorb_reports(&mut reports);
            let live = jobs.live[&JobId(1)].clone();
            jobs.end(JobId(1), JobState::Done);
            (live.status(), live.cancel_refused, jobs.ended.remove(0).status())
        };
        let (stopping, refused) = (|| RunUpdate::Stopping("still running".into()), || RunUpdate::CancelRefused("no".into()));
        let finished = "Finished before it could be cancelled".to_owned();
        assert_eq!(after(stopping(), false), ("Asked to stop; still running".into(), false, finished.clone()));
        assert_eq!(after(stopping(), true), ("Asked to stop; still running (may be billed)".into(), false, finished));
        let finished = "Finished; the provider refused to cancel".to_owned();
        assert_eq!(after(refused(), false), ("Cancel refused; still running".into(), true, finished.clone()));
        assert_eq!(after(refused(), true), ("Cancel refused; still running (may be billed)".into(), true, finished));
    }

    #[test]
    fn only_a_job_that_reached_the_provider_and_wasnt_refused_may_have_been_charged() {
        let failed = |cause: Option<Cause>, sent: bool| {
            let mut v = view(JobState::Failed { reason: "x".into(), cause });
            v.sent = sent;
            v.may_have_been_charged()
        };
        for cause in
            [Some(Cause::Timeout), Some(Cause::Network), Some(Cause::Server), Some(Cause::Malformed), Some(Cause::TooLarge), Some(Cause::JobFailed), None]
        {
            assert!(failed(cause, true), "{cause:?}");
            assert!(!failed(cause, false), "never sent: {cause:?}");
        }
        for cause in [Cause::BlockedContent, Cause::UnsupportedInput, Cause::Busy, Cause::RateLimited, Cause::Budget, Cause::Auth] {
            assert!(!failed(Some(cause), true), "a refusal: {cause:?}");
        }
        // Once the provider took the job, the same causes don't say it wasn't run.
        for cause in Cause::ALL {
            let mut taken = view(JobState::Failed { reason: "x".into(), cause: Some(cause) });
            (taken.sent, taken.reported_sent) = (true, true);
            assert!(taken.may_have_been_charged(), "taken, then: {cause:?}");
        }
        let mut cancelled = view(JobState::Cancelled);
        assert!(!cancelled.may_have_been_charged());
        cancelled.sent = true;
        assert!(cancelled.may_have_been_charged());
        assert!(!view(JobState::Done).may_have_been_charged());
    }

    #[test]
    fn an_attempt_that_may_have_run_keeps_the_job_possibly_charged_whatever_the_last_attempt_says() {
        let running = |attempt| JobState::Running { attempt, waiting: false, position: None, fraction: None, message: None, reconnecting: false };
        let refused = JobState::Failed { reason: "rate limited".into(), cause: Some(Cause::RateLimited) };
        let ended = |first: Cause| {
            let mut jobs = RunJobs::default();
            jobs.live.insert(JobId(1), view(running(1)));
            jobs.started(JobId(1), 1);
            jobs.retrying(JobId(1), 2, &ProviderError::new(first, "first attempt").to_string());
            jobs.started(JobId(1), 2);
            jobs.end(JobId(1), refused.clone());
            jobs.ended.remove(0)
        };
        assert!(ended(Cause::Timeout).may_have_been_charged(), "a timed-out attempt may have run");
        assert!(ended(Cause::Network).may_have_been_charged());
        assert!(!ended(Cause::Busy).may_have_been_charged(), "busy, then rate limited: never run");
    }

    #[test]
    fn hostile_progress_is_bounded() {
        let mut reports = Reports::default();
        let long = "é".repeat(10_000);
        reports.note(JobId(1), 1, &RunUpdate::Progress(JobProgress::Running { fraction: Some(f32::NAN), message: Some(long), partial: None }));
        reports.note(JobId(2), 1, &RunUpdate::Progress(JobProgress::Running { fraction: Some(7.0), message: None, partial: None }));
        let mut jobs = RunJobs::default();
        for id in [1, 2] {
            let mut v = view(JobState::Running { attempt: 1, waiting: false, position: None, fraction: None, message: None, reconnecting: false });
            v.key.job = JobId(id);
            jobs.live.insert(JobId(id), v);
        }
        jobs.absorb_reports(&mut reports);
        let JobState::Running { fraction, message, .. } = &jobs.live[&JobId(1)].state else { panic!() };
        assert_eq!(*fraction, None);
        assert_eq!(message.as_ref().unwrap().chars().count(), MAX_TEXT + 1);
        assert_eq!(jobs.live[&JobId(2)].status(), "Generating 100%");
        assert!(jobs.live[&JobId(1)].sent);
    }

    #[test]
    fn a_local_job_says_how_it_is_doing_and_why_it_failed_and_is_never_billed() {
        use nodecraft_exec::run::Report as Said;
        let local = || {
            let mut v = view(JobState::Running { attempt: 1, waiting: false, position: None, fraction: None, message: None, reconnecting: false });
            (v.provider, v.model) = (None, None);
            v
        };
        let mut jobs = RunJobs::default();
        jobs.live.insert(JobId(1), local());
        jobs.live.insert(JobId(2), local());
        let mut reports = Reports::default();
        reports.note_local(JobId(1), Said::Progress { fraction: Some(0.4), message: "Rendering 40%, about 2 min left".into() });
        reports.note_local(JobId(2), Said::Progress { fraction: Some(f32::NAN), message: "é".repeat(10_000) });
        jobs.absorb_reports(&mut reports);
        let first = &jobs.live[&JobId(1)];
        assert_eq!(first.status(), "Rendering 40%, about 2 min left");
        assert!(matches!(first.state, JobState::Running { fraction: Some(f), .. } if (f - 0.4).abs() < 1e-6));
        assert!(jobs.live[&JobId(2)].status().chars().count() <= MAX_TEXT + 1);
        reports.note_local(JobId(1), Said::Detail("moov atom not found\nb\nc\nd\ne".into()));
        reports.note_local(JobId(2), Said::Detail("said on the way".into()));
        jobs.absorb_reports(&mut reports);
        jobs.end(JobId(1), JobState::Failed { reason: "a connected video can't be read".into(), cause: None });
        jobs.end(JobId(2), JobState::Done);
        assert_eq!(jobs.ended[0].detail.as_deref(), Some("moov atom not found\nb\nc\nd"));
        assert_eq!(jobs.ended[1].detail, None, "a finished job has nothing to explain");
        assert!(jobs.ended.iter().all(|v| !v.sent && !v.reported_sent && !v.may_have_been_charged()));
    }

    #[test]
    fn what_a_partial_result_left_behind_stays_on_the_finished_job_beside_its_time() {
        let mut jobs = RunJobs::default();
        jobs.live.insert(JobId(1), view(JobState::Queued));
        jobs.started(JobId(1), 1);
        jobs.live.get_mut(&JobId(1)).unwrap().tick(1_000);
        let mut reports = Reports::default();
        reports.note(JobId(1), 1, &RunUpdate::Note("1 file was too large to fetch: long.mp4".into()));
        jobs.absorb_reports(&mut reports);
        jobs.absorb_reports(&mut reports);
        jobs.end(JobId(1), JobState::Done);
        let done = &jobs.ended[0];
        assert_eq!(done.note.as_deref(), Some("1 file was too large to fetch: long.mp4"));
        assert_eq!((done.detail.as_deref(), done.took_ms(61_000)), (None, Some(60_000)), "it counts towards the usual time");
        assert_eq!(jobs.notes, [(done.canvas, done.node, "1 file was too large to fetch: long.mp4".to_owned())], "told once");
    }

    #[test]
    fn a_render_waiting_for_another_is_not_at_a_provider_and_its_clock_stands_still() {
        use nodecraft_exec::run::Report as Said;
        let mut v = view(JobState::Running { attempt: 1, waiting: false, position: None, fraction: None, message: None, reconnecting: false });
        (v.provider, v.model) = (None, None);
        let mut jobs = RunJobs::default();
        jobs.live.insert(JobId(1), v);
        let mut reports = Reports::default();
        let mut at = |now, said| {
            reports.note_local(JobId(1), said);
            jobs.absorb_reports(&mut reports);
            let view = jobs.live.get_mut(&JobId(1)).unwrap();
            view.tick(now);
            (view.status(), view.timing.elapsed_ms)
        };
        let part = |n: u32| Said::Progress { fraction: Some(0.5), message: format!("Part {n}") };
        let wait = || Said::Waiting("Waiting for another video to finish rendering".into());
        let waiting = "Waiting for another video to finish rendering".to_owned();
        assert_eq!(at(1_000, wait()), (waiting.clone(), None), "it hasn't begun");
        assert_eq!(at(90_000, part(1)), ("Part 1".into(), Some(0)));
        assert_eq!(at(100_000, part(1)), ("Part 1".into(), Some(10_000)));
        // The next part has to wait for its turn again.
        assert_eq!(at(101_000, wait()), (waiting.clone(), Some(10_000)));
        assert_eq!(at(500_000, wait()), (waiting, Some(10_000)));
        assert_eq!(at(505_000, part(2)), ("Part 2".into(), Some(15_000)), "what it worked before still counts");
    }

    #[test]
    fn reports_after_the_end_change_nothing() {
        let mut jobs = RunJobs::default();
        jobs.live.insert(JobId(7), view(JobState::Queued));
        jobs.end(JobId(7), JobState::Done);
        let mut late = Reports::default();
        late.note(JobId(7), 1, &RunUpdate::Progress(JobProgress::Running { fraction: Some(0.5), message: None, partial: None }));
        jobs.absorb_reports(&mut late);
        assert!(jobs.live.is_empty());
        jobs.end(JobId(7), JobState::Cancelled);
        assert_eq!(jobs.ended.len(), 1, "a second end is ignored");
        assert_eq!(jobs.ended[0].state, JobState::Done);
    }

    #[test]
    fn streamed_text_is_shown_once_reset_on_retry_and_dropped_when_done() {
        let running = || JobState::Running { attempt: 1, waiting: false, position: None, fraction: None, message: None, reconnecting: false };
        let mut jobs = RunJobs::default();
        jobs.live.insert(JobId(1), view(running()));
        let mut reports = Reports::default();
        reports.note(JobId(1), 1, &RunUpdate::Text("Hel".into()));
        reports.note(JobId(1), 1, &RunUpdate::Text("lo".into()));
        // The host absorbs the same reports before and after the events.
        jobs.absorb_reports(&mut reports);
        jobs.absorb_reports(&mut reports);
        assert_eq!(jobs.live[&JobId(1)].partial.as_deref().map(String::as_str), Some("Hello"));
        assert!(jobs.live[&JobId(1)].sent);
        jobs.retrying(JobId(1), 2, "timeout");
        assert_eq!(jobs.live[&JobId(1)].partial, None, "the next attempt answers afresh");
        jobs.started(JobId(1), 2);
        reports.note(JobId(1), 2, &RunUpdate::Text("x".repeat(nodecraft_providers::MAX_STREAMED_TEXT + 10)));
        jobs.absorb_reports(&mut reports);
        assert_eq!(jobs.live[&JobId(1)].partial.as_ref().map(|t| t.len()), Some(nodecraft_providers::MAX_STREAMED_TEXT), "capped");
        jobs.end(JobId(1), JobState::Cancelled);
        assert!(jobs.ended[0].partial.is_some(), "a cancelled job keeps what streamed");
        jobs.live.insert(JobId(2), view(running()));
        reports.note(JobId(2), 1, &RunUpdate::Text("done".into()));
        jobs.absorb_reports(&mut reports);
        jobs.end(JobId(2), JobState::Done);
        assert_eq!(jobs.ended[1].partial, None, "a finished one shows its recorded answer");
    }

    #[test]
    fn a_retry_in_the_same_pump_as_the_next_attempts_text_keeps_that_text() {
        let running = |attempt| JobState::Running { attempt, waiting: false, position: None, fraction: None, message: None, reconnecting: false };
        let mut jobs = RunJobs::default();
        jobs.live.insert(JobId(1), view(running(1)));
        let mut reports = Reports::default();
        // One snapshot: attempt 1's text, then (in the events) Retrying and Started(2), and
        // attempt 2's first piece, and a late piece of attempt 1.
        reports.note(JobId(1), 1, &RunUpdate::Text("old".into()));
        reports.note(JobId(1), 2, &RunUpdate::Text("Hel".into()));
        reports.note(JobId(1), 1, &RunUpdate::Text("late".into()));
        jobs.absorb_reports(&mut reports);
        jobs.retrying(JobId(1), 2, "timeout");
        jobs.started(JobId(1), 2);
        jobs.absorb_reports(&mut reports);
        reports.note(JobId(1), 2, &RunUpdate::Text("lo".into()));
        jobs.absorb_reports(&mut reports);
        assert_eq!(jobs.live[&JobId(1)].partial.as_deref().map(String::as_str), Some("Hello"));
        // A late piece of the earlier attempt in a later pump is dropped too.
        reports.note(JobId(1), 1, &RunUpdate::Text("late".into()));
        jobs.absorb_reports(&mut reports);
        assert_eq!(jobs.live[&JobId(1)].partial.as_deref().map(String::as_str), Some("Hello"));
    }

    fn mp3(len: usize) -> Arc<[u8]> {
        // An MPEG audio frame header, then filler: enough to sniff as MP3.
        let mut bytes = vec![0xFF, 0xFB, 0x90, 0x64];
        bytes.resize(len.max(4), 0);
        bytes.into()
    }

    fn png(len: usize) -> Arc<[u8]> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(len, 0);
        bytes.into()
    }

    fn preview_update(bytes: Arc<[u8]>, mime: &str) -> RunUpdate {
        RunUpdate::Progress(JobProgress::Running { fraction: None, message: None, partial: Some(Output::Bytes { mime: mime.into(), bytes }) })
    }

    #[test]
    fn only_a_bounded_sound_or_picture_makes_a_preview_and_its_mime_is_sniffed() {
        let sound = mp3(4096);
        let preview = Preview::of(&preview_update(Arc::clone(&sound), "image/png")).unwrap();
        assert_eq!(preview.mime, "audio/mpeg", "the bytes decide, not the claim");
        assert_eq!(preview.hash, Blake3::from_bytes(*blake3::hash(&sound).as_bytes()));
        assert_eq!(Preview::of(&preview_update(png(64), "audio/mpeg")).unwrap().mime, "image/png");
        assert!(Preview::of(&preview_update(png(MAX_PICTURE_BYTES + 1), "image/png")).is_none(), "a picture is held to less than a sound");
        assert!(Preview::of(&preview_update(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".as_slice().into(), "image/svg+xml")).is_none());
        assert!(Preview::of(&preview_update(b"GIF89a\x01\0\x01\0\0\0\0".as_slice().into(), "image/gif")).is_none());
        assert!(Preview::of(&preview_update(Arc::from(Vec::new()), "audio/mpeg")).is_none());
        assert!(Preview::of(&preview_update(mp3(MAX_PREVIEW_BYTES + 1), "audio/mpeg")).is_none(), "capped");
        assert!(Preview::of(&RunUpdate::Text("hello".into())).is_none());
        let text = RunUpdate::Progress(JobProgress::Running { fraction: None, message: None, partial: Some(Output::Text("hi".into())) });
        assert!(Preview::of(&text).is_none());
    }

    #[test]
    fn a_picture_is_the_running_attempts_and_goes_when_it_ends_or_tries_again() {
        let running = |attempt| JobState::Running { attempt, waiting: false, position: None, fraction: None, message: None, reconnecting: false };
        let mut jobs = RunJobs::default();
        let mut reports = Reports::default();
        let note =
            |reports: &mut Reports, job, attempt, len| reports.note_preview(JobId(job), attempt, Preview::of(&preview_update(png(len), "image/png")).unwrap());
        for job in [1, 2] {
            jobs.live.insert(JobId(job), view(running(1)));
        }
        note(&mut reports, 1, 1, 100);
        note(&mut reports, 1, 1, 200);
        jobs.absorb_reports(&mut reports);
        let shown = jobs.live[&JobId(1)].picture.clone().unwrap();
        assert_eq!((shown.bytes.len(), shown.mime), (200, "image/png"), "the newest");
        assert!(format!("{shown:?}").len() < 400, "says how much, never every byte");
        assert_eq!((&jobs.live[&JobId(1)].preview, &jobs.live[&JobId(2)].picture), (&None, &None), "a picture is no sound, and only its own job's");
        jobs.absorb_reports(&mut reports);
        assert!(jobs.live[&JobId(1)].picture.is_some(), "it stays until a newer one comes");
        jobs.retrying(JobId(1), 2, "timeout");
        assert_eq!(jobs.live[&JobId(1)].picture, None, "a retry starts afresh");
        jobs.started(JobId(1), 2);
        note(&mut reports, 1, 1, 300);
        jobs.absorb_reports(&mut reports);
        assert_eq!(jobs.live[&JobId(1)].picture, None, "a late one of attempt 1 is dropped");
        note(&mut reports, 1, 2, 400);
        jobs.absorb_reports(&mut reports);
        assert!(jobs.live[&JobId(1)].picture.is_some());
        jobs.end(JobId(1), JobState::Done);
        assert_eq!(jobs.ended[0].picture, None, "an ended job holds no picture");
    }

    #[test]
    fn only_the_latest_preview_of_the_running_attempt_is_shown_and_none_after_the_end() {
        let running = |attempt| JobState::Running { attempt, waiting: false, position: None, fraction: None, message: None, reconnecting: false };
        let mut jobs = RunJobs::default();
        jobs.live.insert(JobId(1), view(running(1)));
        let mut reports = Reports::default();
        let note = |reports: &mut Reports, attempt, len| reports.note_preview(JobId(1), attempt, Preview::of(&preview_update(mp3(len), "audio/mpeg")).unwrap());
        note(&mut reports, 1, 100);
        note(&mut reports, 1, 200);
        jobs.absorb_reports(&mut reports);
        let shown = jobs.live[&JobId(1)].preview.clone().unwrap();
        let key = JobKey { run: 1, job: JobId(1) };
        assert_eq!((shown.bytes.len(), shown.take, shown.mime), (200, Take { job: key, attempt: 1 }, "audio/mpeg"));
        let debug = format!("{shown:?}");
        assert!(debug.contains("bytes: 200") && debug.len() < 400, "says how much, never every byte: {debug}");
        assert!(jobs.live[&JobId(1)].sent);
        // A retry drops it; the next attempt's preview may come in the same pump, before its start.
        note(&mut reports, 2, 300);
        jobs.retrying(JobId(1), 2, "timeout");
        jobs.absorb_reports(&mut reports);
        assert_eq!(jobs.live[&JobId(1)].preview, None, "the next attempt starts afresh");
        jobs.started(JobId(1), 2);
        note(&mut reports, 1, 400);
        jobs.absorb_reports(&mut reports);
        let shown = jobs.live[&JobId(1)].preview.clone().unwrap();
        assert_eq!(shown.bytes.len(), 300, "a late one of attempt 1 is dropped");
        assert_eq!(shown.take, Take { job: key, attempt: 2 }, "the retry is another take: its sound starts afresh");
        note(&mut reports, 2, 500);
        let result = AssetRef { hash: Blake3::from_bytes([9; 32]), mime: "audio/mpeg".parse().unwrap(), meta: Default::default() };
        let text = ("text".to_owned(), Value::Text("words".into()));
        jobs.made(JobId(1), &[text, ("audio".into(), Value::List(vec![Value::Media(result.clone())]))]);
        jobs.end(JobId(1), JobState::Done);
        jobs.absorb_reports(&mut reports);
        assert_eq!(jobs.ended[0].preview, None, "an ended job holds no sound");
        assert_eq!(jobs.ended[0].made, Some(Made { attempt: 2, assets: vec![result.hash] }), "it made its result, in its second take");
        jobs.live.insert(JobId(2), view(running(1)));
        reports.note_preview(JobId(2), 1, Preview::of(&preview_update(mp3(10), "audio/mpeg")).unwrap());
        jobs.absorb_reports(&mut reports);
        jobs.made(JobId(2), &[("audio".into(), Value::Media(result))]);
        jobs.end(JobId(2), JobState::Cancelled);
        assert_eq!(jobs.ended[1].preview, None, "nor a cancelled one");
        assert_eq!(jobs.ended[1].made, None, "which made nothing");
    }
}
