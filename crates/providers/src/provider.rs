//! The `Provider` trait every adapter implements, and the data it exchanges.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use nodecraft_types::{BillableUnits, Money};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ProviderError;

/// A boxed future: `Send` on native targets, not in the browser (where `reqwest`'s futures aren't
/// `Send` and everything runs on one thread). Mirrors `exec::driver::TaskFuture`.
#[cfg(not(target_arch = "wasm32"))]
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
#[cfg(target_arch = "wasm32")]
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// `Send + Sync` on native targets, nothing in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSendSync: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> MaybeSendSync for T {}
#[cfg(target_arch = "wasm32")]
pub trait MaybeSendSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSendSync for T {}

/// One input handed to a model.
///
/// Chat models read text inputs in order as a conversation: `system` text is the system prompt,
/// `assistant` text is an earlier reply, and any other role (`prompt`, `user`, …) is the user's.
#[derive(Debug, Clone, PartialEq)]
pub enum JobInput {
    /// A text input in a role such as `prompt`, `negative_prompt` or `system`.
    Text { role: String, text: String },
    /// A media input in a role such as `image`, `mask`, `start_frame` or `reference`.
    Media { role: String, mime: String, bytes: Arc<[u8]> },
}

/// A generation request for one model.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderJob {
    /// The provider's model id from the catalog (e.g. `fal-ai/flux/dev`).
    pub model: String,
    /// Parameters, already validated against the model's schema.
    pub params: Map<String, Value>,
    pub inputs: Vec<JobInput>,
    /// The same for every attempt of this job: send it where the API supports idempotency, so a
    /// retry after a lost reply never creates (and charges for) a second generation.
    pub idempotency_key: String,
}

/// A submitted job. Serialisable so a run can be resumed (polled again) after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobHandle {
    /// The provider's id for the job (request id, prompt id, task id).
    pub remote_id: String,
    /// Whatever else the adapter needs to poll or cancel (status URLs, server, model).
    #[serde(default)]
    pub data: Value,
}

/// A paid request an adapter is about to send, saved first so it can be sent again unchanged,
/// under the same idempotency key, after a restart lost its reply (#664). Its body holds what the
/// provider is sent (prompt text, links to files already uploaded) and never a credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StagedSubmit {
    /// The request body exactly as sent.
    pub body: String,
    /// Whatever else the adapter needs to send it again and follow it (its handle data, say).
    #[serde(default)]
    pub data: Value,
}

/// Longest [`StagedSubmit::body`] an adapter stages or sends again.
pub const MAX_STAGED_BODY: usize = 1024 * 1024;

/// Saves a [`StagedSubmit`] before its request is sent. An error stops the request unsent, and is
/// the job's failure reason.
pub type Stager = dyn Fn(&StagedSubmit) -> Result<(), String> + Send + Sync;

/// A result a job produced.
#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    Text(String),
    /// Bytes the provider returned inline.
    Bytes {
        mime: String,
        bytes: Arc<[u8]>,
    },
    /// A file to download (with [`crate::fetch_output`]); `mime` when the provider said.
    Url {
        url: String,
        mime: Option<String>,
    },
}

/// What a job used, as far as the provider reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    /// What the provider says the job cost (LiteLLM, for example). `None` when it doesn't say;
    /// budgets then charge the estimate.
    pub cost: Option<Money>,
    /// How many of its own units the provider says it billed (fal's `X-Fal-Billable-Units`).
    /// Evidence for the result's record, never a cost: what a unit costs is the model's price.
    pub billable_units: Option<BillableUnits>,
    /// Provider-reported execution time, in milliseconds, excluding queue time. This is
    /// evidence, never a token count, billable-unit count or monetary charge (#339).
    pub execution_ms: Option<u64>,
}

/// A finished job: its outputs and what it used.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Completed {
    pub outputs: Vec<Output>,
    pub usage: Usage,
    /// Something the user should know although the job succeeded: files too large to fetch, and
    /// where they still are.
    pub notice: Option<String>,
    /// Why `outputs` is only the first part of what was paid for: the provider stopped, or the
    /// connection was lost, before the end. `None` for a whole result. A cut-short result is never
    /// recorded as if it were whole.
    pub cut_short: Option<String>,
}

impl Completed {
    /// Outputs with no usage reported.
    pub fn new(outputs: Vec<Output>) -> Self {
        Self { outputs, ..Self::default() }
    }
}

/// What [`Provider::submit`] returns: queue-style APIs hand back a handle to poll; synchronous
/// ones (chat, OpenAI Images, TTS) finish within the request.
#[derive(Debug, Clone, PartialEq)]
pub enum Submission {
    Queued(JobHandle),
    Finished(Completed),
}

/// Where a job is, from [`Provider::poll`].
#[derive(Debug, Clone, PartialEq)]
pub enum JobProgress {
    /// Waiting in the provider's queue; `position` when it says.
    Queued {
        position: Option<u32>,
    },
    /// Working. `fraction` is 0–1 when known; `partial` carries streamed text or a preview.
    Running {
        fraction: Option<f32>,
        message: Option<String>,
        partial: Option<Output>,
    },
    Done(Completed),
    Failed(ProviderError),
}

/// A model service: fal.ai, Replicate, OpenAI, a ComfyUI server, … Adapters live in their own
/// modules behind a Cargo feature each.
pub trait Provider: MaybeSendSync {
    /// Stable lowercase id (`fal`, `replicate`, `comfyui`); also the scheduler lane prefix.
    fn id(&self) -> &str;

    /// A hosted implementation of the logical `comfyui` provider bills execution even when
    /// its catalog describes a local/free workflow. The engine captures this policy with the
    /// physical binding and requires unknown-price admission before submitting to that host.
    fn metered_comfy_workflows(&self) -> bool {
        false
    }

    /// The base URL the person set for this adapter in place of its provider's own API (#960),
    /// or `None` when it talks to its default. The engine captures it with the routing binding:
    /// a quote binds it, and a step it would price as free counts as unknown-price instead.
    fn custom_base_url(&self) -> Option<&str> {
        None
    }

    /// Whether an uncertain, no-handle submit may be retried automatically. This is a stable
    /// policy of this provider instance, not remote deduplication or proof of nonbilling.
    /// The compatibility default preserves legacy adapters; paid synchronous adapters can refuse.
    fn retry_ambiguous_submit(&self) -> bool {
        true
    }

    /// Whether `handle`'s job could run, and be billed, once more if it were sent again under its
    /// key, although [`Self::retry_ambiguous_submit`] allows that: the provider knows a key only for
    /// as long as it remembers the job, as a ComfyUI server does until it restarts. Such a job isn't
    /// sent again under its old key once the provider said it doesn't have it.
    fn may_bill_again(&self, handle: &JobHandle) -> bool {
        let _ = handle;
        false
    }

    /// How long one of its jobs may run before NodeCraft stops it, given the host's limit.
    /// `None`: as long as it takes, for a provider that runs on the user's own machine, where a
    /// long render is wanted and stopping it only loses work.
    fn job_deadline_ms(&self, host_limit_ms: u64) -> Option<u64> {
        Some(host_limit_ms)
    }

    /// The most jobs this adapter takes at once over every run, when it sets its own; the engine
    /// captures it with the routing binding as the cap on the adapter's scheduler lane. Set it
    /// when the provider documents a limit on an account and refuses what goes over it, so a
    /// batch waits its turn. A plugin provider's is its template's `limits.concurrency` (#174).
    /// `None` keeps the scheduler's default for each run.
    fn max_jobs_at_once(&self) -> Option<usize> {
        None
    }

    /// Starts a job. Queue-style APIs return [`Submission::Queued`] without waiting; synchronous
    /// APIs return [`Submission::Finished`].
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>>;

    /// Evidence-aware runner entry. Legacy constructors may already have effects, so taint
    /// synchronously before invoking them. Only audited crate adapters can prove nonacceptance.
    fn submit_with_delivery<'a>(&'a self, job: &'a ProviderJob, context: &'a crate::SubmitContext) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        context.unknown();
        self.submit(job)
    }

    /// Sends `staged` again exactly as it was staged through [`crate::SubmitContext`] before a
    /// restart (#664), under `job`'s idempotency key, so the provider answers with the request it
    /// may already have accepted rather than starting (and billing) another. `job` carries only
    /// its model and key. Unsupported, and nothing is sent, unless the adapter stages requests.
    fn replay<'a>(
        &'a self,
        job: &'a ProviderJob,
        staged: &'a StagedSubmit,
        context: &'a crate::SubmitContext,
    ) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        let _ = (job, staged, context);
        Box::pin(async { Err(ProviderError::new(crate::ErrorKind::UnsupportedInput, "this provider can't send a request saved before a restart again")) })
    }

    /// What this job would cost, asked of the provider before it is submitted (#663), for models
    /// the catalog prices `by_usage`. Must be free: it sends nothing billable and never uses the
    /// job's idempotency key, which callers leave empty. Unsupported unless the provider can say.
    fn quote<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Money, ProviderError>> {
        let _ = job;
        Box::pin(async { Err(ProviderError::new(crate::ErrorKind::UnsupportedInput, "this provider can't quote a job before it runs")) })
    }

    /// Reports how a submitted job is doing.
    fn poll<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>>;

    /// Asks the provider to stop the job. Best effort: an adapter whose API can't, or won't stop this
    /// job, answers with an error.
    ///
    /// `Ok` means only that the provider took the request, or that the job is already over. It says
    /// nothing about the outcome, so an adapter needn't work out whether the job finished first: the
    /// runner polls after it and keeps a result that is there (`task::stop`). What an adapter must do
    /// is leave that result there: one whose API stops a job by deleting it reads the job first, and
    /// refuses once it has finished.
    fn cancel<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>>;

    /// How long to wait between polls while the job is queued or running. Adapters for slow
    /// providers (video, 3D) return longer intervals.
    fn poll_interval_ms(&self, progress: &JobProgress) -> u64 {
        match progress {
            JobProgress::Queued { .. } => 1_000,
            _ => 500,
        }
    }
}

/// Cooperative cancellation as providers see it; the engine wraps exec's `CancelToken`.
pub trait CancelSignal: MaybeSendSync {
    fn is_cancelled(&self) -> bool;
    /// Resolves once cancelled.
    fn cancelled(&self) -> BoxFuture<'_, ()>;
}

/// Time, as providers see it; the engine wraps the app's runtime (exec's `Runtime`).
pub trait Clock: MaybeSendSync {
    fn sleep(&self, ms: u64) -> BoxFuture<'static, ()>;
    /// Milliseconds on a monotonic clock (any origin).
    fn now_ms(&self) -> u64;
}
