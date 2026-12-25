//! Tripo 3D generation (#22): text, one image or up to four views in, one textured GLB model out.
//! Images upload first (free); creating the task is the paid step and is never replayed
//! automatically. Tripo documents no way to cancel a task. Its result links expire, and it deletes
//! the files after seven days, so a finished task downloads at once.
//!
//! New tasks use version 3 of Tripo's API (#1221), documented at
//! <https://developers.tripo3d.ai/en/docs> and read on 2026-12-23. Tasks an older NodeCraft created
//! with version 2 are followed there to their result ([`Api`]); nothing is created on version 2.
mod request;
mod response;
#[cfg(test)]
mod tests;
use crate::reason::About;
use crate::secrets::Secret;
use crate::{
    BoxFuture, Completed, ErrorKind, Http, HttpRequest, HttpResponse, JobHandle, JobProgress, Output, Provider, ProviderError, ProviderJob, Submission, Usage,
};
use std::sync::Arc;

pub const TEXT: &str = "text_to_model";
pub const IMAGE: &str = "image_to_model";
pub const MULTIVIEW: &str = "multiview_to_model";
/// Where new tasks are created, and followed.
const API: &str = "https://openapi.tripo3d.ai/v3";
/// Where tasks from before #1221 are followed.
const API_V2: &str = "https://api.tripo3d.ai/v2/openapi";
const MIB: usize = 1024 * 1024;
const GLB: &str = "model/gltf-binary";

/// Lower-only payload limits for one job.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Tripo's documented caps: 1024 characters of prompt, 255 of negative prompt.
    pub prompt_chars: usize,
    pub negative_chars: usize,
    /// Each uploaded image (Tripo takes up to 20 MB).
    pub input_bytes: usize,
    /// JSON replies (task receipts and status).
    pub response_bytes: usize,
    /// The downloaded model.
    pub output_bytes: usize,
}
impl Limits {
    pub const HARD: Self = Self { prompt_chars: 1024, negative_chars: 255, input_bytes: 20 * MIB, response_bytes: MIB, output_bytes: 256 * MIB };
    fn validate(self) -> Result<Self, ProviderError> {
        let h = Self::HARD;
        if self.prompt_chars > h.prompt_chars
            || self.negative_chars > h.negative_chars
            || self.input_bytes > h.input_bytes
            || self.response_bytes > h.response_bytes
            || self.output_bytes > h.output_bytes
        {
            return Err(invalid("Tripo limits may only be lowered"));
        }
        Ok(self)
    }
}
impl Default for Limits {
    fn default() -> Self {
        Self::HARD
    }
}
fn invalid(s: impl Into<String>) -> ProviderError {
    ProviderError::new(ErrorKind::UnsupportedInput, s)
}
fn malformed(s: &'static str) -> ProviderError {
    ProviderError::new(ErrorKind::Malformed, s)
}
fn transport(e: ProviderError, about: About) -> ProviderError {
    crate::reason::lost(e, "Tripo", about.lost("the task may have been created and billed"))
}
/// A task id as Tripo issues them (a UUID); anything else is refused before it reaches a URL.
fn task_id(s: &str, key: &Secret) -> Result<(), ProviderError> {
    if s.is_empty() || s.len() > 128 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || s.contains(key.expose()) {
        return Err(malformed("Tripo task id refused"));
    }
    Ok(())
}

/// The version of Tripo's API a task belongs to, which its saved handle says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Api {
    /// Handles without a mark: `{"v": 1, "type": …}`.
    V2,
    /// `{"v": 2, "api": "v3", "type": …}`. A NodeCraft from before #1221 refuses `v` 2, so it never
    /// asks version 2 about a task of version 3.
    V3,
}
impl Api {
    fn handle(task: &str) -> serde_json::Value {
        serde_json::json!({"v": 2, "api": "v3", "type": task})
    }
    fn of(handle: &JobHandle) -> Result<Self, ProviderError> {
        let text = |name| handle.data.get(name).and_then(serde_json::Value::as_str);
        let known = text("type").is_some_and(|task| [TEXT, IMAGE, MULTIVIEW].contains(&task));
        match (handle.data.get("v").and_then(serde_json::Value::as_u64), handle.data.get("api").is_some(), text("api")) {
            (Some(1), false, _) if known => Ok(Self::V2),
            (Some(2), _, Some("v3")) if known => Ok(Self::V3),
            _ => Err(invalid("Tripo handle record refused")),
        }
    }
    fn task_url(self, id: &str) -> String {
        match self {
            Self::V2 => format!("{API_V2}/task/{id}"),
            Self::V3 => format!("{API}/tasks/{id}"),
        }
    }
}

/// Fixed-origin queue adapter. Constructing it reads no credential and sends nothing.
pub struct Tripo {
    key: Secret,
    http: Arc<dyn Http>,
    limits: Limits,
}
impl Tripo {
    pub fn new(key: Secret, http: Arc<dyn Http>) -> Self {
        Self { key, http, limits: Limits::HARD }
    }
    pub fn with_limits(key: Secret, http: Arc<dyn Http>, limits: Limits) -> Result<Self, ProviderError> {
        Ok(Self { key, http, limits: limits.validate()? })
    }
    fn auth(&self, r: HttpRequest) -> HttpRequest {
        r.secret_header("Authorization", format!("Bearer {}", self.key.expose())).max_response_bytes(self.limits.response_bytes)
    }
    async fn send(&self, request: HttpRequest, about: About) -> Result<HttpResponse, ProviderError> {
        self.send_with(request, about, None).await
    }
    /// [`Self::send`]; a `refusal` scope learns of a documented refusal of the paid create.
    async fn send_with(&self, request: HttpRequest, about: About, refusal: Option<&crate::SubmitContext>) -> Result<HttpResponse, ProviderError> {
        let reply = self.http.send_no_redirect(self.auth(request)).await.map_err(|e| transport(e, about))?;
        if let Some(context) = refusal
            && reply.body.len() <= self.limits.response_bytes
            && response::refused_create(&reply)
        {
            context.refused();
        }
        response::check(&reply, self.limits, &self.key, about)?;
        Ok(reply)
    }
    async fn create(&self, job: &ProviderJob, context: Option<&crate::SubmitContext>) -> Result<Submission, ProviderError> {
        let prepared = request::prepare(job, self.limits)?;
        // Uploads are free: a failure here proves no task was created.
        let mut tokens = Vec::new();
        tokens.try_reserve_exact(prepared.images.len()).map_err(|_| malformed("Tripo bounded allocation failed"))?;
        for image in &prepared.images {
            let upload = HttpRequest::post_multipart(format!("{API}/files"), &[], &[("file", image.file_name(), image.mime, image.bytes)])?.timeout_ms(120_000);
            let reply = self.send(upload, About::Free).await?;
            tokens.push(response::upload_token(&reply.body, &self.key)?);
        }
        let body = prepared.body(&tokens)?;
        let create = HttpRequest::post_json(format!("{API}/{}", prepared.path()), &body)?.timeout_ms(60_000);
        // Everything local is done; from here a lost reply may hide a created, billed task, unless
        // Tripo answers with a documented refusal.
        if let Some(context) = context {
            context.paid();
        }
        let reply = self.send_with(create, About::Create, context).await?;
        let id = response::created(&reply.body, &self.key)?;
        Ok(Submission::Queued(JobHandle { remote_id: id, data: Api::handle(prepared.task) }))
    }
    async fn progress(&self, handle: &JobHandle) -> Result<JobProgress, ProviderError> {
        task_id(&handle.remote_id, &self.key)?;
        let api = Api::of(handle)?;
        let reply = self.send(HttpRequest::get(api.task_url(&handle.remote_id)).timeout_ms(30_000), About::Status).await?;
        match response::status(&reply.body, api, &handle.remote_id, &self.key)? {
            response::Status::Done { url, usage } => {
                drop(reply);
                let bytes = self.download(&url).await?;
                Ok(JobProgress::Done(Completed { usage, ..Completed::new(vec![Output::Bytes { mime: GLB.into(), bytes }]) }))
            }
            response::Status::Progress(progress) => Ok(progress),
        }
    }
    /// The result link is pre-signed on Tripo's storage: fetched without the key.
    async fn download(&self, url: &str) -> Result<Arc<[u8]>, ProviderError> {
        let request = HttpRequest::get(url).max_response_bytes(self.limits.output_bytes).timeout_ms(300_000);
        let failed = |status| match status {
            // How a storage host answers a signed link that is over; the next poll reads a new one.
            401 | 403 | 404 | 410 => {
                format!(
                    "the link to the finished Tripo model has expired (HTTP {status}); NodeCraft asks Tripo for a new one. The task was billed once and isn't bought again"
                )
            }
            _ => format!("the Tripo model download failed (HTTP {status}); the task was billed"),
        };
        let reply = crate::common::download(self.http.as_ref(), request, |e| transport(e, About::Status), failed).await?;
        if reply.body.len() > self.limits.output_bytes {
            return Err(malformed("the Tripo model exceeds the download limit"));
        }
        response::glb(&reply.body)?;
        Ok(Arc::from(reply.body))
    }
}
impl Provider for Tripo {
    fn id(&self) -> &str {
        "tripo"
    }
    /// Tripo takes 10 H-series models at once from an account, but only 5 P-series ones, and refuses
    /// more.
    fn max_jobs_at_once(&self) -> Option<usize> {
        Some(5)
    }
    fn retry_ambiguous_submit(&self) -> bool {
        false
    }
    fn submit<'a>(&'a self, j: &'a ProviderJob) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        Box::pin(self.create(j, None))
    }
    fn submit_with_delivery<'a>(&'a self, j: &'a ProviderJob, context: &'a crate::SubmitContext) -> BoxFuture<'a, Result<Submission, ProviderError>> {
        // This constructor is pure; create marks the paid request before it sends it.
        context.arm();
        Box::pin(self.create(j, Some(context)))
    }
    fn poll<'a>(&'a self, h: &'a JobHandle) -> BoxFuture<'a, Result<JobProgress, ProviderError>> {
        Box::pin(self.progress(h))
    }
    fn cancel<'a>(&'a self, _: &'a JobHandle) -> BoxFuture<'a, Result<(), ProviderError>> {
        Box::pin(async { Err(invalid("Tripo has no way to cancel a task; it runs to the end and is billed")) })
    }
    fn poll_interval_ms(&self, _: &JobProgress) -> u64 {
        3_000
    }
}
