//! OpenAI's speech and file transcription (#39). The speech endpoint's last model stops on
//! 2027-01-06; the replacement OpenAI names speaks over the Realtime API instead ([`realtime`]).
pub mod realtime;
mod request;
mod response;
pub mod socket;
#[cfg(test)]
mod tests;

use crate::secrets::Secret;
use crate::{BoxFuture, Completed, ErrorKind, Http, JobHandle, JobProgress, Provider, ProviderError, ProviderJob, Submission, SubmitContext};
use std::sync::Arc;

pub const SPEECH: &str = "gpt-4o-mini-tts-2025-12-15";
/// Realtime speech, over a WebSocket.
pub const REALTIME: &str = "gpt-realtime-2.1-mini";
pub const TRANSCRIBE: &str = "gpt-transcribe";
const ROOT: &str = "https://api.openai.com/v1/audio";
const INPUT_BYTES: usize = 25_000_000;
const OUTPUT_BYTES: usize = 32 * 1024 * 1024;
const TRANSCRIPT_BYTES: usize = 4 * 1024 * 1024;
fn invalid(message: &'static str) -> ProviderError {
    ProviderError::new(ErrorKind::UnsupportedInput, message)
}
fn malformed(message: &'static str) -> ProviderError {
    ProviderError::new(ErrorKind::Malformed, message)
}

pub struct OpenAiAudio {
    key: Secret,
    http: Arc<dyn Http>,
    /// Opens Realtime connections; none in a browser.
    sockets: Option<Arc<dyn socket::Sockets>>,
    /// Where they lead; none at a custom address that can't take one.
    realtime: Option<String>,
}
impl OpenAiAudio {
    pub fn new(key: Secret, http: Arc<dyn Http>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let sockets: Option<Arc<dyn socket::Sockets>> = Some(Arc::new(socket::native::NativeSockets));
        #[cfg(target_arch = "wasm32")]
        let sockets = None;
        Self { key, http, sockets, realtime: Some(realtime::URL.to_owned()) }
    }
    /// Opens Realtime connections at `base`, set in place of OpenAI's own API (#1271): `http` is moved by
    /// whoever gave it, and a socket isn't one of its requests.
    pub fn at(self, base: &crate::base_url::BaseUrl) -> Self {
        let realtime = base.join(realtime::PATH).strip_prefix("https://").map(|rest| format!("wss://{rest}"));
        Self { realtime, ..self }
    }
    /// Opens Realtime connections with `sockets` instead.
    pub fn with_sockets(self, sockets: Arc<dyn socket::Sockets>) -> Self {
        Self { sockets: Some(sockets), ..self }
    }
    async fn perform(&self, job: &ProviderJob, context: Option<&SubmitContext>) -> Result<Completed, ProviderError> {
        if job.model == REALTIME {
            return self.speak(job, context).await;
        }
        let request = request::prepare(job)?
            .header("User-Agent", crate::USER_AGENT)
            .secret_header("Authorization", format!("Bearer {}", self.key.expose()))
            .timeout_ms(600_000)
            .max_response_bytes(if job.model == SPEECH { OUTPUT_BYTES } else { TRANSCRIPT_BYTES });
        if let Some(context) = context {
            context.paid();
        }
        // Fixed origin, no redirects or transparent replay. An error names the server at
        // most: transports and providers may echo a key, prompt or recording name in their details.
        let reply = self.http.send_no_redirect(request).await.map_err(|error| crate::reason::lost(error, "OpenAI", "it may have been billed"))?;
        if crate::openai_error::refusal_kind(&reply).is_some()
            && let Some(context) = context
        {
            context.refused();
        }
        response::parse(reply, &job.model, &self.key)
    }
}
impl Provider for OpenAiAudio {
    fn id(&self) -> &str {
        "openai-audio"
    }
    fn retry_ambiguous_submit(&self) -> bool {
        false
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        Box::pin(async move { self.perform(job, None).await.map(Submission::Finished) })
    }
    fn submit_with_delivery<'a>(&'a self, job: &'a ProviderJob, context: &'a SubmitContext) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        context.arm();
        Box::pin(async move { self.perform(job, Some(context)).await.map(Submission::Finished) })
    }
    fn poll<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(async { Err(ProviderError::new(ErrorKind::NotFound, "OpenAI audio completes at submit; there is no remote job to poll")) })
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Err(invalid("OpenAI audio cannot cancel a sent synchronous request")) })
    }
}
