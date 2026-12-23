//! The machinery queue-style providers share: submit, poll until done, cancel, and download
//! outputs with size caps, type checks and content hashes.

use std::fmt;

use futures::FutureExt;

use crate::http::{Http, HttpRequest};
use crate::provider::{BoxFuture, CancelSignal, Clock, Completed, JobProgress, Provider, ProviderJob, StagedSubmit, Stager, Submission};
use crate::{ErrorKind, JobHandle, ProviderError};
use std::sync::Arc;

/// How long a job may run before it counts as expired.
pub const DEFAULT_JOB_DEADLINE_MS: u64 = 60 * 60 * 1000;
/// How long a job may wait in the provider's queue before it counts as expired.
pub const DEFAULT_QUEUE_DEADLINE_MS: u64 = 6 * 60 * 60 * 1000;
/// How long asking the provider to cancel may take before we stop waiting for it, and how long a job
/// it agreed to stop may take to end before the job counts as still running.
const CANCEL_TIMEOUT_MS: u64 = 15_000;

/// Limits for [`run_to_completion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunLimits {
    /// Give up (as `ErrorKind::Expired`) this much real time after the provider first reported
    /// the job running. A provider may set its own ([`Provider::job_deadline_ms`]).
    pub deadline_ms: u64,
    /// Give up this much real time after polling began on a job that never got to run. A
    /// provider that never says a job is running is held to this one, or to `deadline_ms` when
    /// that is longer.
    pub queue_deadline_ms: u64,
    /// Cap on the poll interval the provider may ask for.
    pub max_poll_interval_ms: u64,
    /// Consecutive transient poll failures tolerated (each retried after backoff). Failures that
    /// say nothing about the job don't count while `outlast_outages` is set.
    pub max_poll_errors: u32,
    /// Keep polling an accepted job through lost connections, timeouts, rate limits and an
    /// overloaded provider, however many in a row, until the deadline: the provider works on (and
    /// bills) it whether or not we are online, and asking again sends nothing. For a provider
    /// without a deadline, until nothing was heard of the job for `deadline_ms`.
    /// Off by default: a host that follows paid jobs turns it on.
    /// Once a cancel was refused it no longer applies.
    pub outlast_outages: bool,
    /// Ask providers that answer in text to stream it, reported as [`RunUpdate::Text`] (#504).
    /// Off by default: only a host that shows the answer as it arrives needs it.
    pub stream_text: bool,
    /// Ask providers that can to report a preview of a result while it arrives, as
    /// [`JobProgress::Running`] with `partial` (#671): the speech audio received so far, say.
    /// Off by default: each preview is a copy of what arrived, so only a host that shows them
    /// needs it.
    pub stream_previews: bool,
    /// The run that sends the job was quoted as costing money, at a known price or not. Off by
    /// default: an adapter that finds a job would spend money the quote didn't mention refuses it.
    pub charged: bool,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            deadline_ms: DEFAULT_JOB_DEADLINE_MS,
            queue_deadline_ms: DEFAULT_QUEUE_DEADLINE_MS,
            max_poll_interval_ms: 30_000,
            max_poll_errors: 5,
            outlast_outages: false,
            stream_text: false,
            stream_previews: false,
            charged: false,
        }
    }
}

/// What [`run_to_completion`] reports while it waits.
#[derive(Debug, Clone, PartialEq)]
pub enum RunUpdate {
    /// The job is with the provider: persist the handle, so a restart or retry resumes it.
    Submitted(JobHandle),
    Progress(JobProgress),
    /// A poll failed and will be retried (shown as "connection lost, retrying").
    PollRetry(ProviderError),
    /// The job was cancelled, but the provider refused to stop it or didn't answer (the reason). It may
    /// still run and be billed, so it is followed to the end like any other job.
    CancelRefused(String),
    /// The provider took the cancel, but the job hasn't ended yet, or its state can't be read (the
    /// reason): some stop only between two steps. It is followed like one whose cancel was refused.
    Stopping(String),
    /// The submit was answered with blocked content and no job, and nothing proves the provider
    /// refused it first: a filter may have withheld what the model already made, so it may be billed.
    Withheld,
    /// The next piece of a text answer as it streams (with [`RunLimits::stream_text`]), at most
    /// [`crate::MAX_TEXT_DELTA`] bytes, and [`crate::MAX_STREAMED_TEXT`] over the whole submit.
    /// The pieces are for showing; the whole answer still arrives as the result.
    Text(String),
    /// The job succeeded, but its result needs a word: [`Completed::notice`].
    Note(String),
}

/// A failed run. When `handle` is set the job reached the provider (and may be billed, or still
/// running): a retry must [`resume`] that handle rather than submit again, or it pays twice.
#[derive(Debug, Clone, PartialEq)]
pub struct RunFailure {
    pub error: ProviderError,
    pub handle: Option<JobHandle>,
    /// The provider itself reported the job as failed: it is over, and resuming it would only
    /// read the same failure again, so a retry must submit afresh.
    pub finished: bool,
    /// The submit was interrupted with no handle back (cancelled midway, timed out, cut off, a
    /// server error, a garbled reply, or one saying the job ran): the provider may have accepted,
    /// and billed, the job anyway. Never set for a run cancelled before its submit, or proven whole-submit nonacceptance.
    /// `false` alone does not mean unbilled: a returned `handle` independently proves acceptance
    /// and possible billing, even when submission itself is no longer uncertain.
    pub uncertain: bool,
    /// The job ended without a result after its provider was asked to stop it (cancelled, or past the
    /// deadline): there is nothing left to fetch.
    pub stopped: bool,
    /// The provider answered the last time it was asked, so its answer is about the job or the
    /// account. False when it couldn't be reached or put the request off (a rate limit, an
    /// overload), which says nothing about either.
    pub answered: bool,
    /// Sent again under its key, the job could run and be billed once more
    /// ([`Provider::may_bill_again`]): saying otherwise would be a promise nobody keeps. Also set
    /// when this attempt cost nothing, for what an earlier one under the same key may have.
    pub bills_again: bool,
}

impl RunFailure {
    fn before_submit(error: ProviderError) -> Self {
        Self { error, handle: None, finished: false, uncertain: false, stopped: false, answered: false, bills_again: false }
    }

    fn submit_failed(error: ProviderError, proven: bool, bills_again: bool) -> Self {
        // Stopped here meanwhile, it has no answer at all.
        let answered = !says_nothing(&error) && error.kind != ErrorKind::Cancelled;
        Self { error, handle: None, finished: false, uncertain: !proven, stopped: false, answered, bills_again }
    }

    /// The handle of a job the provider may still finish, or has finished: following it later
    /// fetches the result without paying again. `None` once the provider said the job failed, that
    /// it stopped it, or that there is no such job.
    pub fn unfinished(&self) -> Option<&JobHandle> {
        self.handle.as_ref().filter(|_| !self.finished && !self.stopped && self.error.kind != ErrorKind::NotFound)
    }

    /// Diagnostic transience only. A caller must also check uncertainty, any resumable handle,
    /// and the provider's ambiguous-submit retry policy before authorizing another submit.
    pub fn is_transient(&self) -> bool {
        self.error.is_transient()
    }
}

impl fmt::Display for RunFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for RunFailure {}

/// Submits `job` and, for queue-style providers, polls until it finishes, fails, is cancelled or
/// runs past the deadline. Cancellation interrupts waiting and polling alike; the provider is then
/// asked to stop (time-limited), and then what became of the job. One that finished first, or all the
/// same, is paid for: its result is returned as usual. While it may still run and be billed, it is
/// reported ([`RunUpdate::CancelRefused`], [`RunUpdate::Stopping`]) and polled to its end.
pub async fn run_to_completion(
    provider: &dyn Provider,
    job: &ProviderJob,
    cancel: &dyn CancelSignal,
    clock: &dyn Clock,
    limits: RunLimits,
    on_update: impl FnMut(RunUpdate),
) -> Result<Completed, RunFailure> {
    send(provider, Sending::Fresh(job, None), cancel, clock, limits, on_update).await
}

/// [`run_to_completion`], saving through `stager` the paid request an adapter stages before it
/// sends it (#664), so a restart can [`replay`] it.
pub async fn run_to_completion_staged(
    provider: &dyn Provider,
    job: &ProviderJob,
    stager: Option<Arc<Stager>>,
    cancel: &dyn CancelSignal,
    clock: &dyn Clock,
    limits: RunLimits,
    on_update: impl FnMut(RunUpdate),
) -> Result<Completed, RunFailure> {
    send(provider, Sending::Fresh(job, stager), cancel, clock, limits, on_update).await
}

/// Sends again a request staged before a restart ([`Provider::replay`]) and follows it to the
/// end like [`run_to_completion`].
pub async fn replay(
    provider: &dyn Provider,
    job: &ProviderJob,
    staged: &StagedSubmit,
    cancel: &dyn CancelSignal,
    clock: &dyn Clock,
    limits: RunLimits,
    on_update: impl FnMut(RunUpdate),
) -> Result<Completed, RunFailure> {
    send(provider, Sending::Replay(job, staged), cancel, clock, limits, on_update).await
}

/// What [`send`] sends: a job afresh, or a request staged before a restart.
enum Sending<'a> {
    Fresh(&'a ProviderJob, Option<Arc<Stager>>),
    Replay(&'a ProviderJob, &'a StagedSubmit),
}

async fn send(
    provider: &dyn Provider,
    sending: Sending<'_>,
    cancel: &dyn CancelSignal,
    clock: &dyn Clock,
    limits: RunLimits,
    mut on_update: impl FnMut(RunUpdate),
) -> Result<Completed, RunFailure> {
    if cancel.is_cancelled() {
        return Err(RunFailure::before_submit(ProviderError::new(ErrorKind::Cancelled, "cancelled before it started")));
    }
    let context = if limits.stream_text { crate::SubmitContext::streaming_text() } else { crate::SubmitContext::new() };
    let context = context.with_previews(limits.stream_previews).with_poll_deadline(limits.deadline_ms).with_charge(limits.charged);
    let (context, job, staged) = match sending {
        Sending::Fresh(job, stager) => (context.with_stager(stager), job, None),
        Sending::Replay(job, staged) => (context, job, Some(staged)),
    };
    let submitted = {
        let mut submit = match staged {
            Some(staged) => provider.replay(job, staged, &context),
            None => provider.submit_with_delivery(job, &context),
        };
        let on_update = &mut on_update;
        // Each time the submit makes progress, report the text it streamed meanwhile.
        let streamed = futures::future::poll_fn(|cx| {
            let polled = submit.as_mut().poll(cx);
            report_streamed(&context, on_update);
            polled
        });
        race(streamed, cancel).await
    };
    // What streamed just before a cancel won the race.
    report_streamed(&context, &mut on_update);
    let handle = match submitted {
        // Cancelled while submitting: we can't know whether the provider accepted it.
        None => return Err(RunFailure::submit_failed(ProviderError::new(ErrorKind::Cancelled, "cancelled while submitting"), false, context.bills_again())),
        Some(Err(e)) => {
            let bills_again = context.bills_again();
            let proven = context.finish_error().is_some();
            if e.kind == ErrorKind::BlockedContent && !proven {
                on_update(RunUpdate::Withheld);
            }
            return Err(RunFailure::submit_failed(e, proven, bills_again));
        }
        Some(Ok(Submission::Finished(done))) => {
            return Ok(finished(done, &mut on_update));
        }
        Some(Ok(Submission::Queued(handle))) => handle,
    };
    on_update(RunUpdate::Submitted(handle.clone()));
    resume(provider, &handle, cancel, clock, limits, on_update).await
}

/// Reports the text and the latest preview a submit streamed since the last call.
fn report_streamed(context: &crate::SubmitContext, on_update: &mut impl FnMut(RunUpdate)) {
    for piece in context.take_text() {
        on_update(RunUpdate::Text(piece));
    }
    if let Some(partial) = context.take_preview() {
        on_update(RunUpdate::Progress(JobProgress::Running { fraction: None, message: None, partial: Some(partial) }));
    }
}

/// Polls an already submitted job to the end (after a restart, or a retry of a failed run that
/// carries a handle). See [`run_to_completion`].
pub async fn resume(
    provider: &dyn Provider,
    handle: &JobHandle,
    cancel: &dyn CancelSignal,
    clock: &dyn Clock,
    limits: RunLimits,
    mut on_update: impl FnMut(RunUpdate),
) -> Result<Completed, RunFailure> {
    let bills_again = provider.may_bill_again(handle);
    let fail = |error: ProviderError, answered: bool| RunFailure {
        error,
        handle: Some(handle.clone()),
        finished: false,
        uncertain: false,
        stopped: false,
        answered,
        bills_again,
    };
    let started = clock.now_ms();
    let running_limit = provider.job_deadline_ms(limits.deadline_ms);
    // When the provider first said the job runs: time in its queue isn't time the job took.
    let mut running_since: Option<u64> = None;
    let mut poll_errors: u32 = 0;
    // It was cancelled and is still followed; whether the provider agreed to stop it.
    let mut asked = false;
    let mut agreed = false;
    let cancelled = |answered: bool| RunFailure { stopped: true, ..fail(ProviderError::new(ErrorKind::Cancelled, "cancelled"), answered) };
    let mut answered = false;
    // When the provider last said something about the job.
    let mut heard = started;
    let max_interval = limits.max_poll_interval_ms.max(1);
    let mut interval = provider.poll_interval_ms(&JobProgress::Queued { position: None }).clamp(1, max_interval);
    loop {
        let now = clock.now_ms();
        let left = match (running_limit, running_since) {
            (None, _) => u64::MAX,
            (Some(limit), Some(since)) => limit.saturating_sub(now.saturating_sub(since)),
            (Some(limit), None) => limits.queue_deadline_ms.max(limit).saturating_sub(now.saturating_sub(started)),
        };
        if left == 0 {
            let what = if running_since.is_some() { "no result after running for" } else { "it hadn't started after" };
            let seconds = now.saturating_sub(running_since.unwrap_or(started)) / 1000;
            let expired = |note: &str| fail(ProviderError::new(ErrorKind::Expired, format!("{what} {seconds} s{note}")), answered);
            return match stop(provider, handle, clock, max_interval).await {
                Stop::Ended => Err(RunFailure { stopped: true, ..expired("") }),
                Stop::Finished(done) => Ok(finished(done, &mut on_update)),
                Stop::Open { why, .. } => Err(expired(&format!("; {why}"))),
            };
        }
        // Wait for the next poll, then poll; cancellation interrupts either.
        let wait = interval.min(left).max(1);
        let next = async {
            clock.sleep(wait).await;
            provider.poll(handle).await
        };
        // Once the provider was asked to stop it, the cancel has done all it can.
        let polled = if asked { Some(next.await) } else { race(next, cancel).await };
        let Some(polled) = polled else {
            match stop(provider, handle, clock, max_interval).await {
                Stop::Ended => return Err(cancelled(answered)),
                Stop::Finished(done) => return Ok(finished(done, &mut on_update)),
                // It may still run and be billed: keep polling, so a result it is billed for arrives.
                Stop::Open { why, agreed: took } => {
                    (asked, agreed) = (true, took);
                    on_update(if took { RunUpdate::Stopping(why) } else { RunUpdate::CancelRefused(why) });
                }
            }
            continue;
        };
        match polled {
            Ok(JobProgress::Done(done)) => return Ok(finished(done, &mut on_update)),
            // It took the provider a while to stop it.
            Ok(JobProgress::Failed(_)) if agreed => return Err(cancelled(true)),
            Err(e) if agreed && e.kind == ErrorKind::NotFound => return Err(cancelled(true)),
            Ok(JobProgress::Failed(e)) => return Err(RunFailure { finished: true, ..fail(e, true) }),
            Ok(progress) => {
                answered = true;
                poll_errors = 0;
                heard = clock.now_ms();
                if matches!(progress, JobProgress::Running { .. }) && running_since.is_none() {
                    running_since = Some(clock.now_ms());
                }
                interval = provider.poll_interval_ms(&progress).clamp(1, max_interval);
                on_update(RunUpdate::Progress(progress));
            }
            // Offline, or a provider that puts every request off, says nothing about the job: wait
            // it out.
            Err(e)
                if e.is_transient()
                    && (poll_errors < limits.max_poll_errors
                        || limits.outlast_outages
                            && !asked
                            && says_nothing(&e)
                            // A job without a deadline would be asked about for ever.
                            && (running_limit.is_some() || clock.now_ms().saturating_sub(heard) < limits.deadline_ms)) =>
            {
                answered = !says_nothing(&e);
                poll_errors = poll_errors.saturating_add(1);
                let backoff = e.retry_after_ms.unwrap_or(1000u64.saturating_mul(1 << poll_errors.min(5)));
                interval = backoff.clamp(1, max_interval);
                on_update(RunUpdate::PollRetry(e));
            }
            Err(e) => {
                let answered = !says_nothing(&e);
                return Err(fail(e, answered));
            }
        }
    }
}

/// Whether a request failed for a reason that says nothing about the job it was about: the provider
/// couldn't be reached, or it put the request off (too many requests, an overload).
fn says_nothing(error: &ProviderError) -> bool {
    matches!(error.kind, ErrorKind::Network | ErrorKind::Timeout | ErrorKind::RateLimited | ErrorKind::Busy)
}

/// Runs `work` unless `cancel` fires first (`None`).
async fn race<T>(work: impl std::future::Future<Output = T>, cancel: &dyn CancelSignal) -> Option<T> {
    if cancel.is_cancelled() {
        return None;
    }
    let mut work = std::pin::pin!(work.fuse());
    let mut stop = cancel.cancelled().fuse();
    futures::select! {
        out = work => Some(out),
        () = stop => None,
    }
}

/// What came of asking a provider to stop a job.
enum Stop {
    /// It ended without a result.
    Ended,
    /// It had finished, or finished all the same: its result is paid for.
    Finished(Completed),
    /// It may still run and be billed, and why; whether the provider agreed to stop it.
    Open { why: String, agreed: bool },
}

/// Asks the provider to stop the job, and then what became of it. That a provider took a cancel says
/// nothing about the job: it may have finished just before, or finish all the same, and either is
/// billed. So the job's own state decides, for every provider, and a result is never dropped on the
/// strength of a cancel. Waits at most [`CANCEL_TIMEOUT_MS`] for the answer, and again for the end.
async fn stop(provider: &dyn Provider, handle: &JobHandle, clock: &dyn Clock, max_interval: u64) -> Stop {
    let asked = {
        let mut cancel = provider.cancel(handle).fuse();
        let mut timeout: futures::future::Fuse<BoxFuture<'static, ()>> = clock.sleep(CANCEL_TIMEOUT_MS).fuse();
        // Biased: an answer that is ready counts, even if the timeout is ready too.
        futures::select_biased! {
            r = cancel => Some(r),
            () = timeout => None,
        }
    };
    let open = |why: String, agreed: bool| Stop::Open { why: format!("{why}, so it may still run and be billed"), agreed };
    match asked {
        Some(Ok(())) => {}
        Some(Err(e)) => return open(format!("the provider could not be asked to stop the job ({e})"), false),
        None => return open("the provider didn't confirm stopping the job".into(), false),
    }
    let mut left = CANCEL_TIMEOUT_MS;
    loop {
        let polled = clock.now_ms();
        let wait = match provider.poll(handle).await {
            Ok(JobProgress::Done(done)) => return Stop::Finished(done),
            Ok(JobProgress::Failed(_)) => return Stop::Ended,
            Err(e) if e.kind == ErrorKind::NotFound => return Stop::Ended,
            Err(e) => return open(format!("the provider was asked to stop the job, but didn't say whether it ended ({e})"), true),
            Ok(_) if left == 0 => return open("the provider was asked to stop the job, but it hasn't ended".into(), true),
            Ok(progress) => provider.poll_interval_ms(&progress).clamp(1, max_interval).min(left),
        };
        clock.sleep(wait).await;
        left = left.saturating_sub(clock.now_ms().saturating_sub(polled).max(wait));
    }
}

/// `done`, with what it has to say reported.
fn finished(done: Completed, on_update: &mut impl FnMut(RunUpdate)) -> Completed {
    if let Some(notice) = &done.notice {
        on_update(RunUpdate::Note(notice.clone()));
    }
    done
}

/// A downloaded output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    /// The MIME type sniffed from the bytes (the provider's claim is not trusted).
    pub mime: &'static str,
    /// BLAKE3 of the bytes: the asset store's key.
    pub hash: nodecraft_media::ContentHash,
    pub bytes: Vec<u8>,
}

/// Downloads a file output, capped at `max_bytes`, and checks it: the length matches what the
/// server announced, and it is media of the `expected` kind (an HTML error page served with 200
/// is refused rather than stored as an "image"). The result carries its content hash.
pub async fn fetch_output(http: &dyn Http, url: &str, expected: Option<nodecraft_media::MediaKind>, max_bytes: usize) -> Result<Downloaded, ProviderError> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(ProviderError::new(ErrorKind::Malformed, "the output link is not an http(s) URL"));
    }
    let response = http.send(HttpRequest::get(url).max_response_bytes(max_bytes).timeout_ms(10 * 60 * 1000)).await?.error_for_status()?;
    // A compressed body is decoded (by the browser's fetch) while Content-Length stays compressed.
    if response.header("content-encoding").is_none()
        && let Some(announced) = response.header("content-length").and_then(|v| v.trim().parse::<usize>().ok())
        && announced != response.body.len()
    {
        return Err(ProviderError::new(ErrorKind::Network, format!("the download was cut short ({} of {announced} bytes)", response.body.len())));
    }
    check_media(&response.body, expected)
}

/// Checks inline output bytes the same way as downloads ([`Output::Bytes`] mime types are the
/// provider's claim and are not trusted either).
pub fn check_media(bytes: &[u8], expected: Option<nodecraft_media::MediaKind>) -> Result<Downloaded, ProviderError> {
    let sniffed = nodecraft_media::sniff(bytes)
        .ok_or_else(|| ProviderError::new(ErrorKind::Malformed, format!("the output is not a known media type: {}", crate::error::excerpt(bytes))))?;
    if let Some(kind) = expected
        && sniffed.kind != kind
    {
        return Err(ProviderError::new(ErrorKind::Malformed, format!("expected {kind:?} but the output is {}", sniffed.mime)));
    }
    Ok(Downloaded { mime: sniffed.mime, hash: nodecraft_media::ContentHash::of(bytes), bytes: bytes.to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Output;
    use crate::http::HttpResponse;
    use futures::executor::block_on;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    /// A provider whose poll results follow a script; each poll takes `poll_ms` of clock time.
    struct Scripted {
        polls: Mutex<Vec<Result<JobProgress, ProviderError>>>,
        cancelled: AtomicBool,
        cancel_result: Result<(), ProviderError>,
        submits: AtomicU64,
        clock: std::sync::Arc<Clocked>,
        poll_ms: u64,
        sync: bool,
    }

    impl Scripted {
        fn new(mut polls: Vec<Result<JobProgress, ProviderError>>) -> Self {
            polls.reverse();
            Self {
                polls: Mutex::new(polls),
                cancelled: AtomicBool::new(false),
                cancel_result: Ok(()),
                submits: AtomicU64::new(0),
                clock: std::sync::Arc::new(Clocked::default()),
                poll_ms: 0,
                sync: false,
            }
        }
    }

    impl Provider for Scripted {
        fn id(&self) -> &str {
            "scripted"
        }
        fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
            self.submits.fetch_add(1, Ordering::SeqCst);
            let id = job.idempotency_key.clone();
            let sync = self.sync;
            Box::pin(async move {
                if sync {
                    Ok(Submission::Finished(Completed::new(vec![Output::Text("now".into())])))
                } else {
                    Ok(Submission::Queued(JobHandle { remote_id: id, data: serde_json::Value::Null }))
                }
            })
        }
        fn poll<'a>(&'a self, _h: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
            self.clock.0.fetch_add(self.poll_ms, Ordering::SeqCst);
            // Past its script, a job it agreed to stop has ended.
            let stopped = self.cancelled.load(Ordering::SeqCst) && self.cancel_result.is_ok();
            let after = if stopped { JobProgress::Failed(ProviderError::new(ErrorKind::Cancelled, "stopped")) } else { JobProgress::Queued { position: None } };
            let next = self.polls.lock().unwrap().pop().unwrap_or(Ok(after));
            Box::pin(async move { next })
        }
        fn cancel<'a>(&'a self, _h: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
            self.cancelled.store(true, Ordering::SeqCst);
            let r = self.cancel_result.clone();
            Box::pin(async move { r })
        }
    }

    /// A cancel signal; `cancelled()` really resolves once `fire` is called.
    #[derive(Default)]
    struct Flag(AtomicBool);
    impl CancelSignal for Flag {
        fn is_cancelled(&self) -> bool {
            self.0.load(Ordering::SeqCst)
        }
        fn cancelled(&self) -> BoxFuture<'_, ()> {
            Box::pin(futures::future::poll_fn(move |cx| {
                if self.0.load(Ordering::SeqCst) {
                    std::task::Poll::Ready(())
                } else {
                    cx.waker().wake_by_ref();
                    std::task::Poll::Pending
                }
            }))
        }
    }

    /// Virtual time: `sleep` advances it.
    #[derive(Default)]
    struct Clocked(AtomicU64);
    impl Clock for Clocked {
        fn sleep(&self, ms: u64) -> BoxFuture<'static, ()> {
            self.0.fetch_add(ms, Ordering::SeqCst);
            Box::pin(async {})
        }
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl Clock for std::sync::Arc<Clocked> {
        fn sleep(&self, ms: u64) -> BoxFuture<'static, ()> {
            (**self).sleep(ms)
        }
        fn now_ms(&self) -> u64 {
            (**self).now_ms()
        }
    }

    fn job() -> ProviderJob {
        ProviderJob { model: "m".into(), params: Default::default(), inputs: vec![], idempotency_key: "k1".into() }
    }

    fn running(f: f32) -> Result<JobProgress, ProviderError> {
        Ok(JobProgress::Running { fraction: Some(f), message: None, partial: None })
    }

    fn run(p: &Scripted, flag: &Flag, limits: RunLimits, updates: &mut Vec<RunUpdate>) -> Result<Completed, RunFailure> {
        block_on(run_to_completion(p, &job(), flag, &p.clock, limits, |u| updates.push(u)))
    }

    #[test]
    fn polls_until_done_and_reports_progress() {
        let p = Scripted::new(vec![
            Ok(JobProgress::Queued { position: Some(2) }),
            running(0.5),
            Ok(JobProgress::Done(Completed::new(vec![Output::Text("hi".into())]))),
        ]);
        let mut updates = Vec::new();
        let out = run(&p, &Flag::default(), RunLimits::default(), &mut updates).unwrap();
        assert_eq!(out.outputs, vec![Output::Text("hi".into())]);
        assert!(matches!(&updates[0], RunUpdate::Submitted(h) if h.remote_id == "k1"), "the idempotency key reaches the provider");
        assert_eq!(updates.len(), 3);
    }

    #[test]
    fn synchronous_providers_finish_at_submit() {
        let p = Scripted { sync: true, ..Scripted::new(vec![]) };
        let mut updates = Vec::new();
        assert_eq!(run(&p, &Flag::default(), RunLimits::default(), &mut updates).unwrap().outputs, vec![Output::Text("now".into())]);
        assert!(updates.is_empty());
    }

    #[test]
    fn transient_poll_errors_are_retried_with_retry_after_then_give_up_with_the_handle() {
        let mut limited = ProviderError::new(ErrorKind::RateLimited, "slow down");
        limited.retry_after_ms = Some(7_000);
        let p = Scripted::new(vec![Err(limited), Ok(JobProgress::Done(Completed::default()))]);
        let mut updates = Vec::new();
        assert!(run(&p, &Flag::default(), RunLimits::default(), &mut updates).is_ok());
        assert!(matches!(updates.get(1), Some(RunUpdate::PollRetry(_))));
        assert!(p.clock.now_ms() >= 7_000, "Retry-After was honoured");

        let net = || Err(ProviderError::new(ErrorKind::Network, "reset"));
        let p = Scripted::new((0..10).map(|_| net()).collect());
        let f = run(&p, &Flag::default(), RunLimits::default(), &mut Vec::new()).unwrap_err();
        assert_eq!(f.error.kind, ErrorKind::Network);
        assert_eq!(f.unfinished().map(|h| h.remote_id.as_str()), Some("k1"), "a retry must resume this job, not submit again");
        assert_eq!(p.submits.load(Ordering::SeqCst), 1, "polling never resubmits");

        let p = Scripted::new(vec![Err(ProviderError::new(ErrorKind::BlockedContent, "nope"))]);
        assert_eq!(run(&p, &Flag::default(), RunLimits::default(), &mut Vec::new()).unwrap_err().error.kind, ErrorKind::BlockedContent);
    }

    #[test]
    fn an_accepted_job_is_followed_through_an_outage_until_its_deadline() {
        let net = || Err(ProviderError::new(ErrorKind::Network, "offline"));
        let mut polls: Vec<_> = (0..20).map(|_| net()).collect();
        polls.push(Ok(JobProgress::Done(Completed::new(vec![Output::Text("made meanwhile".into())]))));
        let p = Scripted::new(polls);
        let patient = RunLimits { outlast_outages: true, ..RunLimits::default() };
        let done = run(&p, &Flag::default(), patient, &mut Vec::new()).unwrap();
        assert_eq!(done.outputs, vec![Output::Text("made meanwhile".into())]);
        assert!(p.clock.now_ms() < 12 * 60 * 1000, "asked every 30 s at most: {} ms", p.clock.now_ms());

        // Still offline at the deadline: the provider can't be asked to stop it, so its handle
        // still leads to a result. It never got to say whether the job runs, so that is the queue's.
        let offline = Scripted { cancel_result: Err(ProviderError::new(ErrorKind::Network, "offline")), ..Scripted::new((0..500).map(|_| net()).collect()) };
        let brief = RunLimits { queue_deadline_ms: patient.deadline_ms, ..patient };
        let f = run(&offline, &Flag::default(), brief, &mut Vec::new()).unwrap_err();
        assert_eq!(f.error.kind, ErrorKind::Expired);
        assert!(f.unfinished().is_some() && !f.is_transient(), "{f:?}");
        assert!(!f.answered, "the provider never said anything about it");

        // Otherwise it gives up after `max_poll_errors`, its handle kept.
        let p = Scripted::new((0..10).map(|_| net()).collect());
        let f = run(&p, &Flag::default(), RunLimits::default(), &mut Vec::new()).unwrap_err();
        assert!(f.error.kind == ErrorKind::Network && f.unfinished().is_some());
    }

    #[test]
    fn a_provider_that_puts_requests_off_is_waited_out_and_gave_no_answer_about_the_job() {
        for kind in [ErrorKind::Busy, ErrorKind::RateLimited] {
            let off = || Err(ProviderError::new(kind, "later"));
            let mut polls: Vec<_> = (0..20).map(|_| off()).collect();
            polls.push(Ok(JobProgress::Done(Completed::new(vec![Output::Text("made meanwhile".into())]))));
            let patient = RunLimits { outlast_outages: true, ..RunLimits::default() };
            let done = run(&Scripted::new(polls), &Flag::default(), patient, &mut Vec::new());
            assert!(done.is_ok(), "{kind:?}: {done:?}");

            // Not waited out: it gives up, and that isn't the provider's word on the job.
            let p = Scripted::new((0..10).map(|_| off()).collect());
            let f = run(&p, &Flag::default(), RunLimits::default(), &mut Vec::new()).unwrap_err();
            assert!(f.error.kind == kind && f.unfinished().is_some() && !f.answered, "{f:?}");
        }
        // A fault of the provider's own is an answer: it isn't waited for until the deadline.
        let p = Scripted::new((0..10).map(|_| Err(ProviderError::new(ErrorKind::Server, "broken"))).collect());
        let patient = RunLimits { outlast_outages: true, ..RunLimits::default() };
        let f = run(&p, &Flag::default(), patient, &mut Vec::new()).unwrap_err();
        assert!(f.error.kind == ErrorKind::Server && f.answered, "{f:?}");
    }

    #[test]
    fn a_job_the_provider_stopped_failed_or_doesnt_know_has_nothing_left_to_fetch() {
        let limits = RunLimits { deadline_ms: 10_000, max_poll_interval_ms: 1_000, ..RunLimits::default() };
        let f = run(&Scripted::new(vec![]), &Flag::default(), limits, &mut Vec::new()).unwrap_err();
        assert!(f.stopped && f.unfinished().is_none(), "stopped at the deadline: {f:?}");
        let failed = Scripted::new(vec![Ok(JobProgress::Failed(ProviderError::new(ErrorKind::JobFailed, "no")))]);
        assert!(run(&failed, &Flag::default(), limits, &mut Vec::new()).unwrap_err().unfinished().is_none());
        let gone = Scripted::new(vec![Err(ProviderError::new(ErrorKind::NotFound, "no such job"))]);
        assert!(run(&gone, &Flag::default(), limits, &mut Vec::new()).unwrap_err().unfinished().is_none());
        let unread = Scripted::new(vec![Err(ProviderError::new(ErrorKind::Auth, "the key was revoked"))]);
        let f = run(&unread, &Flag::default(), limits, &mut Vec::new()).unwrap_err();
        assert!(f.unfinished().is_some() && f.answered, "{f:?}");
    }

    /// Fails every submit with `0`.
    struct Refuses(ErrorKind);
    impl Provider for Refuses {
        fn id(&self) -> &str {
            "refuses"
        }
        fn submit<'a>(&'a self, _job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
            let kind = self.0;
            Box::pin(async move { Err(ProviderError::new(kind, "no")) })
        }
        fn poll<'a>(&'a self, _h: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
            Box::pin(async { Ok(JobProgress::Queued { position: None }) })
        }
        fn cancel<'a>(&'a self, _h: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[test]
    fn legacy_submit_errors_are_uncertain_for_every_kind() {
        for (kind, uncertain) in [
            (ErrorKind::Cancelled, true),
            (ErrorKind::Network, true),
            (ErrorKind::Timeout, true),
            (ErrorKind::Server, true),
            (ErrorKind::Malformed, true),
            (ErrorKind::JobFailed, true),
            (ErrorKind::Expired, true),
            (ErrorKind::Auth, true),
            (ErrorKind::RateLimited, true),
            (ErrorKind::Busy, true),
            (ErrorKind::UnsupportedInput, true),
            (ErrorKind::BlockedContent, true),
            (ErrorKind::Budget, true),
            (ErrorKind::NotFound, true),
        ] {
            let f = block_on(run_to_completion(&Refuses(kind), &job(), &Flag::default(), &Clocked::default(), RunLimits::default(), |_| {})).unwrap_err();
            assert_eq!((f.handle.is_none(), f.uncertain), (true, uncertain), "{kind:?}");
        }
    }

    /// Answers a paid submit with blocked content; `proven` when it was refused before it ran.
    struct Blocks {
        proven: bool,
    }
    impl Provider for Blocks {
        fn id(&self) -> &str {
            "blocks"
        }
        fn submit<'a>(&'a self, _: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
            Box::pin(async { Err(ProviderError::new(ErrorKind::BlockedContent, "blocked")) })
        }
        fn submit_with_delivery<'a>(&'a self, job: &'a ProviderJob, context: &'a crate::SubmitContext) -> BoxFuture<'a, Result<Submission, ProviderError>> {
            context.arm();
            context.paid();
            if self.proven {
                context.refused();
            }
            self.submit(job)
        }
        fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
            Box::pin(async { Ok(JobProgress::Queued { position: None }) })
        }
        fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[test]
    fn a_blocked_answer_without_a_job_says_it_may_have_run_unless_it_was_refused() {
        for proven in [false, true] {
            let mut updates = Vec::new();
            let failure = block_on(run_to_completion(&Blocks { proven }, &job(), &Flag::default(), &Clocked::default(), RunLimits::default(), |u| {
                updates.push(u);
            }))
            .unwrap_err();
            assert_eq!(failure.uncertain, !proven);
            assert_eq!(updates, if proven { vec![] } else { vec![RunUpdate::Withheld] }, "proven: {proven}");
        }
    }

    /// Count invocation separately from polling: constructing a provider future may have effects.
    #[derive(Default)]
    struct PendingSubmit {
        invoked: AtomicU64,
        polled: AtomicU64,
        other_calls: AtomicU64,
    }
    impl Provider for PendingSubmit {
        fn id(&self) -> &str {
            "pending"
        }
        fn submit<'a>(&'a self, _: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
            self.invoked.fetch_add(1, Ordering::SeqCst);
            Box::pin(futures::future::poll_fn(|_| {
                self.polled.fetch_add(1, Ordering::SeqCst);
                std::task::Poll::Pending
            }))
        }
        fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
            self.other_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Err(ProviderError::new(ErrorKind::NotFound, "no handle")) })
        }
        fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
            self.other_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
    }

    #[test]
    fn cancellation_of_a_polled_pending_submit_is_uncertain_without_a_handle() {
        let provider = PendingSubmit::default();
        let flag = Flag::default();
        let clock = Clocked::default();
        let job = job();
        let mut updates = Vec::new();
        let mut run = Box::pin(run_to_completion(&provider, &job, &flag, &clock, RunLimits::default(), |u| updates.push(u)));
        let waker = futures::task::noop_waker();
        assert!(run.as_mut().poll(&mut std::task::Context::from_waker(&waker)).is_pending());
        assert_eq!(provider.invoked.load(Ordering::SeqCst), 1);
        assert_eq!(provider.polled.load(Ordering::SeqCst), 1, "submit really reached its first pending poll");
        flag.0.store(true, Ordering::SeqCst);
        let failure = block_on(run).unwrap_err();
        assert_eq!(failure.error.kind, ErrorKind::Cancelled);
        assert!(failure.uncertain && failure.handle.is_none() && !failure.finished);
        assert!(!failure.is_transient());
        assert!(updates.is_empty());
        assert_eq!(provider.other_calls.load(Ordering::SeqCst), 0, "no handle exists to poll or cancel");
        assert_eq!(provider.invoked.load(Ordering::SeqCst), 1);
        let before = PendingSubmit::default();
        let failure = block_on(run_to_completion(&before, &job, &flag, &clock, RunLimits::default(), |_| {})).unwrap_err();
        assert!(!failure.uncertain && failure.handle.is_none());
        assert_eq!(before.invoked.load(Ordering::SeqCst), 0, "pre-invocation cancel never calls submit");
    }

    #[test]
    fn job_failures_surface_their_kind() {
        for kind in [ErrorKind::BlockedContent, ErrorKind::Budget, ErrorKind::Server] {
            let p = Scripted::new(vec![Ok(JobProgress::Failed(ProviderError::new(kind, "x")))]);
            let f = run(&p, &Flag::default(), RunLimits::default(), &mut Vec::new()).unwrap_err();
            assert_eq!(f.error.kind, kind);
            assert!(f.handle.is_some() && f.finished, "the provider ended it: nothing to resume");
        }
    }

    #[test]
    fn cancellation_interrupts_and_reports_failed_provider_cancels() {
        let p = Scripted::new(vec![]);
        let flag = Flag::default();
        flag.0.store(true, Ordering::SeqCst);
        let f = run(&p, &flag, RunLimits::default(), &mut Vec::new()).unwrap_err();
        assert_eq!((f.error.kind, f.handle), (ErrorKind::Cancelled, None), "cancelled before submit: nothing to resume");
        assert!(!f.uncertain, "it never reached the provider");

        // Cancelled while polling: resume() races the poll against the signal.
        let flag = Flag::default();
        let handle = JobHandle { remote_id: "x".into(), data: serde_json::Value::Null };
        let p = Scripted::new(vec![]);
        let mut polls = 0;
        let f = block_on(resume(&p, &handle, &flag, &p.clock, RunLimits::default(), |_| {
            polls += 1;
            if polls == 2 {
                flag.0.store(true, Ordering::SeqCst);
            }
        }))
        .unwrap_err();
        assert_eq!(f.error.kind, ErrorKind::Cancelled);
        assert!(p.cancelled.load(Ordering::SeqCst), "the provider is asked to cancel");

        // A provider that refuses the cancel keeps the job: it is reported and followed to the end,
        // so the result it bills for still arrives.
        let running = || Ok(JobProgress::Running { fraction: None, message: None, partial: None });
        let p = Scripted {
            cancel_result: Err(ProviderError::new(ErrorKind::Network, "down")),
            ..Scripted::new(vec![running(), running(), running(), Ok(JobProgress::Done(Completed::new(vec![Output::Text("kept".into())])))])
        };
        let flag = Flag::default();
        let mut updates = Vec::new();
        let finished = block_on(resume(&p, &handle, &flag, &p.clock, RunLimits::default(), |update| {
            if matches!(update, RunUpdate::Progress(_)) && updates.len() == 1 {
                flag.0.store(true, Ordering::SeqCst);
            }
            updates.push(update);
        }));
        assert!(finished.is_ok(), "{finished:?}");
        assert!(p.cancelled.load(Ordering::SeqCst), "the provider is asked to cancel");
        let refused: Vec<&String> = updates.iter().filter_map(|u| if let RunUpdate::CancelRefused(why) = u { Some(why) } else { None }).collect();
        assert_eq!(refused.len(), 1, "reported once: {updates:?}");
        assert!(refused[0].contains("may still run and be billed"), "{}", refused[0]);
    }

    /// Cancels as soon as the job is with the provider, which then plays `after`.
    fn cancel_at_once(after: Vec<Result<JobProgress, ProviderError>>) -> (Result<Completed, RunFailure>, Vec<RunUpdate>, u64) {
        let p = Scripted::new(after);
        let handle = JobHandle { remote_id: "x".into(), data: serde_json::Value::Null };
        let flag = Flag(AtomicBool::new(true));
        let mut updates = Vec::new();
        let result = block_on(resume(&p, &handle, &flag, &p.clock, RunLimits::default(), |update| updates.push(update)));
        assert!(p.cancelled.load(Ordering::SeqCst), "the provider is asked to cancel");
        (result, updates, p.clock.now_ms())
    }

    #[test]
    fn an_agreed_cancel_never_drops_a_result_the_job_has() {
        // It had finished already, or finishes before the provider gets to it.
        for before in [0, 3] {
            let (result, updates, _) = cancel_at_once((0..before).map(|_| running(0.5)).chain([done()]).collect());
            assert_eq!(result.unwrap().outputs, vec![Output::Text("made".into())], "after {before} polls");
            assert!(updates.is_empty(), "{updates:?}");
        }
        // It runs on for long: said once, and followed to the end.
        let (result, updates, waited) = cancel_at_once((0..200).map(|_| running(0.5)).chain([done()]).collect());
        assert!(result.is_ok() && waited > CANCEL_TIMEOUT_MS, "{result:?} after {waited} ms");
        assert!(!updates.iter().any(|u| matches!(u, RunUpdate::CancelRefused(_))), "nothing was refused");
        let said: Vec<_> = updates.iter().filter_map(|u| if let RunUpdate::Stopping(why) = u { Some(why.as_str()) } else { None }).collect();
        assert_eq!(said, ["the provider was asked to stop the job, but it hasn't ended, so it may still run and be billed"]);
        // One that has stopped by then was cancelled, whatever its provider calls that.
        let stopped = Ok(JobProgress::Failed(ProviderError::new(ErrorKind::Server, "killed")));
        let gone = Err(ProviderError::new(ErrorKind::NotFound, "no such job"));
        for end in [stopped, gone] {
            for polls in [0, 3, 200] {
                let (result, ..) = cancel_at_once((0..polls).map(|_| running(0.5)).chain([end.clone()]).collect());
                let failure = result.unwrap_err();
                assert_eq!(failure.error.kind, ErrorKind::Cancelled, "after {polls} polls");
                assert!(failure.stopped && failure.unfinished().is_none() && !failure.is_transient(), "{failure:?}");
            }
        }
        // Nobody can say what became of it: its handle is kept.
        let offline = || Err(ProviderError::new(ErrorKind::Network, "offline"));
        let (result, ..) = cancel_at_once((0..20).map(|_| offline()).collect());
        assert!(result.unwrap_err().unfinished().is_some());
        let (result, ..) = cancel_at_once(vec![offline(), done()]);
        assert!(result.is_ok(), "asked again: {result:?}");
    }

    #[test]
    fn a_job_that_finishes_right_at_its_deadline_keeps_its_result() {
        let limits = RunLimits { deadline_ms: 10_000, queue_deadline_ms: 10_000, max_poll_interval_ms: 1_000, ..RunLimits::default() };
        let p = Scripted { poll_ms: 4_000, ..Scripted::new(vec![running(0.5), running(0.9), running(0.9), running(0.9), done()]) };
        assert!(run(&p, &Flag::default(), limits, &mut Vec::new()).is_ok());
        assert!(p.cancelled.load(Ordering::SeqCst), "past the deadline it was asked to stop");
        // One that goes on past the deadline and the wait after it is left with its handle.
        let p = Scripted { poll_ms: 4_000, ..Scripted::new((0..200).map(|_| running(0.5)).collect()) };
        let f = run(&p, &Flag::default(), limits, &mut Vec::new()).unwrap_err();
        assert!(f.error.kind == ErrorKind::Expired && f.unfinished().is_some(), "{f:?}");
        assert!(f.error.message.contains("may still run and be billed"), "{f}");
    }

    #[test]
    fn the_deadline_counts_real_time_and_is_not_retried() {
        // Each poll takes 4 s of clock time: wall time, not the sum of sleeps, ends the run.
        let p = Scripted { poll_ms: 4_000, ..Scripted::new(vec![]) };
        let limits = RunLimits { deadline_ms: 10_000, queue_deadline_ms: 10_000, max_poll_interval_ms: 1_000, ..RunLimits::default() };
        let f = run(&p, &Flag::default(), limits, &mut Vec::new()).unwrap_err();
        assert_eq!(f.error.kind, ErrorKind::Expired);
        assert!(!f.is_transient(), "an expired job may still be running: never resubmit it");
        assert!(p.cancelled.load(Ordering::SeqCst));
        assert!(p.clock.now_ms() < 30_000, "real time ended it (sum-of-sleeps would poll for ~50 s): {}", p.clock.now_ms());
    }

    fn queued() -> Result<JobProgress, ProviderError> {
        Ok(JobProgress::Queued { position: Some(3) })
    }
    fn done() -> Result<JobProgress, ProviderError> {
        Ok(JobProgress::Done(Completed::new(vec![Output::Text("made".into())])))
    }

    #[test]
    fn waiting_in_the_queue_does_not_use_up_the_time_a_job_may_run() {
        let limits = RunLimits { deadline_ms: 10_000, queue_deadline_ms: 100_000, max_poll_interval_ms: 1_000, ..RunLimits::default() };
        // Ten 4 s polls in the queue, then two running: far past the deadline since the submit.
        let polls = (0..10).map(|_| queued()).chain([running(0.5), running(0.5), done()]).collect();
        let p = Scripted { poll_ms: 4_000, ..Scripted::new(polls) };
        run(&p, &Flag::default(), limits, &mut Vec::new()).unwrap();
        assert!(!p.cancelled.load(Ordering::SeqCst));
        assert!(p.clock.now_ms() > 40_000);
        // Once it runs, the deadline counts; going back to the queue doesn't reset it.
        let polls = (0..5).map(|_| queued()).chain((0..20).flat_map(|_| [running(0.5), queued()])).collect();
        let no = Err(ProviderError::new(ErrorKind::UnsupportedInput, "it can't be stopped"));
        let p = Scripted { poll_ms: 4_000, cancel_result: no, ..Scripted::new(polls) };
        let f = run(&p, &Flag::default(), limits, &mut Vec::new()).unwrap_err();
        assert_eq!(f.error.kind, ErrorKind::Expired);
        assert!(f.error.message.contains("running for"), "{f}");
        assert!(p.cancelled.load(Ordering::SeqCst) && p.clock.now_ms() < 60_000, "{}", p.clock.now_ms());
        // One that never starts ends too, later.
        let p = Scripted { poll_ms: 4_000, ..Scripted::new(vec![]) };
        let f = run(&p, &Flag::default(), limits, &mut Vec::new()).unwrap_err();
        assert!(f.error.message.contains("hadn't started"), "{f}");
        assert!(p.clock.now_ms() >= 100_000, "{}", p.clock.now_ms());
    }

    #[test]
    fn a_provider_without_a_deadline_runs_as_long_as_it_takes_but_can_still_be_cancelled() {
        /// Runs on the user's own machine.
        struct Own(Scripted);
        impl Provider for Own {
            fn id(&self) -> &str {
                "own"
            }
            fn job_deadline_ms(&self, _: u64) -> Option<u64> {
                None
            }
            fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
                self.0.submit(job)
            }
            fn poll<'a>(&'a self, h: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
                self.0.poll(h)
            }
            fn cancel<'a>(&'a self, h: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
                self.0.cancel(h)
            }
        }
        let long = |mut last: Vec<Result<JobProgress, ProviderError>>| {
            let mut polls: Vec<_> = (0..5).map(|_| queued()).chain((0..20).map(|_| running(0.5))).collect();
            polls.append(&mut last);
            Own(Scripted { poll_ms: 10 * 60 * 1000, ..Scripted::new(polls) })
        };
        let p = long(vec![done()]);
        let clock = p.0.clock.clone();
        block_on(run_to_completion(&p, &job(), &Flag::default(), clock.as_ref(), RunLimits::default(), |_| {})).unwrap();
        assert!(!p.0.cancelled.load(Ordering::SeqCst));
        assert!(clock.now_ms() > 3 * DEFAULT_JOB_DEADLINE_MS, "{}", clock.now_ms());

        let p = long(vec![running(0.5)]);
        let clock = p.0.clock.clone();
        let flag = Flag::default();
        let f = block_on(run_to_completion(&p, &job(), &flag, clock.as_ref(), RunLimits::default(), |_| {
            if clock.now_ms() > 2 * DEFAULT_JOB_DEADLINE_MS {
                flag.0.store(true, Ordering::SeqCst);
            }
        }))
        .unwrap_err();
        assert_eq!(f.error.kind, ErrorKind::Cancelled);
        assert!(p.0.cancelled.load(Ordering::SeqCst));

        // A server that went away for good: a paid job on it is waited for, but not for ever.
        let gone = (0..500).map(|_| Err(ProviderError::new(ErrorKind::Network, "refused"))).collect();
        let p = long(gone);
        let clock = p.0.clock.clone();
        let patient = RunLimits { outlast_outages: true, ..RunLimits::default() };
        let (flag, mut heard) = (Flag::default(), 0);
        let f = block_on(run_to_completion(&p, &job(), &flag, clock.as_ref(), patient, |update| {
            if matches!(update, RunUpdate::Progress(_)) {
                heard = clock.now_ms();
            }
            // Ends a test that would wait for ever.
            if clock.now_ms() > 10 * DEFAULT_JOB_DEADLINE_MS {
                flag.0.store(true, Ordering::SeqCst);
            }
        }))
        .unwrap_err();
        assert!(f.error.kind == ErrorKind::Network && f.unfinished().is_some() && !f.answered, "its result may still be fetched: {f:?}");
        let waited = clock.now_ms() - heard;
        assert!((DEFAULT_JOB_DEADLINE_MS..DEFAULT_JOB_DEADLINE_MS + 120_000).contains(&waited), "{waited}");
    }

    #[test]
    fn a_result_with_a_notice_reports_it() {
        let partial = Completed { notice: Some("1 file stayed behind".into()), ..Completed::new(vec![Output::Text("made".into())]) };
        let p = Scripted::new(vec![running(0.5), Ok(JobProgress::Done(partial))]);
        let mut updates = Vec::new();
        run(&p, &Flag::default(), RunLimits::default(), &mut updates).unwrap();
        assert_eq!(updates.last(), Some(&RunUpdate::Note("1 file stayed behind".into())));
    }

    struct FakeHttp(HttpResponse);
    impl Http for FakeHttp {
        fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
            let r = self.0.clone();
            Box::pin(async move {
                if r.body.len() > request.max_response_bytes {
                    return Err(ProviderError::new(ErrorKind::Malformed, "too large"));
                }
                Ok(r)
            })
        }
    }

    #[test]
    fn downloads_are_sniffed_hashed_and_length_checked() {
        let png = FakeHttp(HttpResponse { status: 200, headers: vec![], body: b"\x89PNG\r\n\x1a\n rest".to_vec() });
        let d = block_on(fetch_output(&png, "https://cdn/x", Some(nodecraft_media::MediaKind::Image), 1024)).unwrap();
        assert_eq!(d.mime, "image/png");
        assert_eq!(d.hash, nodecraft_media::ContentHash::of(b"\x89PNG\r\n\x1a\n rest"));
        assert_eq!(block_on(fetch_output(&png, "https://cdn/x", Some(nodecraft_media::MediaKind::Video), 1024)).unwrap_err().kind, ErrorKind::Malformed);
        assert!(block_on(fetch_output(&png, "https://cdn/x", None, 4)).is_err(), "size cap");
        let short = FakeHttp(HttpResponse { status: 200, headers: vec![("content-length".into(), "999".into())], body: b"\x89PNG\r\n\x1a\n".to_vec() });
        let e = block_on(fetch_output(&short, "https://cdn/x", None, 1024)).unwrap_err();
        assert!(e.is_transient(), "a truncated download is worth retrying");
        let html = FakeHttp(HttpResponse { status: 200, headers: vec![], body: b"<html><body>\x00error</body></html>".to_vec() });
        assert!(block_on(fetch_output(&html, "https://cdn/x", Some(nodecraft_media::MediaKind::Image), 1024)).is_err());
        let gone = FakeHttp(HttpResponse { status: 404, headers: vec![], body: vec![] });
        assert_eq!(block_on(fetch_output(&gone, "https://cdn/x", None, 1024)).unwrap_err().kind, ErrorKind::NotFound);
        assert!(block_on(fetch_output(&png, "file:///etc/passwd", None, 1024)).is_err());
        assert!(check_media(b"GIF89a", Some(nodecraft_media::MediaKind::Image)).is_ok());
    }
}
