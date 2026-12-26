//! A provider's adapter at an address the person set in place of its own API (#1271).
//!
//! An adapter writes its requests for its provider's API. [`MovedHttp`] sends those to the other
//! address instead, so no adapter needs to know about it: a request under one of the provider's
//! own bases keeps its path below that base. Files at other addresses are fetched as they are,
//! and a request that would carry the key anywhere else is refused. [`Moved`] is the adapter over
//! it, with the rules every custom endpoint follows: nothing that may have been billed is sent
//! again, and the server names no price.
use std::sync::Arc;

use nodecraft_types::Money;

use crate::base_url::BaseUrl;
use crate::delivery::HttpFailure;
use crate::http::{ChunkSink, Http, HttpMethod, HttpRequest, HttpResponse};
use crate::{BoxFuture, ErrorKind, JobHandle, JobProgress, Provider, ProviderError, ProviderJob, RequestContext, StagedSubmit, Submission, SubmitContext};

/// What is said of a request that would take the key to an address nobody set.
const ELSEWHERE: &str = "the server at the custom address pointed to another one, and the key isn't sent there";

/// `url` below `base`, or `None` when it isn't. One `*` in `base` stands for one host label.
fn below<'a>(url: &'a str, base: &str) -> Option<&'a str> {
    let rest = match base.split_once('*') {
        None => url.strip_prefix(base)?,
        Some((before, after)) => {
            let rest = url.strip_prefix(before)?;
            let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))?;
            if end == 0 {
                return None;
            }
            rest.get(end..)?.strip_prefix(after)?
        }
    };
    (rest.is_empty() || rest.starts_with(['/', '?'])).then_some(rest)
}

/// The bases `adapter` writes its requests for, the first being the one a person's address stands
/// in for; `None` for one that takes an address itself, or can't be moved. A `*` is one host label.
pub fn own_bases(adapter: &str) -> Option<&'static [&'static str]> {
    Some(match adapter {
        // A task is asked about at the regional server that took it.
        "bfl" => &["https://api.bfl.ai/v1", "https://api.*.bfl.ai/v1"],
        "deepgram" => &["https://api.deepgram.com/v1"],
        "elevenlabs" => &["https://api.elevenlabs.io"],
        "fal" => &["https://queue.fal.run"],
        "gemini-images" | "gemini-llm" | "gemini-video" => &["https://generativelanguage.googleapis.com/v1beta"],
        "higgsfield" => &["https://api.higgsfield.ai"],
        "huggingface" => &["https://router.huggingface.co/v1"],
        "kling" => &["https://api-singapore.klingai.com"],
        "magnific" => &["https://api.magnific.com/v1"],
        "meshy" => &["https://api.meshy.ai/openapi"],
        "openai-audio" => &["https://api.openai.com/v1"],
        "replicate" => &["https://api.replicate.com/v1"],
        "runway" => &["https://api.dev.runwayml.com/v1"],
        "seedance" | "seedream" => &["https://ark.ap-southeast.bytepluses.com/api/v3"],
        "stability" => &["https://api.stability.ai/v2beta"],
        // Tasks made before version 3 are asked about at the older host (#1221).
        "tripo" => &["https://openapi.tripo3d.ai", "https://api.tripo3d.ai"],
        _ => return None,
    })
}

/// `url`, one of `adapter`'s own, at `to` instead; `None` when it isn't below its bases.
pub fn moved_url(adapter: &str, url: &str, to: &BaseUrl) -> Option<String> {
    own_bases(adapter)?.iter().find_map(|base| below(url, base)).map(|rest| format!("{}{rest}", to.as_str()))
}

/// An [`Http`] that sends requests for a provider's own API to `to`.
pub struct MovedHttp {
    inner: Arc<dyn Http>,
    from: &'static [&'static str],
    to: BaseUrl,
}

impl MovedHttp {
    /// `from` are the provider's own bases ([`own_bases`]).
    pub fn new(inner: Arc<dyn Http>, from: &'static [&'static str], to: BaseUrl) -> Self {
        Self { inner, from, to }
    }

    fn moved(&self, mut request: HttpRequest) -> Result<HttpRequest, ProviderError> {
        if let Some(rest) = self.from.iter().find_map(|base| below(&request.url, base)) {
            request.url = format!("{}{rest}", self.to.as_str());
        } else if request.has_secret() {
            return Err(ProviderError::new(ErrorKind::UnsupportedInput, ELSEWHERE));
        }
        // Not even a same-origin redirect is followed with a key at another person's server.
        request.follow_redirects &= !request.has_secret();
        Ok(request)
    }

    /// Reads `request`, which has a key. A redirect to another origin is followed without it: that is
    /// how a provider hands out a finished file (Gemini's videos), and it may be paid for.
    async fn read(&self, request: HttpRequest) -> Result<HttpResponse, ProviderError> {
        let reply = self.inner.send_no_redirect(request.clone()).await?;
        let next = matches!(reply.status, 301 | 302 | 303 | 307 | 308).then(|| request.redirected(reply.status, reply.header("location")?)).flatten();
        match next.filter(|next| !next.has_secret() && self.may_read(&next.url)) {
            Some(next) => self.inner.send(HttpRequest { follow_redirects: true, ..next }).await,
            None => Ok(reply),
        }
    }

    /// Whether a file may be fetched from `url`: only a server on this machine or a private network
    /// may point there.
    fn may_read(&self, url: &str) -> bool {
        let bare = url.split(['?', '#']).next().unwrap_or(url);
        BaseUrl::parse(bare).is_ok_and(|host| !host.is_local() || self.to.is_local())
    }
}

fn refused<'a, T: 'a, E: crate::MaybeSendSync + 'a>(error: E) -> BoxFuture<'a, Result<T, E>> {
    Box::pin(async move { Err(error) })
}

impl Http for MovedHttp {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        match self.moved(request) {
            Ok(request) if request.has_secret() && request.method == HttpMethod::Get => Box::pin(self.read(request)),
            Ok(request) if request.has_secret() => self.inner.send_no_redirect(request),
            Ok(request) => self.inner.send(request),
            Err(error) => refused(error),
        }
    }
    fn send_no_redirect(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, ProviderError>> {
        match self.moved(request) {
            Ok(request) => self.inner.send_no_redirect(request),
            Err(error) => refused(error),
        }
    }
    fn send_streaming_no_redirect<'a>(&'a self, request: HttpRequest, on_chunk: &'a mut ChunkSink<'a>) -> BoxFuture<'a, Result<HttpResponse, ProviderError>> {
        match self.moved(request) {
            Ok(request) => self.inner.send_streaming_no_redirect(request, on_chunk),
            Err(error) => refused(error),
        }
    }
    fn send_streaming_no_redirect_bodiless_errors<'a>(
        &'a self,
        request: HttpRequest,
        on_chunk: &'a mut ChunkSink<'a>,
    ) -> BoxFuture<'a, Result<HttpResponse, ProviderError>> {
        match self.moved(request) {
            Ok(request) => self.inner.send_streaming_no_redirect_bodiless_errors(request, on_chunk),
            Err(error) => refused(error),
        }
    }
    fn send_with_delivery<'a>(&'a self, request: HttpRequest, context: &'a RequestContext) -> BoxFuture<'a, Result<HttpResponse, HttpFailure>> {
        match self.moved(request) {
            Ok(request) => self.inner.send_with_delivery(request, context),
            Err(error) => refused(HttpFailure::unknown(error)),
        }
    }
    fn send_streaming_with_delivery<'a>(
        &'a self,
        request: HttpRequest,
        on_chunk: &'a mut ChunkSink<'a>,
        context: &'a RequestContext,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpFailure>> {
        match self.moved(request) {
            Ok(request) => self.inner.send_streaming_with_delivery(request, on_chunk, context),
            Err(error) => refused(HttpFailure::unknown(error)),
        }
    }
    fn send_streaming<'a>(&'a self, request: HttpRequest, on_chunk: &'a mut ChunkSink<'a>) -> BoxFuture<'a, Result<HttpResponse, ProviderError>> {
        match self.moved(request) {
            Ok(request) if request.has_secret() => self.inner.send_streaming_no_redirect(request, on_chunk),
            Ok(request) => self.inner.send_streaming(request, on_chunk),
            Err(error) => refused(error),
        }
    }
}

/// An adapter built over a [`MovedHttp`] to `base`.
pub struct Moved {
    inner: Arc<dyn Provider>,
    base: BaseUrl,
}

impl Moved {
    pub fn new(inner: Arc<dyn Provider>, base: BaseUrl) -> Self {
        Self { inner, base }
    }
}

impl Provider for Moved {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn metered_comfy_workflows(&self) -> bool {
        self.inner.metered_comfy_workflows()
    }
    fn custom_base_url(&self) -> Option<&str> {
        Some(self.base.as_str())
    }
    /// The server is assumed to ignore idempotency.
    fn retry_ambiguous_submit(&self) -> bool {
        false
    }
    fn may_bill_again(&self, handle: &JobHandle) -> bool {
        self.inner.may_bill_again(handle)
    }
    fn job_deadline_ms(&self, host_limit_ms: u64) -> Option<u64> {
        self.inner.job_deadline_ms(host_limit_ms)
    }
    fn max_jobs_at_once(&self) -> Option<usize> {
        self.inner.max_jobs_at_once()
    }
    fn submit<'a>(&'a self, job: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        self.inner.submit(job)
    }
    fn submit_with_delivery<'a>(&'a self, job: &'a ProviderJob, context: &'a SubmitContext) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        self.inner.submit_with_delivery(job, context)
    }
    fn replay<'a>(&'a self, _: &'a ProviderJob, _: &'a StagedSubmit, _: &'a SubmitContext) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        refused(ProviderError::new(ErrorKind::UnsupportedInput, "a request to a custom address may have been billed, so it isn't sent again"))
    }
    /// A server's own price never prices a run (#961).
    fn quote<'a>(&'a self, _: &'a ProviderJob) -> BoxFuture<'a, Result<Money, ProviderError>> {
        refused(ProviderError::new(ErrorKind::UnsupportedInput, "the price at a custom address isn't known before the run"))
    }
    fn poll<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        self.inner.poll(handle)
    }
    fn cancel<'a>(&'a self, handle: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        self.inner.cancel(handle)
    }
    fn poll_interval_ms(&self, progress: &JobProgress) -> u64 {
        self.inner.poll_interval_ms(progress)
    }
}

#[cfg(test)]
mod tests;
